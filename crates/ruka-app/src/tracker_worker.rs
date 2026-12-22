//! Background worker for AniList search, offline queue sync, and single-use
//! loopback OAuth 2.0 Implicit Grant callback handling on `127.0.0.1:48621`.
//!
//! OAuth runs on its own short-lived thread guarded by a generation counter so
//! clicking **Connect** again immediately supersedes any previous wait without
//! blocking search or queue syncs.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ruka_core::cache_store::{
    AniListCache, CacheSaveWorker, MAX_ANILIST_COVERS_DIR_BYTES, anilist_avatar_path,
    anilist_banner_path, anilist_cache_dir, anilist_cover_path, anilist_metadata_path,
    prune_cache_dir, read_bounded_image_file, write_bounded_image_file,
};
use ruka_core::persistence::now_epoch_secs;

use ruka_core::tracker::{
    AniListListItem, AniListListStatus, AniListMediaKind, OAUTH_REDIRECT_PORT,
    PendingTrackerUpdate, TrackerError, TrackerProviderKind, TrackerTransport,
    anilist_implicit_url, delete_anilist_list_entry, enqueue_tracker_update,
    fetch_anilist_batch_remote_progress, fetch_anilist_browse_search, fetch_anilist_collection,
    fetch_anilist_details, fetch_anilist_stats, fetch_anilist_viewer, fetch_avatar_bytes,
    load_tracker_token, parse_implicit_token_body, push_tracker_update,
    push_tracker_update_with_remote, save_anilist_list_entry, save_tracker_token, search_tracker,
};
use ruka_core::tracker_tls::default_https_transport;
use rune::{Image, ImageCache, ImageLimits, SurfaceFit, Waker};

use crate::state::WorkerOut;

const CALLBACK_HTML: &str = r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Ruka — AniList</title>
<style>body{font-family:system-ui,sans-serif;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;background:#111;color:#eee}div{text-align:center;max-width:420px;padding:24px}</style>
</head>
<body><div id="msg">Completing AniList connection…</div>
<script>
(function(){
  var m = document.getElementById('msg');
  var h = window.location.hash.replace(/^#/, '');
  var params = new URLSearchParams(h);
  var tok = params.get('access_token');
  if (!tok) { m.textContent = 'Authorization cancelled or no token returned. You can close this tab.'; return; }
  history.replaceState(null, '', window.location.pathname);
  fetch('/token', { method: 'POST', headers: {'Content-Type':'application/x-www-form-urlencoded'}, body: 'access_token=' + encodeURIComponent(tok) })
    .then(function(r){ m.textContent = r.ok ? 'Connected to AniList! You can close this tab and return to Ruka.' : 'Could not save token in Ruka. Please try again.'; })
    .catch(function(){ m.textContent = 'Could not reach Ruka. Please try again.'; });
})();
</script></body></html>"#;

/// Bounded LRU image cache avoiding hard `.clear()` stalls while keeping RAM capped.
struct BoundedImageLru {
    map: HashMap<u64, Image>,
    order: VecDeque<u64>,
    cap: usize,
}

impl BoundedImageLru {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::with_capacity(cap.min(64)),
            order: VecDeque::with_capacity(cap.min(64)),
            cap: cap.max(1),
        }
    }

    fn get(&mut self, id: u64) -> Option<Image> {
        let img = self.map.get(&id)?.clone();
        self.order.retain(|&k| k != id);
        self.order.push_back(id);
        Some(img)
    }

    fn insert(&mut self, id: u64, img: Image) {
        if self.map.insert(id, img).is_some() {
            self.order.retain(|&k| k != id);
        }
        self.order.push_back(id);
        while self.order.len() > self.cap {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            }
        }
    }
}

/// Commands sent from the UI thread to the background tracker worker.
pub enum TrackerCmd {
    Search {
        provider: TrackerProviderKind,
        query: String,
    },
    FlushQueue(Vec<PendingTrackerUpdate>),
    StartOAuth {
        provider: TrackerProviderKind,
        client_id: String,
    },
    FetchDetails {
        media_id: u64,
        force: bool,
    },
    FetchBanner {
        media_id: u64,
        url: String,
        persist_to_disk: bool,
    },
    FetchPriorityCover {
        media_id: u64,
        url: String,
        persist_to_disk: bool,
    },
    FetchViewer,
    FetchList {
        user_id: u64,
        kind: AniListMediaKind,
        status: Option<AniListListStatus>,
        fetch_stats: bool,
    },
    BrowseSearch {
        kind: AniListMediaKind,
        query: String,
    },
    SaveListEntry {
        item: Box<AniListListItem>,
        status: AniListListStatus,
        progress: u32,
        progress_volumes: u32,
        score: f32,
    },
    DeleteListEntry {
        entry_id: u64,
        media_id: u64,
        kind: AniListMediaKind,
    },
    /// Load cached viewer avatar and list cover thumbnails from disk with zero network I/O.
    HydrateCachedCovers,
    /// Clear account-specific cached data (viewer, stats, lists) on disconnect.
    ClearAccountCache,
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 16 * 1024 {
            return None;
        }
    };
    let headers = std::str::from_utf8(&buf[..header_end]).ok()?;
    let content_len = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0)
        .min(16 * 1024);
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8(buf).ok()
}

fn origin_allowed(headers: &str) -> bool {
    let expected = format!("http://127.0.0.1:{OAUTH_REDIRECT_PORT}");
    match headers.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case("origin").then(|| v.trim())
    }) {
        Some(origin) => origin == expected,
        None => true,
    }
}

fn run_oauth_listener(
    provider: TrackerProviderKind,
    client_id: String,
    generation: u64,
    oauth_gen: Arc<AtomicU64>,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
) {
    let bind_addr = format!("127.0.0.1:{OAUTH_REDIRECT_PORT}");
    let listener = match TcpListener::bind(&bind_addr) {
        Ok(l) => l,
        Err(err) => {
            if oauth_gen.load(Ordering::Acquire) == generation {
                if let Ok(mut guard) = out.lock() {
                    guard.tracker_status = Some(format!("Could not bind {bind_addr}: {err}"));
                }
                waker();
            }
            return;
        }
    };

    let auth_url = match provider {
        TrackerProviderKind::AniList => anilist_implicit_url(&client_id),
    };

    if oauth_gen.load(Ordering::Acquire) != generation {
        return;
    }
    if let Ok(mut guard) = out.lock() {
        guard.tracker_oauth_url = Some(auth_url);
        guard.tracker_status = Some(format!(
            "Waiting for {} authorization in your browser…",
            provider.label(),
        ));
    }
    waker();

    let _ = listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut callback_result: Option<Result<(), String>> = None;

    while Instant::now() < deadline && oauth_gen.load(Ordering::Acquire) == generation {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let Some(raw) = read_http_request(&mut stream) else {
                    continue;
                };
                let (headers, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
                let req_line = headers.lines().next().unwrap_or("");
                if req_line.starts_with("GET /callback") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CALLBACK_HTML}",
                        CALLBACK_HTML.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    continue;
                }
                if req_line.starts_with("POST /token") {
                    if !origin_allowed(headers) {
                        let msg = "forbidden";
                        let resp = format!(
                            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",
                            msg.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        callback_result = Some(Err("rejected cross-origin token post".into()));
                        break;
                    }
                    match parse_implicit_token_body(body)
                        .and_then(|tok| save_tracker_token(provider, &tok))
                    {
                        Ok(()) => {
                            let msg = "ok";
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",
                                msg.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            callback_result = Some(Ok(()));
                        }
                        Err(err) => {
                            let msg = "error";
                            let resp = format!(
                                "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{msg}",
                                msg.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            callback_result = Some(Err(err.to_string()));
                        }
                    }
                    break;
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(e) => {
                callback_result = Some(Err(e.to_string()));
                break;
            }
        }
    }

    if oauth_gen.load(Ordering::Acquire) != generation {
        return;
    }
    if let Ok(mut guard) = out.lock() {
        match callback_result {
            Some(Ok(())) => {
                guard.tracker_oauth_connected = Some(provider);
                guard.tracker_status = Some(format!("Connected to {}!", provider.label()));
            }
            Some(Err(err)) => {
                guard.tracker_status = Some(format!("OAuth failed: {err}"));
            }
            None => {
                guard.tracker_status = Some("AniList login timed out after 120s".into());
            }
        }
    }
    waker();
}

fn load_and_store_viewer(
    transport: &dyn TrackerTransport,
    cache: &ImageCache,
    meta_cache: &Arc<Mutex<AniListCache>>,
    save_worker: &CacheSaveWorker,
    out: &Arc<Mutex<WorkerOut>>,
    waker: &Waker,
) {
    let Ok(Some(token)) = load_tracker_token(TrackerProviderKind::AniList) else {
        return;
    };
    let viewer = match fetch_anilist_viewer(transport, &token) {
        Ok(v) => v,
        Err(TrackerError::Unauthorized(_)) => {
            if let Ok(mut guard) = out.lock() {
                guard.tracker_auth_expired = true;
                guard.anilist_viewer = None;
                guard.anilist_avatar = None;
                guard.tracker_status = Some("AniList login expired — please reconnect.".into());
            }
            waker();
            return;
        }
        Err(_) => return,
    };
    let base_dir = anilist_cache_dir();
    let avatar_path = anilist_avatar_path(&base_dir, viewer.id);
    let limits = ImageLimits::new().with_first_frame_only(true);
    let avatar_img = viewer.avatar_url.as_deref().and_then(|url| {
        if let Some(p) = &avatar_path
            && let Some(bytes) = read_bounded_image_file(p)
        {
            return Some(cache.load_resized_with_limits(
                bytes,
                [64.0, 64.0],
                2.0,
                SurfaceFit::Fill,
                limits,
            ));
        }
        let bytes = fetch_avatar_bytes(transport, url).ok()?;
        if let Some(p) = &avatar_path {
            let _ = write_bounded_image_file(p, &bytes);
        }
        Some(cache.load_resized_with_limits(bytes, [64.0, 64.0], 2.0, SurfaceFit::Fill, limits))
    });
    let now = now_epoch_secs();
    if let Ok(mut mc) = meta_cache.lock()
        && mc.set_viewer(viewer.clone(), now)
    {
        save_worker.schedule(mc.clone());
    }
    if let Ok(mut guard) = out.lock() {
        guard.anilist_viewer = Some(viewer);
        if avatar_img.is_some() {
            guard.anilist_avatar = avatar_img;
        }
    }
    waker();
}

struct CoverFetchCtx {
    search_gen: Arc<AtomicU64>,
    transport: Arc<dyn TrackerTransport>,
    cache: Arc<ImageCache>,
    cover_cache: Arc<Mutex<BoundedImageLru>>,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
}

/// Download search poster thumbnails concurrently (up to 4 threads) on a detached thread
/// so image fetches never block syncs or newer searches, and stale results are dropped.
fn spawn_search_covers_fetch(
    generation: u64,
    cover_jobs: Vec<(u64, String)>,
    ctx: CoverFetchCtx,
) {
    let CoverFetchCtx {
        search_gen,
        transport,
        cache,
        cover_cache,
        out,
        waker,
    } = ctx;
    let _ = rune_core::task::spawn_background("ruka-tracker-covers", move || {
        // First serve any already-cached posters immediately with zero network I/O.
        let mut uncached = Vec::new();
        let mut hits = Vec::new();
        if let Ok(mut cc) = cover_cache.lock() {
            for (media_id, url) in cover_jobs {
                if let Some(img) = cc.get(media_id) {
                    hits.push((media_id, img));
                } else {
                    uncached.push((media_id, url));
                }
            }
        }
        if search_gen.load(Ordering::Acquire) != generation {
            return;
        }
        if !hits.is_empty() {
            if let Ok(mut guard) = out.lock() {
                for (id, img) in hits {
                    guard.tracker_search_covers.insert(id, img);
                }
            }
            waker();
        }
        if uncached.is_empty() {
            return;
        }

        let base_dir = anilist_cache_dir();
        let limits = ImageLimits::new().with_first_frame_only(true);
        let jobs = Mutex::new(uncached.into_iter());
        let worker_count = 4usize;
        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                let jobs = &jobs;
                let search_gen = &search_gen;
                let transport = &transport;
                let cache = &cache;
                let cover_cache = &cover_cache;
                let out = &out;
                let waker = &waker;
                let base_dir = &base_dir;
                scope.spawn(move || {
                    loop {
                        if search_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        let next = jobs.lock().ok().and_then(|mut it| it.next());
                        let Some((media_id, url)) = next else {
                            break;
                        };
                        let disk_path = anilist_cover_path(base_dir, media_id);
                        let bytes = if let Some(p) = &disk_path
                            && let Some(b) = read_bounded_image_file(p)
                        {
                            b
                        } else {
                            let Ok(b) = fetch_avatar_bytes(transport.as_ref(), &url) else {
                                continue;
                            };
                            if let Some(p) = &disk_path {
                                let _ = write_bounded_image_file(p, &b);
                            }
                            b
                        };
                        if search_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        let img = cache.load_resized_with_limits(
                            bytes,
                            [96.0, 136.0],
                            2.0,
                            SurfaceFit::Fill,
                            limits,
                        );
                        if let Ok(mut cc) = cover_cache.lock() {
                            cc.insert(media_id, img.clone());
                        }
                        if search_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        if let Ok(mut guard) = out.lock() {
                            guard.tracker_search_covers.insert(media_id, img);
                        }
                        waker();
                    }
                });
            }
        });
    });
}

fn fetch_hub_covers_parallel(
    generation: u64,
    cover_jobs: Vec<(u64, String)>,
    persist_to_disk: bool,
    ctx: CoverFetchCtx,
) {
    if cover_jobs.is_empty() {
        return;
    }
    let CoverFetchCtx {
        search_gen: hub_cover_gen,
        transport,
        cache,
        cover_cache,
        out,
        waker,
    } = ctx;
    let _ = rune_core::task::spawn_background("ruka-anilist-hub-covers", move || {
        let mut hits = Vec::new();
        let mut uncached = Vec::new();
        if let Ok(mut cc) = cover_cache.lock() {
            for (media_id, url) in cover_jobs {
                if let Some(img) = cc.get(media_id) {
                    hits.push((media_id, img));
                } else {
                    uncached.push((media_id, url));
                }
            }
        }
        if hub_cover_gen.load(Ordering::Acquire) != generation {
            return;
        }
        if !hits.is_empty() {
            if let Ok(mut guard) = out.lock() {
                for (id, img) in hits {
                    guard.anilist_hub_covers.insert(id, img);
                }
            }
            waker();
        }
        if uncached.is_empty() {
            return;
        }
        let base_dir = anilist_cache_dir();
        let limits = ImageLimits::new().with_first_frame_only(true);
        let jobs = Mutex::new(uncached.into_iter());
        std::thread::scope(|scope| {
            for _ in 0..4usize {
                let jobs = &jobs;
                let hub_cover_gen = &hub_cover_gen;
                let transport = &transport;
                let cache = &cache;
                let cover_cache = &cover_cache;
                let out = &out;
                let waker = &waker;
                let base_dir = &base_dir;
                scope.spawn(move || {
                    loop {
                        if hub_cover_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        let next = jobs.lock().ok().and_then(|mut it| it.next());
                        let Some((media_id, url)) = next else {
                            break;
                        };
                        let disk_path = anilist_cover_path(base_dir, media_id);
                        let bytes = if let Some(p) = &disk_path
                            && let Some(b) = read_bounded_image_file(p)
                        {
                            b
                        } else {
                            let Ok(b) = fetch_avatar_bytes(transport.as_ref(), &url) else {
                                continue;
                            };
                            if persist_to_disk
                                && let Some(p) = &disk_path
                            {
                                let _ = write_bounded_image_file(p, &b);
                            }
                            b
                        };
                        if hub_cover_gen.load(Ordering::Acquire) != generation {
                            break;
                        }
                        let img = cache.load_resized_with_limits(
                            bytes,
                            [288.0, 412.0],
                            2.0,
                            SurfaceFit::Fill,
                            limits,
                        );
                        if let Ok(mut cc) = cover_cache.lock() {
                            cc.insert(media_id, img.clone());
                        }
                        if let Ok(mut guard) = out.lock() {
                            guard.anilist_hub_covers.insert(media_id, img);
                        }
                        // Stream each thumbnail to the UI immediately as it finishes.
                        waker();
                    }
                });
            }
        });
    });
}

/// Spawn the background tracker worker backed by `rune-http` (zero UI blocking).
pub fn spawn_tracker_worker(
    rx: mpsc::Receiver<TrackerCmd>,
    cache: Arc<ImageCache>,
    initial_meta_cache: AniListCache,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
) {
    let transport: Arc<dyn TrackerTransport> = Arc::new(default_https_transport());
    let oauth_gen = Arc::new(AtomicU64::new(0));
    let search_gen = Arc::new(AtomicU64::new(0));
    let browse_gen = Arc::new(AtomicU64::new(0));
    let hub_cover_gen = Arc::new(AtomicU64::new(0));
    let cover_cache: Arc<Mutex<BoundedImageLru>> =
        Arc::new(Mutex::new(BoundedImageLru::new(128)));
    let hub_cover_cache: Arc<Mutex<BoundedImageLru>> =
        Arc::new(Mutex::new(BoundedImageLru::new(256)));
    let meta_cache: Arc<Mutex<AniListCache>> = Arc::new(Mutex::new(initial_meta_cache));
    let save_worker = CacheSaveWorker::spawn(anilist_metadata_path());
    let cooldown_until: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let _ = rune_core::task::serve("ruka-tracker", rx, move |cmd| {
        match cmd {
                TrackerCmd::HydrateCachedCovers => {
                    let base_dir = anilist_cache_dir();
                    let _ = prune_cache_dir(&base_dir.join("covers"), MAX_ANILIST_COVERS_DIR_BYTES);
                    let limits = ImageLimits::new().with_first_frame_only(true);
                    let (viewer_id, media_ids) = if let Ok(mc) = meta_cache.lock() {
                        let vid = mc.viewer.as_ref().map(|v| v.data.id);
                        let mut ids = Vec::new();
                        if let Some(m) = &mc.manga_list {
                            ids.extend(m.data.iter().map(|i| i.media_id));
                        }
                        if let Some(a) = &mc.anime_list {
                            ids.extend(a.data.iter().map(|i| i.media_id));
                        }
                        (vid, ids)
                    } else {
                        (None, Vec::new())
                    };
                    if let Some(uid) = viewer_id
                        && let Some(p) = anilist_avatar_path(&base_dir, uid)
                        && let Some(bytes) = read_bounded_image_file(&p)
                    {
                        let img = cache.load_resized_with_limits(
                            bytes,
                            [64.0, 64.0],
                            2.0,
                            SurfaceFit::Fill,
                            limits,
                        );
                        if let Ok(mut guard) = out.lock() {
                            guard.anilist_avatar = Some(img);
                        }
                        waker();
                    }
                    let mut loaded = Vec::new();
                    for id in media_ids {
                        if let Some(p) = anilist_cover_path(&base_dir, id)
                            && let Some(bytes) = read_bounded_image_file(&p)
                        {
                            let img = cache.load_resized_with_limits(
                                bytes,
                                [288.0, 412.0],
                                2.0,
                                SurfaceFit::Fill,
                                limits,
                            );
                            if let Ok(mut cc) = hub_cover_cache.lock() {
                                cc.insert(id, img.clone());
                            }
                            loaded.push((id, img));
                        }
                    }
                    if !loaded.is_empty() {
                        if let Ok(mut guard) = out.lock() {
                            for (id, img) in loaded {
                                guard.anilist_hub_covers.insert(id, img);
                            }
                        }
                        waker();
                    }
                }
                TrackerCmd::ClearAccountCache => {
                    if let Ok(mut mc) = meta_cache.lock()
                        && mc.clear_account_data()
                    {
                        save_worker.flush(mc.clone());
                    }
                }
                TrackerCmd::Search { provider, query } => {
                    let generation = search_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    let token = load_tracker_token(provider).ok().flatten();
                    let result =
                        search_tracker(transport.as_ref(), provider, token.as_deref(), &query);
                    if search_gen.load(Ordering::Acquire) != generation {
                        return std::ops::ControlFlow::Continue(());
                    }
                    let cover_jobs: Vec<(u64, String)> = match &result {
                        Ok(items) => items
                            .iter()
                            .filter_map(|m| {
                                m.cover_url.as_deref().map(|u| (m.media_id, u.to_owned()))
                            })
                            .collect(),
                        Err(_) => Vec::new(),
                    };
                    if let Ok(mut guard) = out.lock() {
                        guard.tracker_search_covers.clear();
                        match result {
                            Ok(items) => {
                                let count = items.len();
                                guard.tracker_search_results = items;
                                guard.tracker_search_busy = false;
                                guard.tracker_status = Some(format!(
                                    "Found {count} match(es) on {}",
                                    provider.label()
                                ));
                            }
                            Err(TrackerError::Unauthorized(_)) => {
                                guard.tracker_search_results.clear();
                                guard.tracker_search_busy = false;
                                guard.tracker_auth_expired = true;
                                guard.tracker_status =
                                    Some("AniList login expired — please reconnect.".into());
                            }
                            Err(err) => {
                                guard.tracker_search_results.clear();
                                guard.tracker_search_busy = false;
                                guard.tracker_status =
                                    Some(format!("{} search failed: {err}", provider.label()));
                            }
                        }
                    }
                    waker();
                    // Fetch search poster thumbnails concurrently off the worker thread so
                    // text results appear immediately and syncs/details never wait on images.
                    if !cover_jobs.is_empty() {
                        spawn_search_covers_fetch(
                            generation,
                            cover_jobs,
                            CoverFetchCtx {
                                search_gen: search_gen.clone(),
                                transport: transport.clone(),
                                cache: cache.clone(),
                                cover_cache: cover_cache.clone(),
                                out: out.clone(),
                                waker: waker.clone(),
                            },
                        );
                    }
                }
                TrackerCmd::FlushQueue(raw_queue) => {
                    if raw_queue.is_empty() {
                        return std::ops::ControlFlow::Continue(());
                    }
                    // Coalesce duplicates monotonically before hitting the network.
                    let mut queue = Vec::with_capacity(raw_queue.len());
                    for item in raw_queue {
                        enqueue_tracker_update(&mut queue, item);
                    }
                    // Read OS keyring once per batch rather than on every queued item.
                    let anilist_token = load_tracker_token(TrackerProviderKind::AniList);
                    let token = match &anilist_token {
                        Ok(Some(t)) => t,
                        Ok(None) => {
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_synced_queue = Some(queue);
                                guard.tracker_status =
                                    Some("Sign in to AniList to sync queued progress".into());
                                guard.tracker_sync_toast =
                                    Some("Sign in to AniList to sync queued progress".into());
                            }
                            waker();
                            return std::ops::ControlFlow::Continue(());
                        }
                        Err(err) => {
                            let msg = format!("Sync paused: {err}");
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_synced_queue = Some(queue);
                                guard.tracker_status = Some(msg.clone());
                                guard.tracker_sync_toast = Some(msg);
                            }
                            waker();
                            return std::ops::ControlFlow::Continue(());
                        }
                    };

                    // Pre-fetch remote states for all unique media_ids in ONE single GraphQL query
                    // to cut round-trips roughly in half on multi-item flushes.
                    let mut unique_ids: Vec<u64> = queue.iter().map(|u| u.media_id).collect();
                    unique_ids.sort_unstable();
                    unique_ids.dedup();
                    let remote_map = if unique_ids.len() > 1 {
                        match fetch_anilist_batch_remote_progress(
                            transport.as_ref(),
                            token,
                            &unique_ids,
                        ) {
                            Ok(map) => Some(map),
                            Err(TrackerError::Unauthorized(_)) => {
                                if let Ok(mut guard) = out.lock() {
                                    guard.tracker_auth_expired = true;
                                    guard.tracker_synced_queue = Some(queue);
                                    guard.tracker_status =
                                        Some("AniList login expired — please reconnect.".into());
                                    guard.tracker_sync_toast =
                                        Some("AniList login expired — reconnect in Settings".into());
                                }
                                waker();
                                return std::ops::ControlFlow::Continue(());
                            }
                            Err(TrackerError::RateLimited(_)) => {
                                if let Ok(mut guard) = out.lock() {
                                    guard.tracker_synced_queue = Some(queue);
                                    guard.tracker_status =
                                        Some("AniList rate limited — queued for retry".into());
                                    guard.tracker_sync_toast =
                                        Some("AniList rate limited — will retry later".into());
                                }
                                waker();
                                return std::ops::ControlFlow::Continue(());
                            }
                            Err(_) => None,
                        }
                    } else {
                        None
                    };

                    let mut remaining = Vec::new();
                    let mut synced = 0usize;
                    let mut last_err: Option<String> = None;
                    let mut auth_expired = false;

                    let mut iter = queue.into_iter();
                    while let Some(item) = iter.next() {
                        let res = match remote_map.as_ref().and_then(|m| m.get(&item.media_id)) {
                            Some(remote) => push_tracker_update_with_remote(
                                transport.as_ref(),
                                token,
                                &item,
                                remote,
                            ),
                            None => push_tracker_update(transport.as_ref(), token, &item),
                        };
                        match res {
                            Ok(()) => synced += 1,
                            Err(TrackerError::Unauthorized(_)) => {
                                auth_expired = true;
                                last_err = Some("AniList login expired — reconnect in Settings".into());
                                remaining.push(item);
                                remaining.extend(iter);
                                break;
                            }
                            Err(TrackerError::RateLimited(_)) => {
                                last_err = Some("AniList rate limited — will retry later".into());
                                remaining.push(item);
                                remaining.extend(iter);
                                break;
                            }
                            Err(err) => {
                                last_err = Some(err.to_string());
                                remaining.push(item);
                            }
                        }
                    }

                    let pending_count = remaining.len();
                    let status_msg = match last_err {
                        Some(err) if synced == 0 => format!("Sync paused: {err}"),
                        Some(err) => format!("Synced {synced}; {pending_count} pending ({err})"),
                        None if synced == 1 => "Synced to AniList".into(),
                        None => format!("Synced {synced} updates to AniList"),
                    };
                    if let Ok(mut guard) = out.lock() {
                        if auth_expired {
                            guard.tracker_auth_expired = true;
                        }
                        guard.tracker_synced_queue = Some(remaining);
                        guard.tracker_status = Some(status_msg.clone());
                        guard.tracker_sync_toast = Some(status_msg);
                    }
                    waker();
                }
                TrackerCmd::StartOAuth {
                    provider,
                    client_id,
                } => {
                    let generation = oauth_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    let oauth_gen_c = oauth_gen.clone();
                    let out_c = out.clone();
                    let waker_c = waker.clone();
                    let _ = rune_core::task::spawn("ruka-oauth", move || {
                        run_oauth_listener(
                            provider,
                            client_id,
                            generation,
                            oauth_gen_c,
                            out_c,
                            waker_c,
                        );
                    });
                }
                TrackerCmd::FetchDetails { media_id, force } => {
                    let now = now_epoch_secs();
                    if !force {
                        // Cooldown guard so offline/rate-limited states never spam AniList.
                        if let Ok(cd) = cooldown_until.lock()
                            && let Some(until) = *cd
                            && Instant::now() < until
                        {
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_details_in_flight.remove(&media_id);
                            }
                            return std::ops::ControlFlow::Continue(());
                        }
                        if let Ok(mc) = meta_cache.lock()
                            && !mc.is_details_stale(media_id, now)
                        {
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_details_in_flight.remove(&media_id);
                            }
                            return std::ops::ControlFlow::Continue(());
                        }
                    }
                    let token = load_tracker_token(TrackerProviderKind::AniList)
                        .ok()
                        .flatten();
                    let result = fetch_anilist_details(
                        transport.as_ref(),
                        token.as_deref(),
                        media_id,
                    );
                    match result {
                        Ok(details) => {
                            let banner_job = details
                                .banner_url
                                .as_deref()
                                .map(|u| (details.media_id, u.to_owned()));
                            if let Ok(mut mc) = meta_cache.lock()
                                && mc.set_details(details.clone(), now)
                            {
                                save_worker.schedule(mc.clone());
                            }
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_details_in_flight.remove(&media_id);
                                guard.tracker_details.insert(media_id, details);
                                guard.tracker_details_fetched_at.insert(media_id, now);
                            }
                            if let Some((bid, burl)) = banner_job {
                                let base_dir = anilist_cache_dir();
                                let disk_path = anilist_banner_path(&base_dir, bid);
                                let bytes = if let Some(p) = &disk_path
                                    && let Some(b) = read_bounded_image_file(p)
                                {
                                    Some(b)
                                } else if let Ok(b) = fetch_avatar_bytes(transport.as_ref(), &burl) {
                                    if let Some(p) = &disk_path {
                                        let _ = write_bounded_image_file(p, &b);
                                    }
                                    Some(b)
                                } else {
                                    None
                                };
                                if let Some(b) = bytes {
                                    let limits = ImageLimits::new().with_first_frame_only(true);
                                    let img = cache.load_resized_with_limits(
                                        b,
                                        [1280.0, 320.0],
                                        1.5,
                                        SurfaceFit::Fill,
                                        limits,
                                    );
                                    if let Ok(mut guard) = out.lock() {
                                        guard.anilist_banners_in_flight.remove(&bid);
                                        guard.anilist_banners.insert(bid, img);
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            let cooldown_secs = if matches!(err, TrackerError::RateLimited(_)) {
                                60
                            } else {
                                15
                            };
                            if let Ok(mut cd) = cooldown_until.lock() {
                                *cd = Some(Instant::now() + Duration::from_secs(cooldown_secs));
                            }
                            if let Ok(mut guard) = out.lock() {
                                guard.tracker_details_in_flight.remove(&media_id);
                            }
                        }
                    }
                    waker();
                }
                TrackerCmd::FetchBanner {
                    media_id,
                    url,
                    persist_to_disk,
                } => {
                    let base_dir = anilist_cache_dir();
                    if persist_to_disk {
                        let _ = prune_cache_dir(&base_dir.join("banners"), 64 * 1024 * 1024);
                    }
                    let disk_path = anilist_banner_path(&base_dir, media_id);
                    let bytes = if let Some(p) = &disk_path
                        && let Some(b) = read_bounded_image_file(p)
                    {
                        Some(b)
                    } else if let Ok(b) = fetch_avatar_bytes(transport.as_ref(), &url) {
                        if persist_to_disk
                            && let Some(p) = &disk_path
                        {
                            let _ = write_bounded_image_file(p, &b);
                        }
                        Some(b)
                    } else {
                        None
                    };
                    if let Some(b) = bytes {
                        let limits = ImageLimits::new().with_first_frame_only(true);
                        let img = cache.load_resized_with_limits(
                            b,
                            [1280.0, 320.0],
                            1.5,
                            SurfaceFit::Fill,
                            limits,
                        );
                        if let Ok(mut guard) = out.lock() {
                            guard.anilist_banners_in_flight.remove(&media_id);
                            guard.anilist_banners.insert(media_id, img);
                        }
                    } else if let Ok(mut guard) = out.lock() {
                        guard.anilist_banners_in_flight.remove(&media_id);
                    }
                    waker();
                }
                TrackerCmd::FetchViewer => {
                    load_and_store_viewer(
                        transport.as_ref(),
                        &cache,
                        &meta_cache,
                        &save_worker,
                        &out,
                        &waker,
                    );
                }
                TrackerCmd::FetchPriorityCover {
                    media_id,
                    url,
                    persist_to_disk,
                } => {
                    let transport = transport.clone();
                    let cache = cache.clone();
                    let hub_cover_cache = hub_cover_cache.clone();
                    let out = out.clone();
                    let waker = waker.clone();
                    let _ = rune_core::task::spawn_background("ruka-anilist-priority-cover", move || {
                        let base_dir = anilist_cache_dir();
                        let disk_path = anilist_cover_path(&base_dir, media_id);
                        let bytes = if let Some(p) = &disk_path
                            && let Some(b) = read_bounded_image_file(p)
                        {
                            Some(b)
                        } else if let Ok(b) = fetch_avatar_bytes(transport.as_ref(), &url) {
                            if persist_to_disk
                                && let Some(p) = &disk_path
                            {
                                let _ = write_bounded_image_file(p, &b);
                            }
                            Some(b)
                        } else {
                            None
                        };
                        if let Some(b) = bytes {
                            let limits = ImageLimits::new().with_first_frame_only(true);
                            let img = cache.load_resized_with_limits(
                                b,
                                [288.0, 412.0],
                                2.0,
                                SurfaceFit::Fill,
                                limits,
                            );
                            if let Ok(mut cc) = hub_cover_cache.lock() {
                                cc.insert(media_id, img.clone());
                            }
                            if let Ok(mut guard) = out.lock() {
                                guard.anilist_hub_covers.insert(media_id, img);
                            }
                            waker();
                        }
                    });
                }
                TrackerCmd::FetchList {
                    user_id,
                    kind,
                    status,
                    fetch_stats,
                } => {
                    let Some(token) = load_tracker_token(TrackerProviderKind::AniList)
                        .ok()
                        .flatten()
                    else {
                        if let Ok(mut guard) = out.lock() {
                            guard.anilist_hub_loading = false;
                            guard.anilist_hub_error =
                                Some("Connect AniList in Settings to view your lists.".into());
                        }
                        waker();
                        return std::ops::ControlFlow::Continue(());
                    };
                    let now = now_epoch_secs();
                    let stats_res = if fetch_stats {
                        Some(fetch_anilist_stats(transport.as_ref(), &token))
                    } else {
                        None
                    };
                    let list_res = fetch_anilist_collection(
                        transport.as_ref(),
                        &token,
                        user_id,
                        kind,
                        status,
                    );
                    let mut cover_jobs = Vec::new();
                    let mut merged_snapshot = None;
                    if let Ok(mut guard) = out.lock() {
                        guard.anilist_hub_loading = false;
                        guard.anilist_hub_error = None;
                        if let Some(Ok(stats)) = stats_res {
                            guard.anilist_stats = Some(stats);
                        }
                        match list_res {
                            Ok(fetched) => {
                                for it in &fetched {
                                    if let Some(u) = it.cover_url.as_deref() {
                                        cover_jobs.push((it.media_id, u.to_owned()));
                                    }
                                }
                                let target_list = match kind {
                                    AniListMediaKind::Anime => &mut guard.anilist_anime_list,
                                    AniListMediaKind::Manga => &mut guard.anilist_manga_list,
                                };
                                match status {
                                    None => {
                                        *target_list = fetched;
                                    }
                                    Some(slice_status) => {
                                        // Replace only the fetched status slice; preserve other cached statuses.
                                        let mut new_ids = std::collections::HashSet::with_capacity(fetched.len());
                                        for it in &fetched {
                                            new_ids.insert(it.media_id);
                                        }
                                        target_list.retain(|e| {
                                            e.list_status != Some(slice_status)
                                                && !new_ids.contains(&e.media_id)
                                        });
                                        target_list.extend(fetched);
                                    }
                                }
                                merged_snapshot = Some(target_list.clone());
                                guard.anilist_hub_fetched_at = now;
                            }
                            Err(err) => {
                                if matches!(err, TrackerError::Unauthorized(_)) {
                                    guard.tracker_auth_expired = true;
                                }
                                guard.anilist_hub_error = Some(err.to_string());
                            }
                        }
                    }
                    if let Ok(mut mc) = meta_cache.lock() {
                        let mut dirty = false;
                        if let Some(Ok(stats)) = &stats_res {
                            dirty |= mc.set_stats(*stats, now);
                        }
                        if let Some(snapshot) = merged_snapshot {
                            dirty |= match kind {
                                AniListMediaKind::Anime => mc.set_anime_list(snapshot, now),
                                AniListMediaKind::Manga => mc.set_manga_list(snapshot, now),
                            };
                        }
                        if dirty {
                            save_worker.schedule(mc.clone());
                        }
                    }
                    waker();
                    let cover_gen = hub_cover_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    fetch_hub_covers_parallel(
                        cover_gen,
                        cover_jobs,
                        true,
                        CoverFetchCtx {
                            search_gen: hub_cover_gen.clone(),
                            transport: transport.clone(),
                            cache: cache.clone(),
                            cover_cache: hub_cover_cache.clone(),
                            out: out.clone(),
                            waker: waker.clone(),
                        },
                    );
                }
                TrackerCmd::BrowseSearch { kind, query } => {
                    let generation = browse_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    let token = load_tracker_token(TrackerProviderKind::AniList)
                        .ok()
                        .flatten();
                    let result = fetch_anilist_browse_search(
                        transport.as_ref(),
                        token.as_deref(),
                        &query,
                        kind,
                    );
                    if browse_gen.load(Ordering::Acquire) != generation {
                        return std::ops::ControlFlow::Continue(());
                    }
                    let mut cover_jobs = Vec::new();
                    if let Ok(mut guard) = out.lock() {
                        guard.anilist_browse_loading = false;
                        guard.anilist_browse_kind = kind;
                        match result {
                            Ok(items) => {
                                guard.anilist_hub_error = None;
                                for it in &items {
                                    if let Some(u) = it.cover_url.as_deref() {
                                        cover_jobs.push((it.media_id, u.to_owned()));
                                    }
                                }
                                guard.anilist_browse_results = items;
                            }
                            Err(err) => {
                                guard.anilist_hub_error = Some(err.to_string());
                            }
                        }
                    }
                    waker();
                    let cover_gen = hub_cover_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    // Discover browse covers stay RAM-only (never pollute disk or evict user-list covers).
                    fetch_hub_covers_parallel(
                        cover_gen,
                        cover_jobs,
                        false,
                        CoverFetchCtx {
                            search_gen: hub_cover_gen.clone(),
                            transport: transport.clone(),
                            cache: cache.clone(),
                            cover_cache: hub_cover_cache.clone(),
                            out: out.clone(),
                            waker: waker.clone(),
                        },
                    );
                }
                TrackerCmd::SaveListEntry {
                    item,
                    status,
                    progress,
                    progress_volumes,
                    score,
                } => {
                    let Some(token) = load_tracker_token(TrackerProviderKind::AniList)
                        .ok()
                        .flatten()
                    else {
                        if let Ok(mut guard) = out.lock() {
                            guard.tracker_sync_toast =
                                Some("Sign in to AniList to update your list".into());
                        }
                        waker();
                        return std::ops::ControlFlow::Continue(());
                    };
                    match save_anilist_list_entry(
                        transport.as_ref(),
                        &token,
                        item.media_id,
                        status,
                        progress,
                        progress_volumes,
                        score,
                    ) {
                        Ok(entry_id) => {
                            let mut updated = *item;
                            updated.entry_id = Some(entry_id);
                            updated.list_status = Some(status);
                            updated.progress = progress;
                            updated.progress_volumes = progress_volumes;
                            updated.score = score;
                            let stats_res = fetch_anilist_stats(transport.as_ref(), &token);
                            let now = now_epoch_secs();
                            if let Ok(mut guard) = out.lock() {
                                let list = match updated.kind {
                                    AniListMediaKind::Anime => &mut guard.anilist_anime_list,
                                    AniListMediaKind::Manga => &mut guard.anilist_manga_list,
                                };
                                if let Some(slot) =
                                    list.iter_mut().find(|e| e.media_id == updated.media_id)
                                {
                                    *slot = updated.clone();
                                } else {
                                    list.insert(0, updated.clone());
                                }
                                let list_snapshot = list.clone();
                                if let Ok(mut mc) = meta_cache.lock() {
                                    let mut dirty = match updated.kind {
                                        AniListMediaKind::Anime => mc.set_anime_list(list_snapshot, now),
                                        AniListMediaKind::Manga => mc.set_manga_list(list_snapshot, now),
                                    };
                                    if let Ok(stats) = &stats_res {
                                        dirty |= mc.set_stats(*stats, now);
                                    }
                                    if dirty {
                                        save_worker.schedule(mc.clone());
                                    }
                                }
                                if let Some(slot) = guard
                                    .anilist_browse_results
                                    .iter_mut()
                                    .find(|e| e.media_id == updated.media_id)
                                {
                                    *slot = updated.clone();
                                }
                                if let Ok(stats) = stats_res {
                                    guard.anilist_stats = Some(stats);
                                }
                                guard.tracker_sync_toast = Some(format!(
                                    "Saved \"{}\" · {}",
                                    updated.title,
                                    status.label(updated.kind)
                                ));
                            }
                            waker();
                        }
                        Err(err) => {
                            if let Ok(mut guard) = out.lock() {
                                if matches!(err, TrackerError::Unauthorized(_)) {
                                    guard.tracker_auth_expired = true;
                                }
                                guard.tracker_sync_toast =
                                    Some(format!("AniList update failed: {err}"));
                            }
                            waker();
                        }
                    }
                }
                TrackerCmd::DeleteListEntry {
                    entry_id,
                    media_id,
                    kind,
                } => {
                    let Some(token) = load_tracker_token(TrackerProviderKind::AniList)
                        .ok()
                        .flatten()
                    else {
                        return std::ops::ControlFlow::Continue(());
                    };
                    if delete_anilist_list_entry(transport.as_ref(), &token, entry_id).is_ok() {
                        let stats_res = fetch_anilist_stats(transport.as_ref(), &token);
                        let now = now_epoch_secs();
                        if let Ok(mut guard) = out.lock() {
                            let list = match kind {
                                AniListMediaKind::Anime => &mut guard.anilist_anime_list,
                                AniListMediaKind::Manga => &mut guard.anilist_manga_list,
                            };
                            list.retain(|e| e.media_id != media_id);
                            let list_snapshot = list.clone();
                            if let Ok(mut mc) = meta_cache.lock() {
                                let mut dirty = match kind {
                                    AniListMediaKind::Anime => mc.set_anime_list(list_snapshot, now),
                                    AniListMediaKind::Manga => mc.set_manga_list(list_snapshot, now),
                                };
                                if let Ok(stats) = &stats_res {
                                    dirty |= mc.set_stats(*stats, now);
                                }
                                if dirty {
                                    save_worker.schedule(mc.clone());
                                }
                            }
                            if let Some(slot) = guard
                                .anilist_browse_results
                                .iter_mut()
                                .find(|e| e.media_id == media_id)
                            {
                                slot.entry_id = None;
                                slot.list_status = None;
                                slot.progress = 0;
                                slot.progress_volumes = 0;
                                slot.score = 0.0;
                            }
                            if let Ok(stats) = stats_res {
                                guard.anilist_stats = Some(stats);
                            }
                            guard.tracker_sync_toast = Some("Removed from AniList".into());
                        }
                        waker();
                    }
                }
        }
        std::ops::ControlFlow::Continue(())
    });
}
