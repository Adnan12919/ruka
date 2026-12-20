//! Background CBZ archive reading, page preloading, and multi-threaded import workers.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ruka_core::archive::CbzArchive;
use ruka_core::cover_cache::{
    cover_cache_bytes, cover_cache_dir, cover_cache_path_with_meta, read_cached_cover_at,
    write_cached_cover_at,
};
use ruka_core::library::{CardSize, LibraryEntry, parse_comic_info_metadata, scan_cbz_folder};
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
const COVER_IMAGE_LIMITS: ImageLimits = ImageLimits::new()
    .with_gpu_only(true)
    .with_first_frame_only(true);

/// Probe upright `[width, height]` from encoded image bytes via Rune's native bounded header
/// probe (`probe_raster`: PNG/APNG, JPEG, WebP, GIF, BMP, ICO, AVIF, JXL, HEIF, EXR, KTX2 + EXIF/`irot`).
pub(crate) fn probe_upright_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    let info = rune::probe_raster(bytes, ImageLimits::new()).ok()?;
    let [w, h] = info.upright_size.unwrap_or(info.encoded_size);
    (w > 0 && h > 0).then_some((w, h))
}

fn cover_cache_path_for(cover_dir: &Path, archive_path: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(archive_path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(cover_cache_path_with_meta(
        cover_dir,
        archive_path,
        meta.len(),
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

pub fn preload_window(
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
    center: usize,
    waker: &Waker,
    rx: &mpsc::Receiver<ReaderCmd>,
    pending: &mut Option<ReaderCmd>,
) {
    let total = cbz.page_count();
    if total == 0 {
        return;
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
    let missing: Vec<usize> = {
        let Ok(mut guard) = out.lock() else { return };
        if let Some(prev) = guard.active_cancel.replace(cancel.clone()) {
            prev.store(true, Ordering::Release);
        }
        guard.current_page = center;
        let keep_lo = center.saturating_sub(16);
        let keep_hi = center.saturating_add(32);
        // Scalar range check — zero per-frame HashSet allocation.
        guard.pages.retain(|&idx, _| idx >= keep_lo && idx <= keep_hi);
        let warm_lo = center.saturating_sub(1);
        let warm_hi = (center + 3).min(total - 1);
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
            return;
        }
        if cancel.load(Ordering::Acquire) {
            return;
        }
        match cbz.read_page_bytes(idx) {
            Ok(bytes) => {
                let dims = probe_upright_dims(&bytes);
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
    index_cbz_entry_with_cache(path, cbz, cache, out, cache_path.as_deref());
}

fn index_cbz_entry_with_cache(
    path: &Path,
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
    cache_path: Option<&Path>,
) {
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
            guard.covers.insert(path.to_path_buf(), img);
        }
    }
}

pub fn spawn_import_pool(
    import_rx: mpsc::Receiver<ImportCmd>,
    cache: Arc<ImageCache>,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
) {
    let queue: Arc<(Mutex<VecDeque<PathBuf>>, Condvar)> =
        Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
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
            let path = {
                let Ok(mut guard) = q.0.lock() else { return };
                while guard.is_empty() {
                    let Ok(next) = q.1.wait(guard) else { return };
                    guard = next;
                }
                guard.pop_front()
            };
            let Some(path) = path else { continue };

            let (has_entry, has_cover) = out
                .lock()
                .map(|g| {
                    (
                        g.library.get_by_path(&path).is_some(),
                        g.covers.contains_key(&path),
                    )
                })
                .unwrap_or((false, false));
            let Some(cache_path) = cover_cache_path_for(&cover_dir, &path) else {
                if let Ok(mut guard) = out.lock() {
                    guard.missing_paths.insert(path.clone());
                }
                let remaining = if let Ok(mut guard) = out.lock() {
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
            if has_entry && !has_cover {
                if let Some(cached) = read_cached_cover_at(&cache_path) {
                    let img = load_cover_poster(&cache, cached);
                    if let Ok(mut guard) = out.lock() {
                        guard.missing_paths.remove(&path);
                        guard.covers.insert(path, img);
                    }
                } else if let Ok(file) = File::open(&path)
                    && let Ok(mut cbz) = CbzArchive::open(file)
                {
                    index_cbz_entry_with_cache(&path, &mut cbz, &cache, &out, Some(&cache_path));
                }
            } else if !(has_entry && has_cover)
                && let Ok(file) = File::open(&path)
                && let Ok(mut cbz) = CbzArchive::open(file)
            {
                index_cbz_entry_with_cache(&path, &mut cbz, &cache, &out, Some(&cache_path));
            }

            let remaining = if let Ok(mut guard) = out.lock() {
                guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
                guard.import_in_flight
            } else {
                0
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

    std::thread::spawn(move || {
        while let Ok(cmd) = import_rx.recv() {
            let paths = match cmd {
                ImportCmd::ImportFiles(paths) => paths,
                ImportCmd::ScanFolder(root) => scan_cbz_folder(&root),
                ImportCmd::RefreshStats => {
                    let bytes = cover_cache_bytes(&cover_cache_dir());
                    if let Ok(mut guard) = out.lock() {
                        guard.cover_cache_bytes = bytes;
                    }
                    waker();
                    continue;
                }
            };
            if paths.is_empty() {
                continue;
            }
            if let Ok(mut guard) = out.lock() {
                guard.import_in_flight += paths.len();
            }
            waker();
            if let Ok(mut guard) = queue.0.lock() {
                guard.extend(paths);
                queue.1.notify_all();
            }
        }
    });
}

pub fn spawn_reader_worker(
    reader_rx: mpsc::Receiver<ReaderCmd>,
    cache: Arc<ImageCache>,
    out: Arc<Mutex<WorkerOut>>,
    incognito: Arc<AtomicBool>,
    waker: Waker,
) {
    std::thread::spawn(move || {
        const ARCHIVE_LRU_CAP: usize = 3;
        let mut archive_lru: VecDeque<(PathBuf, CbzArchive<File>)> =
            VecDeque::with_capacity(ARCHIVE_LRU_CAP);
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
                    let cached_pos = archive_lru.iter().position(|(p, _)| p == &path);
                    let opened: Result<CbzArchive<File>, ruka_core::archive::ArchiveError> =
                        if let Some(pos) = cached_pos {
                            match archive_lru.remove(pos) {
                                Some((_, cbz)) => Ok(cbz),
                                None => File::open(&path).map_err(Into::into).and_then(CbzArchive::open),
                            }
                        } else {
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
                                    guard.probed_dims.clear();
                                    guard.dims_version = guard.dims_version.wrapping_add(1);
                                    guard.failed_pages.clear();
                                }
                                guard.error = None;
                                saved
                            };
                            waker();
                            preload_window(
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
                            archive_lru.push_front((path, cbz));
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
                    if let Some((_, cbz)) = archive_lru.front_mut() {
                        preload_window(
                            cbz,
                            &cache,
                            &out,
                            idx,
                            &waker,
                            &reader_rx,
                            &mut pending,
                        );
                        if !incognito.load(Ordering::Acquire)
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
