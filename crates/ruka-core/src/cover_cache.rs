//! Disk-backed cover thumbnail byte cache keyed by canonical path, file size, and mtime.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cache_store::cache_dir;

const MAX_CACHED_COVER_BYTES: usize = 16 * 1024 * 1024;

/// Default directory for cached cover image bytes (`$XDG_CACHE_HOME/ruka/covers`).
pub fn cover_cache_dir() -> PathBuf {
    cache_dir().join("covers")
}

/// One-time migration moving legacy covers from `$XDG_DATA_HOME/ruka/covers/` to
/// `$XDG_CACHE_HOME/ruka/covers/`. Prefers atomic `rename`, falls back to copy+remove
/// on cross-device (`EXDEV`) moves, deletes legacy duplicates if destination exists,
/// and removes `legacy_dir` once empty. Never duplicates files on disk.
pub fn migrate_legacy_covers(legacy_dir: &Path, target_dir: &Path) -> usize {
    if legacy_dir == target_dir || !legacy_dir.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(legacy_dir) else {
        return 0;
    };
    let mut moved = 0usize;
    let _ = fs::create_dir_all(target_dir);
    for entry in entries.flatten() {
        let src = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = src.file_name() else {
            continue;
        };
        let dst = target_dir.join(name);
        if dst.exists() {
            // Destination already exists -> delete legacy duplicate.
            let _ = fs::remove_file(&src);
            continue;
        }
        match fs::rename(&src, &dst) {
            Ok(()) => moved += 1,
            Err(_) => {
                // Fallback for cross-device EXDEV moves: atomic write then remove source.
                if let Some(bytes) = read_cached_cover_at(&src)
                    && rune_core::fs::write_atomic_nosync(&dst, &bytes).is_ok()
                {
                    let _ = fs::remove_file(&src);
                    moved += 1;
                }
            }
        }
    }
    // Remove legacy directory only if now empty.
    let _ = fs::remove_dir(legacy_dir);
    moved
}

/// Compute a deterministic cache path from already-known `(len, mtime_nanos)` without an extra `stat()`.
/// Uses native streaming `rune_core::blake3::Hasher` with zero intermediate `format!` key allocation.
pub fn cover_cache_path_with_meta(
    cache_dir: &Path,
    archive_path: &Path,
    len: u64,
    mtime_nanos: u128,
) -> PathBuf {
    let mut hasher = rune_core::blake3::Hasher::new();
    hasher.update(archive_path.as_os_str().as_encoded_bytes());
    hasher.update(&[0]);
    hasher.update(&len.to_le_bytes());
    hasher.update(&mtime_nanos.to_le_bytes());
    let hex = hasher.finalize().to_hex();
    let name = &hex.as_str()[..32];
    cache_dir.join(format!("{name}.cover"))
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
/// Enforces the size limit before allocating the full buffer so corrupt oversized files cannot OOM.
pub fn read_cached_cover_at(cache_path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(cache_path).ok()?;
    let len = meta.len();
    if !meta.is_file() || len == 0 || len > MAX_CACHED_COVER_BYTES as u64 {
        return None;
    }
    let file = fs::File::open(cache_path).ok()?;
    let mut buf = Vec::with_capacity(len as usize);
    let mut limited = file.take(MAX_CACHED_COVER_BYTES as u64 + 1);
    limited.read_to_end(&mut buf).ok()?;
    (!buf.is_empty() && buf.len() <= MAX_CACHED_COVER_BYTES).then_some(buf)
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

/// Evict oldest cached cover files (by modification time) until total disk usage is <= `max_bytes`.
pub fn prune_cover_cache(cache_dir: &Path, max_bytes: u64) -> u64 {
    let Ok(entries) = fs::read_dir(cache_dir) else {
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

    #[test]
    fn migrate_legacy_covers_moves_dedups_and_cleans_dir() {
        let dir = std::env::temp_dir().join(format!("ruka_cover_migrate_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let legacy = dir.join("data_covers");
        let target = dir.join("cache_covers");
        fs::create_dir_all(&legacy).expect("mkdir legacy");
        fs::create_dir_all(&target).expect("mkdir target");

        fs::write(legacy.join("a.cover"), b"new_cover").expect("write a");
        fs::write(legacy.join("dup.cover"), b"old_dup").expect("write old dup");
        fs::write(target.join("dup.cover"), b"keep_target").expect("write target dup");

        let moved = migrate_legacy_covers(&legacy, &target);
        assert_eq!(moved, 1);
        assert_eq!(fs::read(target.join("a.cover")).unwrap(), b"new_cover");
        assert_eq!(fs::read(target.join("dup.cover")).unwrap(), b"keep_target");
        assert!(!legacy.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
