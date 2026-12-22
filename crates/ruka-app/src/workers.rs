//! Background CBZ archive reading, page preloading, and multi-threaded import workers.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ruka_core::archive::CbzArchive;
use ruka_core::cover_cache::{
    clear_cover_cache, cover_cache_dir, cover_cache_path_with_meta, migrate_legacy_covers,
    prune_cover_cache, read_cached_cover_at, write_cached_cover_at,
};
use ruka_core::library::{CardSize, LibraryEntry, parse_comic_info_metadata, scan_cbz_folder};
use ruka_core::memory::{plan_eviction_with_keep, system_memory_budget};
use ruka_core::persistence::now_epoch_secs;
use rune::{ImageCache, ImageLimits, SurfaceFit, Waker};

use crate::state::{ImportCmd, ReaderCmd, WorkerOut};

/// Canonical native image limits for comic pages:
/// - `gpu_only(true)` releases decoded CPU RGBA8 buffers after GPU upload (huge RAM savings).
/// - `first_frame_only(true)` prevents multi-frame decoding stalls on animated GIF/WebP/APNG.
const PAGE_IMAGE_LIMITS: ImageLimits = ImageLimits::new()
    .with_gpu_only(true)
    .with_first_frame_only(true);

/// Canonical native image limits for library cover posters.
/// Keep CPU mip chains retained (strictly bounded by `max_gpu_covers()` LRU) so fast
/// scrolling across `virtual_grid` places the exact crisp mip level immediately without
/// async re-decode blur.
const COVER_IMAGE_LIMITS: ImageLimits = ImageLimits::new()
    .with_first_frame_only(true);

/// Probe upright `[width, height]` from encoded image bytes via Rune's native bounded header
/// probe (`probe_raster`: PNG/APNG, JPEG, WebP, GIF, BMP, ICO, AVIF, JXL, HEIF, EXR, KTX2 + EXIF/`irot`).
pub(crate) fn probe_upright_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    let info = rune::probe_raster(bytes, ImageLimits::new()).ok()?;
    let [w, h] = info.upright_size.unwrap_or(info.encoded_size);
    (w > 0 && h > 0).then_some((w, h))
}

/// Maximum disk cover cache size before automatic LRU pruning (512 MiB).
const MAX_DISK_COVER_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// Fallback per-page GPU byte estimate when header dimensions are unavailable (8 MiB).
const FALLBACK_PAGE_BYTES: u64 = 8 * 1024 * 1024;

fn max_gpu_covers() -> usize {
    let budget = system_memory_budget() / 4;
    // Assume ~1.9 MiB per decoded cover poster (576x822 RGBA8).
    ((budget / 1_900_000) as usize).clamp(64, 512)
}

fn insert_cover_bounded(guard: &mut WorkerOut, cache: &ImageCache, path: PathBuf, img: rune::Image) {
    let cap = max_gpu_covers();
    // Skip O(N) `retain()` on brand-new covers (the common case during bulk imports).
    let existed = guard.covers.insert(path.clone(), img).is_some();
    if existed {
        guard.cover_lru.retain(|p| p != &path);
    }
    guard.cover_lru.push_back(path);
    while guard.cover_lru.len() > cap {
        if let Some(evicted_path) = guard.cover_lru.pop_front()
            && let Some(old) = guard.covers.remove(&evicted_path)
        {
            cache.evict(old.id());
        }
    }
}

type ImportJob = (PathBuf, bool);
type ImportQueue = Arc<(Mutex<VecDeque<ImportJob>>, Condvar)>;
type FileMetaKey = (u64, u128);
type ArchiveCacheEntry = (PathBuf, Option<FileMetaKey>, CbzArchive<File>);

fn file_meta_key(path: &Path) -> Option<FileMetaKey> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some((meta.len(), mtime))
}

fn cover_cache_path_for(cover_dir: &Path, archive_path: &Path) -> Option<PathBuf> {
    let (len, mtime) = file_meta_key(archive_path)?;
    Some(cover_cache_path_with_meta(
        cover_dir,
        archive_path,
        len,
        mtime,
    ))
}

fn load_cover_poster(cache: &ImageCache, bytes: Vec<u8>) -> rune::Image {
    let target = [
        CardSize::ExtraLarge.width(),
        CardSize::ExtraLarge.cover_height(),
    ];
    cache.load_resized_with_limits(bytes, target, 2.0, SurfaceFit::Fill, COVER_IMAGE_LIMITS)
}

/// Returns `true` if the preload completed without being cancelled by a newer command.
pub fn preload_window(
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
    center: usize,
    waker: &Waker,
    rx: &mpsc::Receiver<ReaderCmd>,
    pending: &mut Option<ReaderCmd>,
) -> bool {
    let total = cbz.page_count();
    if total == 0 {
        return true;
    }
    let start = center.saturating_sub(2);
    let end = (center + 8).min(total - 1);

    // Prioritize current page and spread partner first, then forward, then backward.
    let mut order = Vec::with_capacity(end - start + 1);
    order.push(center);
    if center < end {
        order.push(center + 1);
    }
    for idx in (center + 2)..=end {
        order.push(idx);
    }
    for idx in (start..center).rev() {
        order.push(idx);
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let budget = system_memory_budget();
    let missing: Vec<usize> = {
        let Ok(mut guard) = out.lock() else { return false };
        if let Some(prev) = guard.active_cancel.replace(cancel.clone()) {
            prev.store(true, Ordering::Release);
        }
        guard.current_page = center;
        let keep_lo = center.saturating_sub(3);
        let keep_hi = center.saturating_add(8);
        // Adaptive host-RAM-budget eviction protecting the active reading window.
        let entries: Vec<(usize, u64)> = guard
            .pages
            .keys()
            .map(|&idx| {
                let bytes = guard
                    .page_bytes
                    .get(&idx)
                    .copied()
                    .unwrap_or(FALLBACK_PAGE_BYTES);
                (idx, bytes)
            })
            .collect();
        let to_evict = plan_eviction_with_keep(&entries, center, keep_lo, keep_hi, budget);
        for idx in to_evict {
            guard.page_bytes.remove(&idx);
            if let Some(old) = guard.pages.remove(&idx) {
                cache.evict(old.id());
            }
        }
        let warm_lo = center.saturating_sub(2);
        let warm_hi = (center + 4).min(total - 1);
        for idx in warm_lo..=warm_hi {
            if let Some(img) = guard.pages.get(&idx) {
                img.warm();
            }
        }
        order
            .into_iter()
            .filter(|idx| !guard.pages.contains_key(idx) && !guard.failed_pages.contains(idx))
            .collect()
    };

    for (pos, idx) in missing.into_iter().enumerate() {
        if let Ok(newer) = rx.try_recv() {
            cancel.store(true, Ordering::Release);
            *pending = Some(newer);
            return false;
        }
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        match cbz.read_page_bytes(idx) {
            Ok(bytes) => {
                let dims = probe_upright_dims(&bytes);
                let est_bytes = dims
                    .map(|(w, h)| u64::from(w) * u64::from(h) * 4)
                    .unwrap_or(FALLBACK_PAGE_BYTES);
                let img = cache.load_with_limits(bytes, PAGE_IMAGE_LIMITS);
                img.warm();
                if let Ok(mut guard) = out.lock() {
                    // Only commit if this task is still the active generation (`Arc::ptr_eq`).
                    let still_active = guard
                        .active_cancel
                        .as_ref()
                        .is_some_and(|cur| Arc::ptr_eq(cur, &cancel));
                    if still_active && !cancel.load(Ordering::Acquire) {
                        if let Some(d) = dims
                            && guard.probed_dims.insert(idx, d) != Some(d)
                        {
                            guard.dims_version = guard.dims_version.wrapping_add(1);
                        }
                        guard.failed_pages.remove(&idx);
                        guard.page_bytes.insert(idx, est_bytes);
                        guard.pages.insert(idx, img);
                    }
                }
                if pos < 2 || pos % 3 == 2 {
                    waker();
                }
            }
            Err(_) => {
                if !cancel.load(Ordering::Acquire)
                    && let Ok(mut guard) = out.lock()
                {
                    let still_active = guard
                        .active_cancel
                        .as_ref()
                        .is_some_and(|cur| Arc::ptr_eq(cur, &cancel));
                    if still_active {
                        guard.failed_pages.insert(idx);
                    }
                }
            }
        }
    }
    waker();
    true
}

#[cfg(test)]
pub fn index_cbz_entry(
    path: &Path,
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
) {
    let cover_dir = cover_cache_dir();
    index_cbz_entry_in(path, cbz, cache, out, &cover_dir);
}

fn index_cbz_entry_in(
    path: &Path,
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
    cover_dir: &Path,
) {
    let cache_path = cover_cache_path_for(cover_dir, path);
    let _ = index_cbz_entry_with_cache(path, cbz, cache, out, cache_path.as_deref(), false);
}

fn index_cbz_entry_with_cache(
    path: &Path,
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
    cache_path: Option<&Path>,
    decrement_in_flight: bool,
) -> usize {
    let fallback_title = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled")
        .to_owned();
    let meta = cbz
        .read_metadata()
        .ok()
        .and_then(|m| m.comic_info_xml)
        .map(|x| parse_comic_info_metadata(&x))
        .unwrap_or_default();
    let cover = if let Some(cached) = cache_path.and_then(read_cached_cover_at) {
        Some(load_cover_poster(cache, cached))
    } else if let Ok(bytes) = cbz.read_page_bytes(cbz.cover_page_index()) {
        if let Some(cp) = cache_path {
            let _ = write_cached_cover_at(cp, &bytes);
        }
        Some(load_cover_poster(cache, bytes))
    } else {
        None
    };
    let title = meta.title.clone().unwrap_or(fallback_title);
    let series = meta.series.clone();
    let entry = LibraryEntry {
        path: path.to_path_buf(),
        title,
        series,
        page_count: cbz.page_count(),
        last_page: 0,
        meta,
    };
    let added_now = now_epoch_secs();
    if let Ok(mut guard) = out.lock() {
        let is_new = guard.library.get_by_path(path).is_none();
        let effective_series = guard
            .series_overrides
            .get(path)
            .cloned()
            .or(entry.series);
        let entry = LibraryEntry {
            series: effective_series,
            ..entry
        };
        guard.library.upsert(entry);
        guard.missing_paths.remove(path);
        if is_new {
            guard.added_timestamps.push((path.to_path_buf(), added_now));
        }
        if let Some(img) = cover {
            insert_cover_bounded(&mut guard, cache, path.to_path_buf(), img);
        }
        if decrement_in_flight {
            guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
        }
        guard.import_in_flight
    } else {
        0
    }
}

pub fn spawn_import_pool(
    import_rx: mpsc::Receiver<ImportCmd>,
    cache: Arc<ImageCache>,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
) {
    let queue: ImportQueue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let wake_state = Arc::new(Mutex::new((0usize, Instant::now())));

    for _ in 0..workers {
        let q = queue.clone();
        let cache = cache.clone();
        let out = out.clone();
        let waker = waker.clone();
        let wake_state = wake_state.clone();
        let cover_dir = cover_cache_dir();
        std::thread::spawn(move || loop {
            let item = {
                let Ok(mut guard) = q.0.lock() else { return };
                while guard.is_empty() {
                    let Ok(next) = q.1.wait(guard) else { return };
                    guard = next;
                }
                guard.pop_front()
            };
            let Some((path, force_reindex)) = item else { continue };

            let cache_path = cover_cache_path_for(&cover_dir, &path);
            let Some(cache_path) = cache_path else {
                let remaining = if let Ok(mut guard) = out.lock() {
                    guard.missing_paths.insert(path);
                    guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
                    guard.import_in_flight
                } else {
                    0
                };
                if remaining == 0 {
                    waker();
                }
                continue;
            };

            let (has_entry, has_cover) = out
                .lock()
                .map(|mut g| {
                    // File exists again on disk — clear any stale missing status.
                    g.missing_paths.remove(&path);
                    (
                        g.library.get_by_path(&path).is_some(),
                        g.covers.contains_key(&path),
                    )
                })
                .unwrap_or((false, false));

            let mut decremented_remaining: Option<usize> = None;
            if force_reindex || !(has_entry && has_cover) {
                if !force_reindex && has_entry && !has_cover {
                    if let Some(cached) = read_cached_cover_at(&cache_path) {
                        let img = load_cover_poster(&cache, cached);
                        if let Ok(mut guard) = out.lock() {
                            insert_cover_bounded(&mut guard, &cache, path, img);
                            guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
                            decremented_remaining = Some(guard.import_in_flight);
                        }
                    } else if let Ok(file) = File::open(&path)
                        && let Ok(mut cbz) = CbzArchive::open(file)
                    {
                        decremented_remaining = Some(index_cbz_entry_with_cache(
                            &path,
                            &mut cbz,
                            &cache,
                            &out,
                            Some(&cache_path),
                            true,
                        ));
                    }
                } else if let Ok(file) = File::open(&path)
                    && let Ok(mut cbz) = CbzArchive::open(file)
                {
                    decremented_remaining = Some(index_cbz_entry_with_cache(
                        &path,
                        &mut cbz,
                        &cache,
                        &out,
                        Some(&cache_path),
                        true,
                    ));
                }
            }

            let remaining = match decremented_remaining {
                Some(r) => r,
                None => {
                    if let Ok(mut guard) = out.lock() {
                        guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
                        guard.import_in_flight
                    } else {
                        0
                    }
                }
            };
            let should_wake = remaining == 0
                || wake_state
                    .lock()
                    .map(|mut ws| {
                        ws.0 += 1;
                        if ws.0 <= 6 || ws.0 % 8 == 0 || ws.1.elapsed() >= Duration::from_millis(50)
                        {
                            ws.1 = Instant::now();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(true);
            if should_wake {
                waker();
            }
        });
    }

    let _ = rune_core::task::serve("ruka-import-dispatch", import_rx, move |cmd| {
        let (paths, force_reindex) = match cmd {
            ImportCmd::ImportFiles(paths) => (paths, false),
            ImportCmd::ReindexFiles(paths) => (paths, true),
            ImportCmd::ScanFolder(root) => (scan_cbz_folder(&root), false),
            ImportCmd::RefreshStats => {
                let legacy_dir = ruka_core::persistence::data_dir().join("covers");
                let target_dir = cover_cache_dir();
                let _ = migrate_legacy_covers(&legacy_dir, &target_dir);
                let bytes = prune_cover_cache(&target_dir, MAX_DISK_COVER_CACHE_BYTES);
                if let Ok(mut guard) = out.lock() {
                    guard.cover_cache_bytes = bytes;
                }
                waker();
                return std::ops::ControlFlow::Continue(());
            }
            ImportCmd::ClearCoverCache => {
                let _ = clear_cover_cache(&cover_cache_dir());
                if let Ok(mut guard) = out.lock() {
                    guard.cover_cache_bytes = 0;
                }
                waker();
                return std::ops::ControlFlow::Continue(());
            }
        };
        if paths.is_empty() {
            return std::ops::ControlFlow::Continue(());
        }
        let mut seen = rune_core::FxHashSet::default();
        let unique: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| seen.insert(p.clone()))
            .collect();
        if unique.is_empty() {
            return std::ops::ControlFlow::Continue(());
        }
        if let Ok(mut guard) = out.lock() {
            guard.import_in_flight += unique.len();
        }
        waker();
        if let Ok(mut guard) = queue.0.lock() {
            guard.extend(unique.into_iter().map(|p| (p, force_reindex)));
            queue.1.notify_all();
        }
        std::ops::ControlFlow::Continue(())
    });
}

pub fn spawn_reader_worker(
    reader_rx: mpsc::Receiver<ReaderCmd>,
    cache: Arc<ImageCache>,
    out: Arc<Mutex<WorkerOut>>,
    incognito: Arc<AtomicBool>,
    waker: Waker,
) {
    let _ = std::thread::Builder::new()
        .name("ruka-reader".into())
        .spawn(move || {
        const ARCHIVE_LRU_CAP: usize = 3;
        let mut archive_lru: VecDeque<ArchiveCacheEntry> = VecDeque::with_capacity(ARCHIVE_LRU_CAP);
        let mut active_archive_path: Option<PathBuf> = None;
        let mut pending: Option<ReaderCmd> = None;

        let cover_dir = cover_cache_dir();
        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => match reader_rx.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                },
            };

            let cmd = match cmd {
                ReaderCmd::LoadWindow(_) => {
                    let mut latest = cmd;
                    while let Ok(next) = reader_rx.try_recv() {
                        match next {
                            ReaderCmd::Open(_) => {
                                latest = next;
                                break;
                            }
                            ReaderCmd::LoadWindow(_) => latest = next,
                        }
                    }
                    latest
                }
                open_cmd => open_cmd,
            };

            match cmd {
                ReaderCmd::Open(path) => {
                    let fallback_title = path
                        .file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Untitled")
                        .to_owned();
                    let cur_meta = file_meta_key(&path);
                    let cached_pos = archive_lru
                        .iter()
                        .position(|(p, m, _)| p == &path && *m == cur_meta);
                    let opened: Result<CbzArchive<File>, ruka_core::archive::ArchiveError> =
                        if let Some(pos) = cached_pos {
                            match archive_lru.remove(pos) {
                                Some((_, _, cbz)) => Ok(cbz),
                                None => File::open(&path).map_err(Into::into).and_then(CbzArchive::open),
                            }
                        } else {
                            // Drop stale cached entry if file changed on disk.
                            archive_lru.retain(|(p, _, _)| p != &path);
                            File::open(&path).map_err(Into::into).and_then(CbzArchive::open)
                        };
                    match opened {
                        Ok(mut cbz) => {
                            let same_active = active_archive_path.as_ref() == Some(&path);
                            let count = cbz.page_count();
                            let start_page = {
                                let Ok(mut guard) = out.lock() else { continue };
                                let saved = guard
                                    .library
                                    .get_by_path(&path)
                                    .map_or(0, |e| e.last_page)
                                    .min(count.saturating_sub(1));
                                let title = guard
                                    .library
                                    .get_by_path(&path)
                                    .map(|e| e.title.clone())
                                    .unwrap_or(fallback_title);
                                guard.active_path = Some(path.clone());
                                guard.title = Some(title);
                                guard.page_count = count;
                                guard.current_page = saved;
                                guard.archive_loaded = true;
                                if !same_active {
                                    guard.pages.clear();
                                    guard.page_bytes.clear();
                                    guard.probed_dims.clear();
                                    guard.dims_version = guard.dims_version.wrapping_add(1);
                                    guard.failed_pages.clear();
                                }
                                guard.error = None;
                                saved
                            };
                            waker();
                            let _ = preload_window(
                                &mut cbz,
                                &cache,
                                &out,
                                start_page,
                                &waker,
                                &reader_rx,
                                &mut pending,
                            );
                            let already_indexed = out
                                .lock()
                                .is_ok_and(|g| g.library.get_by_path(&path).is_some());
                            if !already_indexed {
                                index_cbz_entry_in(&path, &mut cbz, &cache, &out, &cover_dir);
                                waker();
                            }
                            active_archive_path = Some(path.clone());
                            archive_lru.push_front((path, cur_meta, cbz));
                            archive_lru.truncate(ARCHIVE_LRU_CAP);
                        }
                        Err(err) => {
                            active_archive_path = None;
                            if let Ok(mut guard) = out.lock() {
                                guard.archive_loaded = true;
                                guard.error = Some(err.to_string());
                            }
                            waker();
                        }
                    }
                }
                ReaderCmd::LoadWindow(idx) => {
                    if let Some((_, _, cbz)) = archive_lru.front_mut() {
                        let completed = preload_window(
                            cbz,
                            &cache,
                            &out,
                            idx,
                            &waker,
                            &reader_rx,
                            &mut pending,
                        );
                        if completed
                            && !incognito.load(Ordering::Acquire)
                            && let Ok(mut guard) = out.lock()
                            && let Some(path) = guard.active_path.clone()
                        {
                            guard.library.set_progress(&path, idx);
                        }
                        waker();
                    }
                }
            }
        }
    });
}
