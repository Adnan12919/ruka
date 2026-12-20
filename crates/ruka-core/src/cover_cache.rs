//! Disk-backed cover thumbnail byte cache keyed by canonical path, file size, and mtime.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::persistence::data_dir;

const MAX_CACHED_COVER_BYTES: usize = 16 * 1024 * 1024;

/// Default directory for cached cover image bytes.
pub fn cover_cache_dir() -> PathBuf {
    data_dir().join("covers")
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Compute a deterministic cache path from already-known `(len, mtime_nanos)` without an extra `stat()`.
pub fn cover_cache_path_with_meta(
    cache_dir: &Path,
    archive_path: &Path,
    len: u64,
    mtime_nanos: u128,
) -> PathBuf {
    let key_input = format!("{}|{}|{}", archive_path.to_string_lossy(), len, mtime_nanos);
    let hash = fnv1a_64(key_input.as_bytes());
    cache_dir.join(format!("{hash:016x}.cover"))
}

/// Compute a deterministic cache path for `archive_path` incorporating size and mtime.
pub fn cover_cache_path(cache_dir: &Path, archive_path: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(archive_path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(cover_cache_path_with_meta(
        cache_dir,
        archive_path,
        meta.len(),
        mtime,
    ))
}

/// Read cached cover bytes at an already-computed cache path if present and within size budget.
pub fn read_cached_cover_at(cache_path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(cache_path).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_CACHED_COVER_BYTES).then_some(bytes)
}

/// Read cached cover bytes for `archive_path` if present and within size budget.
pub fn read_cached_cover(cache_dir: &Path, archive_path: &Path) -> Option<Vec<u8>> {
    let path = cover_cache_path(cache_dir, archive_path)?;
    read_cached_cover_at(&path)
}

/// Persist raw cover bytes directly to an already-computed cache path using native
/// `rune_core::fs::write_atomic_nosync` (symlink-safe, no per-thumbnail fsync stall).
pub fn write_cached_cover_at(cache_path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_CACHED_COVER_BYTES {
        return Ok(());
    }
    rune_core::fs::write_atomic_nosync(cache_path, bytes)
}

/// Persist raw cover bytes for `archive_path` into `cache_dir`.
pub fn write_cached_cover(cache_dir: &Path, archive_path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_CACHED_COVER_BYTES {
        return Ok(());
    }
    let Some(path) = cover_cache_path(cache_dir, archive_path) else {
        return Ok(());
    };
    write_cached_cover_at(&path, bytes)
}

/// Total size in bytes of all cached cover files in `cache_dir`.
pub fn cover_cache_bytes(cache_dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Remove all cached cover files in `cache_dir`.
pub fn clear_cover_cache(cache_dir: &Path) -> io::Result<()> {
    if cache_dir.exists() {
        fs::remove_dir_all(cache_dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_cache_round_trip_and_clear() {
        let dir = std::env::temp_dir().join(format!("ruka_cover_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        let archive = dir.join("sample.cbz");
        fs::write(&archive, b"dummy cbz").expect("write archive");

        let cache_dir = dir.join("covers");
        assert!(read_cached_cover(&cache_dir, &archive).is_none());

        let payload = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4];
        write_cached_cover(&cache_dir, &archive, &payload).expect("write cover");
        assert_eq!(
            read_cached_cover(&cache_dir, &archive).as_deref(),
            Some(payload.as_slice())
        );
        assert!(cover_cache_bytes(&cache_dir) >= payload.len() as u64);

        clear_cover_cache(&cache_dir).expect("clear");
        assert_eq!(cover_cache_bytes(&cache_dir), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
