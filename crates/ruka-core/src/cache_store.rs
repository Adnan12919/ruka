//! XDG-compliant, SSD-friendly, corruption-proof cache storage for AniList metadata and covers.
//!
//! Layout under `$XDG_CACHE_HOME/ruka/` (via `rune_core::dirs::AppDirs::new("ruka")`):
//! - `covers/` — CBZ cover thumbnails (owned by `cover_cache`)
//! - `anilist/metadata.json` — cached viewer, stats, lists, and `AniListSeriesDetails`
//! - `anilist/covers/{media_id}.img` — cached AniList poster thumbnails (strictly numeric)
//! - `anilist/avatars/{user_id}.img` — cached AniList viewer avatars (strictly numeric)
//!
//! Decoupled from `state.json` so reading progress never rewrites AniList cache.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::persistence::now_epoch_secs;
use crate::tracker::{AniListListItem, AniListSeriesDetails, AniListStats, AniListViewer};

/// Current on-disk AniList cache schema version.
pub const ANILIST_CACHE_VERSION: u32 = 1;

/// Silent background refresh TTL (24 hours).
pub const ANILIST_CACHE_TTL_SECS: u64 = 86_400;

/// Maximum `metadata.json` size accepted on load (8 MiB).
pub const MAX_METADATA_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// Maximum individual AniList cover/avatar file size (4 MiB).
pub const MAX_ANILIST_COVER_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of `AniListSeriesDetails` entries kept on disk.
pub const MAX_CACHED_DETAILS: usize = 500;

/// Maximum total size of `anilist/covers/` on disk (128 MiB).
pub const MAX_ANILIST_COVERS_DIR_BYTES: u64 = 128 * 1024 * 1024;

/// Debounced write timings (SSD-friendly coalescing).
const DEBOUNCE_DELAY: Duration = Duration::from_secs(6);
const MAX_DEBOUNCE_DELAY: Duration = Duration::from_secs(30);

/// Resolve Ruka's XDG cache directory (`$RUKA_CACHE_DIR`, or `AppDirs::new("ruka").cache()`).
pub fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUKA_CACHE_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dirs) = rune_core::dirs::AppDirs::new("ruka") {
        return dirs.cache().to_path_buf();
    }
    std::env::temp_dir().join("ruka-cache")
}

/// Directory for AniList cached metadata and images.
pub fn anilist_cache_dir() -> PathBuf {
    cache_dir().join("anilist")
}

/// Path to `anilist/metadata.json`.
pub fn anilist_metadata_path() -> PathBuf {
    anilist_cache_dir().join("metadata.json")
}

/// Strictly numeric path for a cached AniList cover thumbnail (`anilist/covers/{media_id}.img`).
pub fn anilist_cover_path(base_anilist_dir: &Path, media_id: u64) -> Option<PathBuf> {
    if media_id == 0 {
        return None;
    }
    Some(base_anilist_dir.join("covers").join(format!("{media_id}.img")))
}

/// Strictly numeric path for a cached AniList viewer avatar (`anilist/avatars/{user_id}.img`).
pub fn anilist_avatar_path(base_anilist_dir: &Path, user_id: u64) -> Option<PathBuf> {
    if user_id == 0 {
        return None;
    }
    Some(base_anilist_dir.join("avatars").join(format!("{user_id}.img")))
}

/// Strictly numeric path for a cached AniList banner image (`anilist/banners/{media_id}.img`).
pub fn anilist_banner_path(base_anilist_dir: &Path, media_id: u64) -> Option<PathBuf> {
    if media_id == 0 {
        return None;
    }
    Some(base_anilist_dir.join("banners").join(format!("{media_id}.img")))
}

/// Returns `true` if a cached timestamp is missing, in the future by >1d (clock jump), or `>= 24h` old.
pub fn is_stale(fetched_at_epoch_secs: u64, now_epoch_secs: u64) -> bool {
    if fetched_at_epoch_secs == 0 {
        return true;
    }
    let Some(age) = now_epoch_secs.checked_sub(fetched_at_epoch_secs) else {
        // Clock jumped backwards significantly -> treat as stale after 1 hour drift.
        return fetched_at_epoch_secs.saturating_sub(now_epoch_secs) > 3_600;
    };
    age >= ANILIST_CACHE_TTL_SECS
}

/// Format a human-readable cache age for tooltips (e.g., `"just now"`, `"5m ago"`, `"3h ago"`, `"2d ago"`).
pub fn format_cache_age(fetched_at_epoch_secs: u64, now_epoch_secs: u64) -> String {
    if fetched_at_epoch_secs == 0 {
        return "not cached".into();
    }
    let age = now_epoch_secs.saturating_sub(fetched_at_epoch_secs);
    if age < 60 {
        "just now".into()
    } else if age < 3_600 {
        format!("{}m ago", age / 60)
    } else if age < 86_400 {
        format!("{}h ago", age / 3_600)
    } else {
        format!("{}d ago", age / 86_400)
    }
}

/// Timestamped cache entry envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedEntry<T> {
    pub data: T,
    pub fetched_at_epoch_secs: u64,
    pub last_used_epoch_secs: u64,
}

impl<T: Default> Default for CachedEntry<T> {
    fn default() -> Self {
        Self {
            data: T::default(),
            fetched_at_epoch_secs: 0,
            last_used_epoch_secs: 0,
        }
    }
}

impl<T> CachedEntry<T> {
    pub fn new(data: T, now: u64) -> Self {
        Self {
            data,
            fetched_at_epoch_secs: now,
            last_used_epoch_secs: now,
        }
    }

    pub fn is_stale(&self, now: u64) -> bool {
        is_stale(self.fetched_at_epoch_secs, now)
    }
}

/// Versioned on-disk AniList metadata cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AniListCache {
    pub version: u32,
    pub viewer: Option<CachedEntry<AniListViewer>>,
    pub stats: Option<CachedEntry<AniListStats>>,
    pub manga_list: Option<CachedEntry<Vec<AniListListItem>>>,
    pub anime_list: Option<CachedEntry<Vec<AniListListItem>>>,
    pub details: HashMap<u64, CachedEntry<AniListSeriesDetails>>,
}

impl Default for AniListCache {
    fn default() -> Self {
        Self {
            version: ANILIST_CACHE_VERSION,
            viewer: None,
            stats: None,
            manga_list: None,
            anime_list: None,
            details: HashMap::new(),
        }
    }
}

impl AniListCache {
    /// Load `metadata.json` with strict size bounds and automatic corruption recovery.
    /// Invalid or oversized files are renamed to `metadata.json.corrupt` (single overwrite)
    /// and a clean default cache is returned.
    pub fn load_from(path: &Path) -> Self {
        let Ok(meta) = fs::metadata(path) else {
            return Self::default();
        };
        if !meta.is_file() || meta.len() == 0 {
            return Self::default();
        }
        if meta.len() > MAX_METADATA_CACHE_BYTES as u64 {
            quarantine_corrupt(path);
            return Self::default();
        }
        let Ok(file) = fs::File::open(path) else {
            return Self::default();
        };
        let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_METADATA_CACHE_BYTES));
        let mut limited = file.take(MAX_METADATA_CACHE_BYTES as u64 + 1);
        if limited.read_to_end(&mut buf).is_err() || buf.len() > MAX_METADATA_CACHE_BYTES {
            quarantine_corrupt(path);
            return Self::default();
        }
        match serde_json::from_slice::<Self>(&buf) {
            Ok(mut cache) if cache.version == ANILIST_CACHE_VERSION => {
                cache.evict_excess_details();
                cache
            }
            _ => {
                quarantine_corrupt(path);
                Self::default()
            }
        }
    }

    /// Persist cache atomically to `path`.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if json.len() > MAX_METADATA_CACHE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "AniList metadata cache exceeded size limit",
            ));
        }
        rune_core::fs::write_atomic(path, &json)
    }

    /// Update viewer using content-equality diffing. Returns `true` only when payload changed.
    pub fn set_viewer(&mut self, viewer: AniListViewer, now: u64) -> bool {
        if let Some(existing) = self.viewer.as_mut()
            && existing.data == viewer
        {
            existing.fetched_at_epoch_secs = now;
            existing.last_used_epoch_secs = now;
            return false;
        }
        self.viewer = Some(CachedEntry::new(viewer, now));
        true
    }

    /// Clear cached viewer (e.g. on disconnect). Returns `true` if a viewer was present.
    pub fn clear_viewer(&mut self) -> bool {
        self.viewer.take().is_some()
    }

    /// Update stats using content-equality diffing. Returns `true` only when payload changed.
    pub fn set_stats(&mut self, stats: AniListStats, now: u64) -> bool {
        if let Some(existing) = self.stats.as_mut()
            && existing.data == stats
        {
            existing.fetched_at_epoch_secs = now;
            existing.last_used_epoch_secs = now;
            return false;
        }
        self.stats = Some(CachedEntry::new(stats, now));
        true
    }

    /// Update manga list using content-equality diffing. Returns `true` only when payload changed.
    pub fn set_manga_list(&mut self, list: Vec<AniListListItem>, now: u64) -> bool {
        if let Some(existing) = self.manga_list.as_mut()
            && existing.data == list
        {
            existing.fetched_at_epoch_secs = now;
            existing.last_used_epoch_secs = now;
            return false;
        }
        self.manga_list = Some(CachedEntry::new(list, now));
        true
    }

    /// Update anime list using content-equality diffing. Returns `true` only when payload changed.
    pub fn set_anime_list(&mut self, list: Vec<AniListListItem>, now: u64) -> bool {
        if let Some(existing) = self.anime_list.as_mut()
            && existing.data == list
        {
            existing.fetched_at_epoch_secs = now;
            existing.last_used_epoch_secs = now;
            return false;
        }
        self.anime_list = Some(CachedEntry::new(list, now));
        true
    }

    /// Update series details using content-equality diffing + LRU cap enforcement.
    /// Returns `true` only when payload changed or was newly inserted.
    pub fn set_details(&mut self, details: AniListSeriesDetails, now: u64) -> bool {
        let id = details.media_id;
        if let Some(existing) = self.details.get_mut(&id)
            && existing.data == details
        {
            existing.fetched_at_epoch_secs = now;
            existing.last_used_epoch_secs = now;
            return false;
        }
        self.details.insert(id, CachedEntry::new(details, now));
        self.evict_excess_details();
        true
    }

    /// Clear user-specific account data on disconnect while keeping public series details.
    pub fn clear_account_data(&mut self) -> bool {
        let mut changed = false;
        changed |= self.viewer.take().is_some();
        changed |= self.stats.take().is_some();
        changed |= self.manga_list.take().is_some();
        changed |= self.anime_list.take().is_some();
        changed
    }

    /// Enforce `MAX_CACHED_DETAILS` via LRU eviction (`last_used_epoch_secs`, then `fetched_at_epoch_secs`).
    pub fn evict_excess_details(&mut self) {
        if self.details.len() <= MAX_CACHED_DETAILS {
            return;
        }
        let excess = self.details.len() - MAX_CACHED_DETAILS;
        let mut order: Vec<(u64, u64, u64)> = self
            .details
            .iter()
            .map(|(&id, entry)| (id, entry.last_used_epoch_secs, entry.fetched_at_epoch_secs))
            .collect();
        order.sort_by_key(|&(_, last_used, fetched)| (last_used, fetched));
        for (id, _, _) in order.into_iter().take(excess) {
            self.details.remove(&id);
        }
    }

    pub fn is_hub_stale(&self, now: u64) -> bool {
        let stats_stale = self.stats.as_ref().is_none_or(|e| e.is_stale(now));
        let manga_stale = self.manga_list.as_ref().is_none_or(|e| e.is_stale(now));
        let anime_stale = self.anime_list.as_ref().is_none_or(|e| e.is_stale(now));
        stats_stale || manga_stale || anime_stale
    }

    pub fn is_details_stale(&self, media_id: u64, now: u64) -> bool {
        self.details
            .get(&media_id)
            .is_none_or(|e| e.is_stale(now))
    }

    pub fn touch_details(&mut self, media_id: u64, now: u64) {
        if let Some(entry) = self.details.get_mut(&media_id) {
            entry.last_used_epoch_secs = now;
        }
    }

    pub fn details_fetched_at(&self, media_id: u64) -> Option<u64> {
        self.details.get(&media_id).map(|e| e.fetched_at_epoch_secs)
    }

    /// Snapshot into plain `now`-free helper if needed for tests.
    pub fn set_details_now(&mut self, details: AniListSeriesDetails) -> bool {
        self.set_details(details, now_epoch_secs())
    }
}

fn quarantine_corrupt(path: &Path) {
    let mut corrupt = path.as_os_str().to_os_string();
    corrupt.push(".corrupt");
    let corrupt_path = PathBuf::from(corrupt);
    let _ = fs::rename(path, &corrupt_path);
}

/// Quick header check rejecting obviously non-image/corrupt payloads before passing bytes to Rune.
pub fn is_plausible_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    // PNG
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return true;
    }
    // JPEG
    if bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return true;
    }
    // WebP (RIFF....WEBP)
    if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return true;
    }
    // GIF
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    // AVIF / HEIF (....ftyp)
    if &bytes[4..8] == b"ftyp" {
        return true;
    }
    // JPEG XL (raw codestream or container)
    if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A])
    {
        return true;
    }
    false
}

/// Read bounded image bytes from disk, deleting corrupt/oversized files.
pub fn read_bounded_image_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    if !meta.is_file() || len == 0 || len > MAX_ANILIST_COVER_BYTES as u64 {
        let _ = fs::remove_file(path);
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(len as usize);
    let mut limited = file.take(MAX_ANILIST_COVER_BYTES as u64 + 1);
    if limited.read_to_end(&mut buf).is_err()
        || buf.is_empty()
        || buf.len() > MAX_ANILIST_COVER_BYTES
        || !is_plausible_image_bytes(&buf)
    {
        let _ = fs::remove_file(path);
        return None;
    }
    Some(buf)
}

/// Write bounded image bytes atomically without fsync stall.
pub fn write_bounded_image_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_ANILIST_COVER_BYTES || !is_plausible_image_bytes(bytes) {
        return Ok(());
    }
    rune_core::fs::write_atomic_nosync(path, bytes)
}

/// Evict oldest files in a directory until total disk usage is <= `max_bytes`.
pub fn prune_cache_dir(dir: &Path, max_bytes: u64) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            Some((e.path(), meta.len(), modified))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= max_bytes {
        return total;
    }
    files.sort_by_key(|(_, _, modified)| *modified);
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
    total
}

enum CacheSaveMsg {
    Schedule(AniListCache),
    Flush(AniListCache),
    Shutdown,
}

/// Coalescing background writer for `anilist/metadata.json` (`6s` settle, `30s` max delay, flush on Drop).
pub struct CacheSaveWorker {
    tx: Option<mpsc::Sender<CacheSaveMsg>>,
    handle: Option<JoinHandle<()>>,
}

impl CacheSaveWorker {
    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<CacheSaveMsg>();
        let handle = thread::Builder::new()
            .name("ruka-cache-save".into())
            .spawn(move || {
                let mut pending: Option<AniListCache> = None;
                let mut first_dirty: Option<Instant> = None;
                let mut last_dirty: Option<Instant> = None;

                loop {
                    let timeout = match (first_dirty, last_dirty) {
                        (Some(first), Some(last)) => {
                            let since_last = last + DEBOUNCE_DELAY;
                            let max_at = first + MAX_DEBOUNCE_DELAY;
                            let deadline = since_last.min(max_at);
                            deadline.saturating_duration_since(Instant::now())
                        }
                        _ => Duration::from_secs(60),
                    };

                    match rx.recv_timeout(timeout) {
                        Ok(CacheSaveMsg::Schedule(cache)) => {
                            let now = Instant::now();
                            if first_dirty.is_none() {
                                first_dirty = Some(now);
                            }
                            last_dirty = Some(now);
                            pending = Some(cache);
                        }
                        Ok(CacheSaveMsg::Flush(cache)) => {
                            let _ = cache.save_to(&path);
                            pending = None;
                            first_dirty = None;
                            last_dirty = None;
                        }
                        Ok(CacheSaveMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            if let Some(cache) = pending.take() {
                                let _ = cache.save_to(&path);
                            }
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(cache) = pending.take() {
                                let _ = cache.save_to(&path);
                            }
                            first_dirty = None;
                            last_dirty = None;
                        }
                    }
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            handle,
        }
    }

    pub fn schedule(&self, cache: AniListCache) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(CacheSaveMsg::Schedule(cache));
        }
    }

    pub fn flush(&self, cache: AniListCache) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(CacheSaveMsg::Flush(cache));
        }
    }
}

impl Drop for CacheSaveWorker {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(CacheSaveMsg::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ruka_cache_store_{name}_{}_{}",
            std::process::id(),
            now_epoch_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn ttl_staleness_and_age_formatting() {
        assert!(is_stale(0, 1_000_000));
        assert!(!is_stale(1_000_000, 1_000_000 + ANILIST_CACHE_TTL_SECS - 1));
        assert!(is_stale(1_000_000, 1_000_000 + ANILIST_CACHE_TTL_SECS));
        assert_eq!(format_cache_age(0, 100), "not cached");
        assert_eq!(format_cache_age(100, 120), "just now");
        assert_eq!(format_cache_age(100, 400), "5m ago");
        assert_eq!(format_cache_age(100, 10_900), "3h ago");
        assert_eq!(format_cache_age(100, 172_900), "2d ago");
    }

    #[test]
    fn content_equality_suppresses_noop_dirty() {
        let mut cache = AniListCache::default();
        let v = AniListViewer {
            id: 42,
            name: "Alice".into(),
            avatar_url: Some("https://example.com/a.png".into()),
        };
        assert!(cache.set_viewer(v.clone(), 100));
        // Same payload only refreshes timestamp in RAM, returns false (not dirty).
        assert!(!cache.set_viewer(v.clone(), 200));
        assert_eq!(cache.viewer.as_ref().unwrap().fetched_at_epoch_secs, 200);

        let mut v2 = v;
        v2.name = "Bob".into();
        assert!(cache.set_viewer(v2, 300));
    }

    #[test]
    fn corrupt_json_is_quarantined_and_recovered() {
        let dir = temp_dir("corrupt");
        let path = dir.join("metadata.json");
        fs::write(&path, b"{not valid json!!!").expect("write corrupt");

        let loaded = AniListCache::load_from(&path);
        assert_eq!(loaded, AniListCache::default());
        assert!(!path.exists());
        assert!(dir.join("metadata.json.corrupt").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lru_evicts_oldest_details_beyond_cap() {
        let mut cache = AniListCache::default();
        for i in 1..=(MAX_CACHED_DETAILS as u64 + 10) {
            cache.set_details(
                AniListSeriesDetails {
                    media_id: i,
                    title: format!("Series {i}"),
                    ..Default::default()
                },
                i,
            );
        }
        assert_eq!(cache.details.len(), MAX_CACHED_DETAILS);
        assert!(!cache.details.contains_key(&1));
        assert!(!cache.details.contains_key(&10));
        assert!(cache.details.contains_key(&(MAX_CACHED_DETAILS as u64 + 10)));
    }

    #[test]
    fn numeric_paths_and_image_magic_validation() {
        let base = Path::new("/tmp/ruka/anilist");
        assert!(anilist_cover_path(base, 0).is_none());
        assert_eq!(
            anilist_cover_path(base, 12345),
            Some(base.join("covers").join("12345.img"))
        );
        assert_eq!(
            anilist_avatar_path(base, 99),
            Some(base.join("avatars").join("99.img"))
        );
        assert!(!is_plausible_image_bytes(b"not an image"));
        assert!(is_plausible_image_bytes(b"\x89PNG\r\n\x1a\n123456"));
        assert!(is_plausible_image_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 1, 2, 3, 4, 5, 6, 7]));
    }
}
