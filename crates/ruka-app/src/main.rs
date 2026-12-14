#![forbid(unsafe_code)]

//! Ruka application entry point — CBZ viewer with RTL/LTR/Webtoon modes,
//! double-page spreads, background page preloading, blurred HUD, and context menus.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use ruka_core::archive::CbzArchive;
use ruka_core::cover_cache::{
    clear_cover_cache, cover_cache_bytes, cover_cache_dir, read_cached_cover, write_cached_cover,
};
use ruka_core::input::{Action, InputMode, KEYBINDINGS, KeyPress, resolve_key, shortcut_hint};
use ruka_core::library::{
    LibraryEntry, LibraryFilter, LibraryIndex, SeriesGroup, SortBy, parse_comic_info_metadata,
    scan_cbz_folder,
};
use ruka_core::persistence::{
    BookProgress, PersistedSettings, PersistedState, SaveWorker, ThemeMode, default_state_path,
    load_state, now_epoch_secs,
};
use ruka_core::reader::{
    FitMode, ReadingDirection, SpreadOverride, is_wide_page, smart_spread_pair, step_spread_page,
};
use ruka_core::remote::RemoteSourceConfig;
use ruka_ui::icons;
use ruka_ui::image_pipeline::page_el;
use ruka_ui::primitives::{
    action_icon_button, frost_new_overlays, frosted_bar, media_card, scroll_view,
};
use ruka_ui::shell::{NavSection, ShellState, build_shell};
use ruka_ui::theme::{CardRounding, ruka_kit};
use rune::{
    AppSpec, BackdropBlur, Cx, El, FileDialogOptions, GpuBudget, GrowthSpec, Image, ImageCache,
    Key, KeyEvent, PointerPress, ScrollSpec, TextEdit, Tx, Waker, WindowBackdrop, col, el, icon,
    row, text,
};
use rune_kit::shell::{SidebarRow, Toolbar};
use rune_kit::{
    Badge, Button, Canvas, Dialog, Divider, IconButton, Keybind, ListRow, MenuItem,
    SegmentedControl, Slider, Spinner, Switch, TextInput, Toast, ToastRegion, ZoomPan,
    context_menu,
};

/// Commands sent from the UI thread to the dedicated reader/page worker.
enum ReaderCmd {
    Open(PathBuf),
    LoadWindow(usize),
}

/// Commands sent from the UI thread to the multi-threaded import coordinator.
enum ImportCmd {
    ImportFiles(Vec<PathBuf>),
    ScanFolder(PathBuf),
}

/// Results posted back from the background CBZ workers.
#[derive(Default)]
struct WorkerOut {
    active_path: Option<PathBuf>,
    title: Option<String>,
    page_count: usize,
    current_page: usize,
    pages: HashMap<usize, Image>,
    library: LibraryIndex,
    covers: HashMap<PathBuf, Image>,
    import_in_flight: usize,
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    Appearance,
    Reader,
    Shortcuts,
    Libraries,
}

impl SettingsTab {
    const ALL: [Self; 4] = [Self::Appearance, Self::Reader, Self::Shortcuts, Self::Libraries];

    const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Reader => "Reader",
            Self::Shortcuts => "Shortcuts",
            Self::Libraries => "Libraries",
        }
    }

    const fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Library card geometry and visual style",
            Self::Reader => "Reading direction, spreads, and input mode",
            Self::Shortcuts => "Active keyboard bindings for navigation and reader controls",
            Self::Libraries => "Local folders and remote Komga, OPDS, or WebDAV sources",
        }
    }

    const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Appearance => &icons::LIBRARY,
            Self::Reader => &icons::READER,
            Self::Shortcuts => &icons::KEYBOARD,
            Self::Libraries => &icons::FOLDER_OPEN,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    ResetProgress,
    ClearLibrary,
}

#[derive(Default)]
struct LibraryQueryCache {
    lib_version: u64,
    query: String,
    sort_by: SortBy,
    sort_asc: bool,
    filter: LibraryFilter,
    indices: Vec<usize>,
}

struct State {
    shell: ShellState,
    reading: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    settings_offset: [f32; 2],
    input_mode: InputMode,
    pending_g: bool,
    direction: ReadingDirection,
    fit: FitMode,
    double_spread: bool,
    hud_visible: bool,
    sort_asc: bool,
    card_rounding: CardRounding,
    search_edit: TextEdit,
    bookmarks: HashSet<usize>,
    jump_history: Option<usize>,
    bookmarks_by_path: HashMap<PathBuf, Vec<usize>>,
    spread_overrides_by_path: HashMap<PathBuf, HashMap<usize, SpreadOverride>>,
    progress_meta: HashMap<PathBuf, BookProgress>,
    library_folders: Vec<PathBuf>,
    first_page_is_cover: bool,
    remember_zoom: bool,
    zoom_level: f32,
    webtoon_gapless: bool,
    group_series: bool,
    list_view: bool,
    sort_by: SortBy,
    library_filter: LibraryFilter,
    theme_mode: ThemeMode,
    selected_series: Option<String>,
    selected_paths: HashSet<PathBuf>,
    library_menu: Option<(PointerPress, PathBuf)>,
    properties_path: Option<PathBuf>,
    confirm_action: Option<ConfirmAction>,
    toast_msg: Option<String>,
    toast_until: Option<Instant>,
    zoom_pan: ZoomPan,
    viewport_narrow: AtomicBool,
    last_viewport_width: AtomicU32,
    last_webtoon_prefetch: AtomicUsize,
    last_webtoon_page: AtomicUsize,
    query_cache: RefCell<LibraryQueryCache>,
    remote_sources: Vec<RemoteSourceConfig>,
    reader_menu: Option<PointerPress>,
    cache: Option<Arc<ImageCache>>,
    waker: Option<Waker>,
    reader_tx: Option<mpsc::Sender<ReaderCmd>>,
    import_tx: Option<mpsc::Sender<ImportCmd>>,
    save_worker: Option<SaveWorker>,
    out: Arc<Mutex<WorkerOut>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            shell: ShellState::default(),
            reading: false,
            settings_open: false,
            settings_tab: SettingsTab::default(),
            settings_offset: [0.0, 0.0],
            input_mode: InputMode::Standard,
            pending_g: false,
            direction: ReadingDirection::RightToLeft,
            fit: FitMode::FitPage,
            double_spread: false,
            hud_visible: true,
            sort_asc: true,
            card_rounding: CardRounding::default(),
            search_edit: TextEdit::default(),
            bookmarks: HashSet::new(),
            jump_history: None,
            bookmarks_by_path: HashMap::new(),
            spread_overrides_by_path: HashMap::new(),
            progress_meta: HashMap::new(),
            library_folders: Vec::new(),
            first_page_is_cover: true,
            remember_zoom: false,
            zoom_level: 1.0,
            webtoon_gapless: true,
            group_series: false,
            list_view: false,
            sort_by: SortBy::Title,
            library_filter: LibraryFilter::All,
            theme_mode: ThemeMode::System,
            selected_series: None,
            selected_paths: HashSet::new(),
            library_menu: None,
            properties_path: None,
            confirm_action: None,
            toast_msg: None,
            toast_until: None,
            zoom_pan: ZoomPan::new(),
            viewport_narrow: AtomicBool::new(false),
            last_viewport_width: AtomicU32::new(0.0f32.to_bits()),
            last_webtoon_prefetch: AtomicUsize::new(usize::MAX),
            last_webtoon_page: AtomicUsize::new(usize::MAX),
            query_cache: RefCell::new(LibraryQueryCache::default()),
            remote_sources: Vec::new(),
            reader_menu: None,
            cache: None,
            waker: None,
            reader_tx: None,
            import_tx: None,
            save_worker: None,
            out: Arc::new(Mutex::new(WorkerOut::default())),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.flush_save();
    }
}

impl State {
    fn snapshot_persisted(&self) -> PersistedState {
        let entries = self
            .out
            .lock()
            .map(|g| g.library.entries().to_vec())
            .unwrap_or_default();
        PersistedState {
            version: ruka_core::persistence::STATE_VERSION,
            settings: PersistedSettings {
                input_mode: self.input_mode,
                direction: self.direction,
                fit: self.fit,
                double_spread: self.double_spread,
                sort_asc: self.sort_asc,
                card_rounding: self.card_rounding.index() as u8,
                first_page_is_cover: self.first_page_is_cover,
                remember_zoom: self.remember_zoom,
                zoom_level: self.zoom_level,
                webtoon_gapless: self.webtoon_gapless,
                group_series: self.group_series,
                list_view: self.list_view,
                sort_by: self.sort_by,
                library_filter: self.library_filter,
                theme_mode: self.theme_mode,
            },
            folders: self.library_folders.clone(),
            entries,
            progress: self.progress_meta.clone(),
            bookmarks: self.bookmarks_by_path.clone(),
            spread_overrides: self.spread_overrides_by_path.clone(),
        }
    }

    fn schedule_save(&self) {
        if let Some(worker) = &self.save_worker {
            worker.schedule(self.snapshot_persisted());
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some(msg.into());
        self.toast_until = Some(Instant::now() + Duration::from_millis(3500));
    }

    fn flush_save(&self) {
        if let Some(worker) = &self.save_worker {
            worker.flush_now(self.snapshot_persisted());
        }
    }

    fn open_cbz(&mut self, path: PathBuf) {
        self.flush_save();
        if !self.remember_zoom {
            self.zoom_pan = ZoomPan::new();
        }
        self.jump_history = None;
        self.last_webtoon_prefetch.store(usize::MAX, Ordering::Relaxed);
        self.last_webtoon_page.store(usize::MAX, Ordering::Relaxed);
        self.reading = true;
        self.bookmarks = self
            .bookmarks_by_path
            .get(&path)
            .map(|v| v.iter().copied().collect())
            .unwrap_or_default();
        if let Ok(mut guard) = self.out.lock() {
            let saved_page = guard.library.get_by_path(&path).map_or(0, |e| e.last_page);
            let title = guard
                .library
                .get_by_path(&path)
                .map(|e| e.title.clone())
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Untitled")
                        .to_owned()
                });
            guard.active_path = Some(path.clone());
            guard.title = Some(title);
            guard.current_page = saved_page;
            guard.pages.clear();
            guard.error = None;
        }
        if let Some(tx) = &self.reader_tx {
            let _ = tx.send(ReaderCmd::Open(path));
        }
    }

    fn close_reader(&mut self) {
        self.reading = false;
        self.reader_menu = None;
        self.flush_save();
    }

    fn scan_folder(&mut self, path: PathBuf) {
        self.reading = false;
        self.shell.select(NavSection::Library);
        if !self.library_folders.contains(&path) {
            self.library_folders.push(path.clone());
            self.schedule_save();
        }
        if let Some(tx) = &self.import_tx {
            let _ = tx.send(ImportCmd::ScanFolder(path));
        }
    }

    fn import_files(&mut self, paths: Vec<PathBuf>) {
        self.reading = false;
        self.shell.select(NavSection::Library);
        if let Some(tx) = &self.import_tx {
            let _ = tx.send(ImportCmd::ImportFiles(paths));
        }
    }

    fn step_volume(&mut self, next: bool) {
        let target = {
            let Ok(out) = self.out.lock() else { return };
            let Some(active) = out.active_path.as_deref() else {
                return;
            };
            out.library.adjacent_volume(active, next)
        };
        if let Some(path) = target {
            self.open_cbz(path);
        }
    }

    fn jump_to_page(&mut self, page: usize) {
        let active = {
            let Ok(mut out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            let target = page.min(out.page_count - 1);
            if target == out.current_page {
                return;
            }
            let prev = out.current_page;
            out.current_page = target;
            if let Some(path) = out.active_path.clone() {
                out.library.set_progress(&path, target);
                if let Some(tx) = &self.reader_tx {
                    let _ = tx.send(ReaderCmd::LoadWindow(target));
                }
                Some((path, target, prev))
            } else {
                if let Some(tx) = &self.reader_tx {
                    let _ = tx.send(ReaderCmd::LoadWindow(target));
                }
                None
            }
        };
        if let Some((path, target, prev)) = active {
            self.jump_history = Some(prev);
            if !self.remember_zoom {
                self.zoom_pan = ZoomPan::new();
            }
            let entry = self.progress_meta.entry(path).or_default();
            entry.last_page = target;
            entry.last_read_epoch_secs = now_epoch_secs();
            self.schedule_save();
        }
    }

    fn spread_override_for(&self, path: Option<&Path>, page: usize) -> SpreadOverride {
        path.and_then(|p| self.spread_overrides_by_path.get(p))
            .and_then(|m| m.get(&page).copied())
            .unwrap_or_default()
    }

    fn cycle_spread_override(&mut self) {
        let (path, page) = {
            let Ok(out) = self.out.lock() else { return };
            let Some(path) = out.active_path.clone() else {
                return;
            };
            (path, out.current_page)
        };
        let next = self.spread_override_for(Some(&path), page).next();
        let entry = self.spread_overrides_by_path.entry(path).or_default();
        if next == SpreadOverride::Auto {
            entry.remove(&page);
        } else {
            entry.insert(page, next);
        }
        self.schedule_save();
    }

    /// Move forward (`forward = true`) or backward (`forward = false`), respecting smart spreads.
    fn turn_page(&mut self, forward: bool) {
        let narrow = self.viewport_narrow.load(Ordering::Relaxed);
        let active = {
            let Ok(mut out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            let active_path = out.active_path.clone();
            let pages = &out.pages;
            let overrides = active_path
                .as_deref()
                .and_then(|p| self.spread_overrides_by_path.get(p));
            let next = step_spread_page(
                out.current_page,
                out.page_count,
                self.direction,
                self.double_spread,
                forward,
                self.first_page_is_cover,
                narrow,
                |idx| {
                    pages
                        .get(&idx)
                        .and_then(Image::size)
                        .is_some_and(|[w, h]| is_wide_page(w, h))
                },
                |idx| overrides.and_then(|m| m.get(&idx).copied()).unwrap_or_default(),
            );
            if next == out.current_page {
                return;
            }
            out.current_page = next;
            if let Some(path) = active_path {
                out.library.set_progress(&path, next);
                if let Some(tx) = &self.reader_tx {
                    let _ = tx.send(ReaderCmd::LoadWindow(next));
                }
                Some((path, next))
            } else {
                if let Some(tx) = &self.reader_tx {
                    let _ = tx.send(ReaderCmd::LoadWindow(next));
                }
                None
            }
        };
        if let Some((path, next)) = active {
            if !self.remember_zoom {
                self.zoom_pan = ZoomPan::new();
            }
            let entry = self.progress_meta.entry(path).or_default();
            entry.last_page = next;
            entry.last_read_epoch_secs = now_epoch_secs();
            self.schedule_save();
        }
    }

    fn toggle_bookmark(&mut self) {
        let (p, active_path) = {
            let Ok(out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            (out.current_page, out.active_path.clone())
        };
        if !self.bookmarks.remove(&p) {
            self.bookmarks.insert(p);
        }
        if let Some(path) = active_path {
            let mut list: Vec<usize> = self.bookmarks.iter().copied().collect();
            list.sort_unstable();
            if list.is_empty() {
                self.bookmarks_by_path.remove(&path);
            } else {
                self.bookmarks_by_path.insert(path, list);
            }
            self.schedule_save();
        }
    }

    fn mark_read(&mut self, path: &Path, read: bool) {
        let target_page = {
            let Ok(mut out) = self.out.lock() else { return };
            let Some(entry) = out.library.get_by_path(path) else {
                return;
            };
            let page = if read {
                entry.page_count.saturating_sub(1)
            } else {
                0
            };
            out.library.set_progress(path, page);
            page
        };
        let meta = self.progress_meta.entry(path.to_path_buf()).or_default();
        meta.last_page = target_page;
        if read {
            meta.last_read_epoch_secs = now_epoch_secs();
        }
        self.schedule_save();
    }

    fn remove_from_library(&mut self, path: &Path) {
        if let Ok(mut out) = self.out.lock() {
            out.library.remove_by_path(path);
            out.covers.remove(path);
        }
        self.selected_paths.remove(path);
        self.progress_meta.remove(path);
        self.bookmarks_by_path.remove(path);
        self.spread_overrides_by_path.remove(path);
        self.schedule_save();
    }

    fn batch_mark_read(&mut self, read: bool) {
        let paths: Vec<PathBuf> = self.selected_paths.iter().cloned().collect();
        for p in paths {
            self.mark_read(&p, read);
        }
        self.selected_paths.clear();
    }

    fn batch_remove(&mut self) {
        let paths: Vec<PathBuf> = self.selected_paths.iter().cloned().collect();
        for p in paths {
            self.remove_from_library(&p);
        }
        self.selected_paths.clear();
    }
}

fn preload_window(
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
    if center + 1 <= end {
        order.push(center + 1);
    }
    for idx in (center + 2)..=end {
        order.push(idx);
    }
    for idx in (start..center).rev() {
        order.push(idx);
    }

    let missing: Vec<usize> = {
        let Ok(mut guard) = out.lock() else { return };
        guard.current_page = center;
        guard.pages.retain(|&idx, _| idx.abs_diff(center) <= 32);
        // Warm already-decoded pages in the immediate vicinity so GPU textures stay resident.
        let warm_lo = center.saturating_sub(1);
        let warm_hi = (center + 3).min(total - 1);
        for idx in warm_lo..=warm_hi {
            if let Some(img) = guard.pages.get(&idx) {
                img.warm();
            }
        }
        order
            .into_iter()
            .filter(|idx| !guard.pages.contains_key(idx))
            .collect()
    };

    for (pos, idx) in missing.into_iter().enumerate() {
        if let Ok(newer) = rx.try_recv() {
            *pending = Some(newer);
            return;
        }
        if let Ok(bytes) = cbz.read_page_bytes(idx) {
            let img = cache.load(bytes);
            // Trigger off-UI-thread GPU texture creation and mip upload ahead of page turn.
            img.warm();
            if let Ok(mut guard) = out.lock() {
                guard.pages.insert(idx, img);
            }
            if pos < 2 || pos % 3 == 2 {
                waker();
            }
        }
    }
    waker();
}

fn index_cbz_entry(
    path: &Path,
    cbz: &mut CbzArchive<File>,
    cache: &ImageCache,
    out: &Arc<Mutex<WorkerOut>>,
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
    let cover_dir = cover_cache_dir();
    let cover = if let Some(cached) = read_cached_cover(&cover_dir, path) {
        Some(cache.load_scaled(cached, 180.0, 2.0))
    } else if let Ok(bytes) = cbz.read_page_bytes(cbz.cover_page_index()) {
        let _ = write_cached_cover(&cover_dir, path, &bytes);
        Some(cache.load_scaled(bytes, 180.0, 2.0))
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
    if let Ok(mut guard) = out.lock() {
        guard.library.upsert(entry);
        if let Some(img) = cover {
            guard.covers.insert(path.to_path_buf(), img);
        }
    }
}

fn spawn_import_pool(
    import_rx: mpsc::Receiver<ImportCmd>,
    cache: Arc<ImageCache>,
    out: Arc<Mutex<WorkerOut>>,
    waker: Waker,
) {
    let queue: Arc<(Mutex<VecDeque<PathBuf>>, Condvar)> =
        Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get().clamp(2, 8));

    for _ in 0..workers {
        let q = queue.clone();
        let cache = cache.clone();
        let out = out.clone();
        let waker = waker.clone();
        std::thread::spawn(move || {
            loop {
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
                if has_entry && !has_cover
                    && let Some(cached) = read_cached_cover(&cover_cache_dir(), &path)
                {
                    let img = cache.load_scaled(cached, 180.0, 2.0);
                    if let Ok(mut guard) = out.lock() {
                        guard.covers.insert(path.clone(), img);
                    }
                } else if !(has_entry && has_cover)
                    && let Ok(file) = File::open(&path)
                    && let Ok(mut cbz) = CbzArchive::open(file)
                {
                    index_cbz_entry(&path, &mut cbz, &cache, &out);
                }

                if let Ok(mut guard) = out.lock() {
                    guard.import_in_flight = guard.import_in_flight.saturating_sub(1);
                }
                waker();
            }
        });
    }

    std::thread::spawn(move || {
        while let Ok(cmd) = import_rx.recv() {
            let paths = match cmd {
                ImportCmd::ImportFiles(paths) => paths,
                ImportCmd::ScanFolder(root) => scan_cbz_folder(&root),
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

fn setup(s: &mut State, waker: Waker) {
    let state_path = default_state_path();
    let persisted = load_state(&state_path);
    s.input_mode = persisted.settings.input_mode;
    s.direction = persisted.settings.direction;
    s.fit = persisted.settings.fit;
    s.double_spread = persisted.settings.double_spread;
    s.sort_asc = persisted.settings.sort_asc;
    s.card_rounding = CardRounding::from_index(persisted.settings.card_rounding as usize);
    s.first_page_is_cover = persisted.settings.first_page_is_cover;
    s.remember_zoom = persisted.settings.remember_zoom;
    s.zoom_level = persisted.settings.zoom_level;
    s.webtoon_gapless = persisted.settings.webtoon_gapless;
    s.group_series = persisted.settings.group_series;
    s.list_view = persisted.settings.list_view;
    s.sort_by = persisted.settings.sort_by;
    s.library_filter = persisted.settings.library_filter;
    s.theme_mode = persisted.settings.theme_mode;
    s.library_folders = persisted.folders;
    s.bookmarks_by_path = persisted.bookmarks;
    s.spread_overrides_by_path = persisted.spread_overrides;
    s.progress_meta = persisted.progress;

    let mut entries = persisted.entries;
    for entry in &mut entries {
        if let Some(prog) = s.progress_meta.get(&entry.path) {
            entry.last_page = prog.last_page.min(entry.page_count.saturating_sub(1));
        }
    }
    let cover_paths: Vec<PathBuf> = entries
        .iter()
        .map(|e| e.path.clone())
        .filter(|p| p.exists())
        .collect();
    if let Ok(mut guard) = s.out.lock() {
        guard.library = LibraryIndex::from_entries(entries);
    }

    s.save_worker = Some(SaveWorker::spawn(state_path));

    ImageCache::set_gpu_budget(Some(GpuBudget {
        resident: 512 * 1024 * 1024,
        volatile: 256 * 1024 * 1024,
    }));
    let cache = Arc::new(ImageCache::new(waker.clone()));
    s.cache = Some(cache.clone());
    s.waker = Some(waker.clone());

    let (reader_tx, reader_rx) = mpsc::channel::<ReaderCmd>();
    let (import_tx, import_rx) = mpsc::channel::<ImportCmd>();
    let out = s.out.clone();
    s.reader_tx = Some(reader_tx);
    if !cover_paths.is_empty() {
        let _ = import_tx.send(ImportCmd::ImportFiles(cover_paths));
    }
    s.import_tx = Some(import_tx);

    spawn_import_pool(import_rx, cache.clone(), out.clone(), waker.clone());

    std::thread::spawn(move || {
        let mut archive: Option<CbzArchive<File>> = None;
        let mut pending: Option<ReaderCmd> = None;

        loop {
            let cmd = match pending.take() {
                Some(c) => c,
                None => match reader_rx.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                },
            };

            // Coalesce queued LoadWindow commands so rapid page turns jump to the latest page.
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
                    match File::open(&path).map_err(Into::into).and_then(CbzArchive::open) {
                        Ok(mut cbz) => {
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
                                guard.pages.clear();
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
                                index_cbz_entry(&path, &mut cbz, &cache, &out);
                                waker();
                            }
                            archive = Some(cbz);
                        }
                        Err(err) => {
                            archive = None;
                            if let Ok(mut guard) = out.lock() {
                                guard.error = Some(err.to_string());
                            }
                            waker();
                        }
                    }
                }
                ReaderCmd::LoadWindow(idx) => {
                    if let Some(cbz) = archive.as_mut() {
                        preload_window(
                            cbz,
                            &cache,
                            &out,
                            idx,
                            &waker,
                            &reader_rx,
                            &mut pending,
                        );
                        if let Ok(mut guard) = out.lock()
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

    if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) {
        s.open_cbz(path);
    }
}

fn reader_hud(s: &State, out: &WorkerOut, is_full_screen: bool, k: &rune_kit::Kit) -> El {
    let current = out.current_page + 1;
    let total = out.page_count;
    let bookmarked = s.bookmarks.contains(&out.current_page);

    let scrubber = Slider::new("page-scrubber", current as f32)
        .range(1.0..=total.max(1) as f32)
        .step(1.0)
        .knobless()
        .label("Page")
        .value_text(format!("{current} / {total}"))
        .on_change(|st: &mut State, v, _| {
            st.jump_to_page((v.round().max(1.0) as usize).saturating_sub(1));
        })
        .build(k);

    let bm_btn = action_icon_button(&icons::BOOKMARK, Action::ToggleBookmark, s.input_mode)
        .pressed(bookmarked)
        .on_press(|st: &mut State| st.toggle_bookmark())
        .build(k);

    let fit_btn = IconButton::new(&icons::FIT)
        .help(format!(
            "Fit: {} ({})",
            s.fit.label(),
            shortcut_hint(Action::CycleFit, s.input_mode)
        ))
        .on_press(|st: &mut State, tx: &mut Tx| {
            st.fit = st.fit.next();
            st.zoom_pan.fit(tx);
            st.schedule_save();
        })
        .build(k);

    let fs_btn = action_icon_button(&icons::FULLSCREEN, Action::ToggleFullscreen, s.input_mode)
        .pressed(is_full_screen)
        .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_full_screen())
        .build(k);

    let mut content = row()
        .gap(12.0)
        .center_y()
        .child(
            text(format!("{current} / {total}"))
                .font(k.ty.small_medium)
                .color(k.c.text_base),
        )
        .child(el().w(220.0).child(scrubber));
    if !s.zoom_pan.fitted() {
        let pct = (s.zoom_pan.scale() * 100.0).round() as u32;
        content = content.child(
            Button::new(format!("{pct}%"))
                .on_press(|st: &mut State, tx: &mut Tx| st.zoom_pan.fit(tx))
                .build(k),
        );
    }
    frosted_bar(k, content.child(fit_btn).child(bm_btn).child(fs_btn))
}

fn reader_content_size(
    left: Option<&Image>,
    right: Option<&Image>,
    fit: FitMode,
    pane: [f32; 2],
) -> [f32; 2] {
    let dim = |img: Option<&Image>| -> [f32; 2] {
        img.and_then(Image::size)
            .map_or([800.0, 1200.0], |[w, h]| [w.max(1) as f32, h.max(1) as f32])
    };
    let [lw, lh] = dim(left);
    let (base_w, base_h) = if let Some(r) = right {
        let [rw, rh] = dim(Some(r));
        let h = lh.max(rh);
        let lw_s = lw * (h / lh);
        let rw_s = rw * (h / rh);
        (lw_s + 4.0 + rw_s, h)
    } else {
        (lw, lh)
    };
    match fit {
        FitMode::FitPage | FitMode::Original => [base_w, base_h],
        FitMode::FitWidth => {
            let s = pane[0] / base_w.max(1.0);
            [pane[0], (base_h * s).max(1.0)]
        }
        FitMode::FitHeight => {
            let s = pane[1] / base_h.max(1.0);
            [(base_w * s).max(1.0), pane[1]]
        }
    }
}

fn reader_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_size: [f32; 2],
    is_full_screen: bool,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    let Some(out) = out else {
        return el().w_full().h_full();
    };
    if let Some(err) = out.error.as_deref() {
        return col()
            .w_full()
            .h_full()
            .center()
            .child(text(err).font(k.ty.body).color(k.c.danger.fg));
    }
    if out.page_count == 0 {
        return col()
            .w_full()
            .h_full()
            .center()
            .child(text("No CBZ loaded").font(k.ty.body).color(k.c.text_muted));
    }

    let canvas = if s.direction == ReadingDirection::VerticalScroll {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .growth(GrowthSpec::default())
            .virtual_rows::<State>(
                out.page_count,
                960.0,
                |_, i| Cow::Owned(format!("page-{i}")),
                move |st, i| {
                    st.last_webtoon_page.store(i, Ordering::Relaxed);
                    let img = st
                        .out
                        .lock()
                        .ok()
                        .and_then(|o| o.pages.get(&i).cloned());
                    if let Some(img) = img {
                        img.warm();
                        let gap = if st.webtoon_gapless { 0.0 } else { 8.0 };
                        el().w_full()
                            .center()
                            .pb(gap)
                            .child(page_el(&img, FitMode::FitWidth))
                    } else {
                        if st.last_webtoon_prefetch.swap(i, Ordering::Relaxed) != i
                            && let Some(tx) = &st.reader_tx
                        {
                            let _ = tx.send(ReaderCmd::LoadWindow(i));
                        }
                        el().w_full().h(pane_size[1].max(600.0)).center()
                    }
                },
            )
    } else {
        let narrow = s.viewport_narrow.load(Ordering::Relaxed);
        let overrides = out
            .active_path
            .as_deref()
            .and_then(|p| s.spread_overrides_by_path.get(p));
        let (left_idx, right_idx) = smart_spread_pair(
            out.current_page,
            out.page_count,
            s.direction,
            s.double_spread,
            s.first_page_is_cover,
            narrow,
            |idx| {
                out.pages
                    .get(&idx)
                    .and_then(Image::size)
                    .is_some_and(|[w, h]| is_wide_page(w, h))
            },
            |idx| overrides.and_then(|m| m.get(&idx).copied()).unwrap_or_default(),
        );
        let left_img = left_idx.and_then(|idx| out.pages.get(&idx));
        let right_img = right_idx.and_then(|idx| out.pages.get(&idx));
        if left_img.is_none() && right_img.is_none() {
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .gap(8.0)
                .child(Spinner::new().size(28.0).essential(true).build(k))
                .child(
                    text("Loading page…")
                        .font(k.ty.caption())
                        .color(k.c.text_muted),
                )
        } else {
            let mut r = row().w_full().h_full().gap(4.0);
            if let Some(img) = left_img {
                r = r.child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .child(page_el(img, s.fit).key("reader-page-left")),
                );
            }
            if let Some(img) = right_img {
                r = r.child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .child(page_el(img, s.fit).key("reader-page-right")),
                );
            }
            let content_size = reader_content_size(left_img, right_img, s.fit, pane_size);
            Canvas::new(|st: &mut State| &mut st.zoom_pan, content_size, r)
                .key("reader-zoom-canvas")
                .grows(true)
                .padding(0.0)
                .min_scale(0.25)
                .max_scale(8.0)
                .label("Reader Canvas")
                .build(&s.zoom_pan, pane_size)
        }
    };

    let trigger = canvas
        .on_press(|st: &mut State| st.hud_visible = !st.hud_visible)
        .on_secondary_press(|st: &mut State, p, _| st.reader_menu = Some(p));

    let mut menu = context_menu("reader-menu", trigger, s.reader_menu)
        .item(
            MenuItem::new("Bookmark Page")
                .icon(&icons::BOOKMARK)
                .shortcut(shortcut_hint(Action::ToggleBookmark, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.toggle_bookmark();
                }),
        );
    if let Some(prev) = s.jump_history {
        menu = menu.item(
            MenuItem::new(format!("Jump Back (p.{})", prev + 1))
                .icon(&icons::CHEVRON_LEFT)
                .on_select(move |st: &mut State| {
                    st.reader_menu = None;
                    st.jump_to_page(prev);
                }),
        );
    }
    let mut sorted_bm: Vec<usize> = s.bookmarks.iter().copied().collect();
    sorted_bm.sort_unstable();
    for bm in sorted_bm.into_iter().take(5) {
        menu = menu.item(
            MenuItem::new(format!("Bookmark: p.{}", bm + 1))
                .icon(&icons::BOOKMARK)
                .on_select(move |st: &mut State| {
                    st.reader_menu = None;
                    st.jump_to_page(bm);
                }),
        );
    }
    let menu_trigger = menu
        .item(
            MenuItem::new("Double-Page Spread")
                .icon(&icons::SPREAD)
                .shortcut(shortcut_hint(Action::ToggleDoubleSpread, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.double_spread = !st.double_spread;
                    st.schedule_save();
                }),
        )
        .item(
            MenuItem::new(
                s.spread_override_for(out.active_path.as_deref(), out.current_page)
                    .label(),
            )
            .icon(&icons::SPREAD)
            .on_select(|st: &mut State| {
                st.reader_menu = None;
                st.cycle_spread_override();
            }),
        )
        .item(
            MenuItem::new(format!("Fit: {}", s.fit.label()))
                .icon(&icons::READER)
                .shortcut(shortcut_hint(Action::CycleFit, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.fit = st.fit.next();
                    st.schedule_save();
                }),
        )
        .item(
            MenuItem::new("Previous Volume")
                .icon(&icons::CHEVRON_LEFT)
                .shortcut(shortcut_hint(Action::PrevVolume, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.step_volume(false);
                }),
        )
        .item(
            MenuItem::new("Next Volume")
                .icon(&icons::CHEVRON_RIGHT)
                .shortcut(shortcut_hint(Action::NextVolume, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.step_volume(true);
                }),
        )
        .item(
            MenuItem::new(format!("Mode: {}", s.direction.next().label()))
                .icon(&icons::READER)
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.direction = st.direction.next();
                    st.schedule_save();
                }),
        )
        .on_close(|st: &mut State| st.reader_menu = None)
        .build(k, overlays);

    let mut layered = el()
        .w_full()
        .h_full()
        .grow(1.0)
        .child(menu_trigger.w_full().h_full());
    if s.direction != ReadingDirection::VerticalScroll && s.zoom_pan.fitted() {
        let rtl = s.direction == ReadingDirection::RightToLeft;
        let left_zone = el()
            .key("reader-turn-left")
            .w(56.0)
            .h_full()
            .center()
            .cursor(rune::Cursor::Pointer)
            .hover_fill(k.c.surface_float.alpha(0.35))
            .on_press(move |st: &mut State| st.turn_page(rtl))
            .child(icon(&icons::CHEVRON_LEFT, 20.0).color(k.c.icon_faint));
        let right_zone = el()
            .key("reader-turn-right")
            .w(56.0)
            .h_full()
            .center()
            .cursor(rune::Cursor::Pointer)
            .hover_fill(k.c.surface_float.alpha(0.35))
            .on_press(move |st: &mut State| st.turn_page(!rtl))
            .child(icon(&icons::CHEVRON_RIGHT, 20.0).color(k.c.icon_faint));
        layered = layered.child(
            row()
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .justify_between()
                .child(left_zone)
                .child(right_zone),
        );
    }
    if s.hud_visible {
        layered = layered.child(
            col()
                .w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .pb(16.0)
                .justify_end()
                .items_center()
                .child(reader_hud(s, out, is_full_screen, k)),
        );
    }
    layered
}

fn library_item_menu(
    menu_key: String,
    trigger: El,
    path: &Path,
    selected: bool,
    anchor: Option<PointerPress>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    let reveal_path = path.to_path_buf();
    let read_path = path.to_path_buf();
    let unread_path = path.to_path_buf();
    let sel_path = path.to_path_buf();
    let prop_path = path.to_path_buf();
    let rem_path = path.to_path_buf();

    context_menu(menu_key, trigger, anchor)
        .item(
            MenuItem::new("Reveal in File Manager")
                .icon(&icons::FOLDER_OPEN)
                .on_select_tx(move |st: &mut State, tx: &mut Tx| {
                    st.library_menu = None;
                    let _ = tx.reveal_path(&reveal_path);
                }),
        )
        .item(
            MenuItem::new("Mark as Read")
                .icon(&icons::CHECK)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.mark_read(&read_path, true);
                }),
        )
        .item(
            MenuItem::new("Mark as Unread")
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.mark_read(&unread_path, false);
                }),
        )
        .item(
            MenuItem::new(if selected { "Deselect" } else { "Select" })
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    if !st.selected_paths.remove(&sel_path) {
                        st.selected_paths.insert(sel_path.clone());
                    }
                }),
        )
        .item(
            MenuItem::new("Properties…")
                .icon(&icons::INFO)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.properties_path = Some(prop_path.clone());
                }),
        )
        .item(
            MenuItem::new("Remove from Library")
                .icon(&icons::CLOSE)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.remove_from_library(&rem_path);
                }),
        )
        .on_close(|st: &mut State| st.library_menu = None)
        .build(k, overlays)
}

fn library_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_w: f32,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    let search_bar = el().key("library-search-scope").child(
        TextInput::new(&s.search_edit)
            .leading_icon(&icons::SEARCH)
            .placeholder("Search CBZ library...")
            .width(Some(220.0))
            .on_edit(|st: &mut State| &mut st.search_edit)
            .build(k),
    );

    let filter_btn = IconButton::new(&icons::FILTER)
        .pressed(s.library_filter != LibraryFilter::All)
        .help(format!("Filter: {}", s.library_filter.label()))
        .on_press(|st: &mut State| {
            st.library_filter = st.library_filter.next();
            st.schedule_save();
        })
        .build(k);

    let sort_mode_icon = match s.sort_by {
        SortBy::Title => &icons::SORT,
        SortBy::LastRead => &icons::CLOCK,
        SortBy::Progress => &icons::STAR,
        SortBy::DateAdded => &icons::CALENDAR,
    };
    let sort_mode_btn = IconButton::new(sort_mode_icon)
        .help(s.sort_by.label())
        .on_press(|st: &mut State| {
            st.sort_by = st.sort_by.next();
            st.schedule_save();
        })
        .build(k);

    let sort_dir_icon = if s.sort_asc {
        &icons::CHEVRON_UP
    } else {
        &icons::CHEVRON_DOWN
    };
    let sort_btn = IconButton::new(sort_dir_icon)
        .help(if s.sort_asc { "Ascending" } else { "Descending" })
        .on_press(|st: &mut State| {
            st.sort_asc = !st.sort_asc;
            st.schedule_save();
        })
        .build(k);

    let list_toggle = IconButton::new(if s.list_view { &icons::GRID } else { &icons::LIST })
        .help(if s.list_view { "Grid View" } else { "List View" })
        .on_press(|st: &mut State| {
            st.list_view = !st.list_view;
            st.schedule_save();
        })
        .build(k);

    let import_files_btn = IconButton::new(&icons::PLUS)
        .help("Import CBZ Files")
        .on_press(|_: &mut State, tx: &mut Tx| {
            let opts = FileDialogOptions {
                title: "Import CBZ Archives".into(),
                ..Default::default()
            }
            .filter("CBZ Archives", &["cbz"]);
            tx.open_files(opts, |st: &mut State, res, _| {
                if let Ok(Some(paths)) = res {
                    st.import_files(paths);
                }
            });
        })
        .build(k);

    let add_folder_btn = IconButton::new(&icons::FOLDER_OPEN)
        .help("Add Library Folder")
        .on_press(|_: &mut State, tx: &mut Tx| {
            let opts = FileDialogOptions {
                title: "Select Manga/Comic Folder".into(),
                ..Default::default()
            };
            tx.open_folder(opts, |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.scan_folder(path);
                }
            });
        })
        .build(k);

    let total_count = out.map_or(0, |o| o.library.len());
    let importing = out.map_or(0, |o| o.import_in_flight);
    let mut title_row = row()
        .gap(8.0)
        .center_y()
        .grow(1.0)
        .child(text("Library").font(k.ty.body_medium).color(k.c.text_base))
        .child(Badge::new(format!("{total_count}")).build(k));
    if importing > 0 {
        title_row = title_row
            .child(Spinner::new().size(14.0).essential(true).build(k))
            .child(
                text(format!("Importing {importing}…"))
                    .font(k.ty.caption())
                    .color(k.c.text_muted),
            );
    }
    let header = row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .child(title_row)
        .child(search_bar)
        .child(filter_btn)
        .child(sort_mode_btn)
        .child(sort_btn)
        .child(list_toggle)
        .child(import_files_btn)
        .child(add_folder_btn);

    let Some(out) = out else {
        return col().w_full().h_full().child(header);
    };

    if let Some(series_name) = s.selected_series.as_deref() {
        return series_details_view(s, out, series_name, k);
    }

    if s.group_series {
        let groups = out.library.series_groups(&s.search_edit.text, s.sort_asc);
        if !groups.is_empty() {
            let mut grid = row().w_full().px(20.0).py(16.0).gap(16.0).wrap();
            for (g_idx, group) in groups.into_iter().enumerate() {
                let sub = format!("{} volumes", group.entry_indices.len());
                let progress = if group.total_pages > 0 && group.read_pages > 0 {
                    Some((group.read_pages as f32 / group.total_pages as f32).min(1.0))
                } else {
                    None
                };
                let cover = out.covers.get(&group.cover_path);
                let name = group.name.clone();
                let card = el()
                    .key(format!("series-card-{g_idx}"))
                    .w(180.0)
                    .on_press(move |st: &mut State| st.selected_series = Some(name.clone()))
                    .child(media_card(&group.name, Some(&sub), progress, cover, k));
                grid = grid.child(card);
            }
            return col()
                .w_full()
                .h_full()
                .child(header)
                .child(scroll_view(ScrollSpec::default(), grid));
        }
    }

    let indices: Vec<usize> = {
        let lib_ver = out.library.version();
        let mut cache = s.query_cache.borrow_mut();
        if cache.lib_version != lib_ver
            || cache.query != s.search_edit.text
            || cache.sort_by != s.sort_by
            || cache.sort_asc != s.sort_asc
            || cache.filter != s.library_filter
        {
            let timestamps: HashMap<PathBuf, (u64, u64)> = s
                .progress_meta
                .iter()
                .map(|(p, m)| (p.clone(), (m.last_read_epoch_secs, m.date_added_epoch_secs)))
                .collect();
            cache.indices = out.library.query_sorted(
                &s.search_edit.text,
                s.sort_by,
                s.sort_asc,
                s.library_filter,
                &timestamps,
            );
            cache.lib_version = lib_ver;
            cache.query.clear();
            cache.query.push_str(&s.search_edit.text);
            cache.sort_by = s.sort_by;
            cache.sort_asc = s.sort_asc;
            cache.filter = s.library_filter;
        }
        cache.indices.clone()
    };
    if indices.is_empty() {
        let import_cta = Button::new("Import CBZ Files")
            .icon(&icons::PLUS)
            .on_press(|_: &mut State, tx: &mut Tx| {
                let opts = FileDialogOptions {
                    title: "Import CBZ Archives".into(),
                    ..Default::default()
                }
                .filter("CBZ Archives", &["cbz"]);
                tx.open_files(opts, |st: &mut State, res, _| {
                    if let Ok(Some(paths)) = res {
                        st.import_files(paths);
                    }
                });
            })
            .build(k);

        let folder_cta = Button::new("Add Folder")
            .icon(&icons::FOLDER_OPEN)
            .on_press(|_: &mut State, tx: &mut Tx| {
                let opts = FileDialogOptions {
                    title: "Select Manga/Comic Folder".into(),
                    ..Default::default()
                };
                tx.open_folder(opts, |st: &mut State, res, _| {
                    if let Ok(Some(path)) = res {
                        st.scan_folder(path);
                    }
                });
            })
            .build(k);

        let empty_msg = if out.library.is_empty() {
            "Import CBZ archives or add a manga folder to build your library"
        } else {
            "No manga match your search"
        };

        return col()
            .w_full()
            .h_full()
            .child(header)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .center()
                    .gap(12.0)
                    .px(24.0)
                    .child(icon(&icons::LIBRARY, 36.0).color(k.c.icon_faint))
                    .child(
                        text(empty_msg)
                            .font(k.ty.body)
                            .color(k.c.text_muted),
                    )
                    .child(row().gap(8.0).child(import_cta).child(folder_cta)),
            );
    }

    let batch_bar = if s.selected_paths.is_empty() {
        None
    } else {
        Some(
            row()
                .w_full()
                .px(20.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(k.c.surface_float)
                .backdrop_blur(if k.metrics.popup_backdrop.is_some() {
                    BackdropBlur::new(16.0).saturate(1.3)
                } else {
                    BackdropBlur::default()
                })
                .child(
                    text(format!("{} selected", s.selected_paths.len()))
                        .font(k.ty.small_medium)
                        .color(k.c.text_base),
                )
                .child(
                    IconButton::new(&icons::CIRCLE_CHECK)
                        .help("Mark Selected Read")
                        .on_press(|st: &mut State| st.batch_mark_read(true))
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::EYE_OFF)
                        .help("Mark Selected Unread")
                        .on_press(|st: &mut State| st.batch_mark_read(false))
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::TRASH)
                        .help("Remove Selected")
                        .on_press(|st: &mut State| st.batch_remove())
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::CLOSE)
                        .help("Clear Selection")
                        .on_press(|st: &mut State| st.selected_paths.clear())
                        .build(k),
                ),
        )
    };

    let mut root = col().w_full().h_full().child(header);
    if let Some(bar) = batch_bar {
        root = root.child(bar);
    }

    if s.list_view {
        let count = indices.len();
        let k_row = k.clone();
        return root.child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(20.0)
                .py(12.0)
                .scroll(ScrollSpec::default())
                .growth(GrowthSpec::default())
                .virtual_rows::<State>(
                    count,
                    52.0,
                    |st, i| {
                        let idx = st.query_cache.borrow().indices.get(i).copied().unwrap_or(i);
                        Cow::Owned(format!("library-row-{idx}"))
                    },
                    move |st, i| {
                        let idx = st.query_cache.borrow().indices.get(i).copied().unwrap_or(i);
                        let Ok(out) = st.out.lock() else {
                            return el().w_full().h(52.0);
                        };
                        let Some(entry) = out.library.get(idx) else {
                            return el().w_full().h(52.0);
                        };
                        let path = entry.path.clone();
                        let open_path = path.clone();
                        let menu_path = path.clone();
                        let sub = format!("p.{} / {}", entry.last_page + 1, entry.page_count);
                        let selected = st.selected_paths.contains(&path);
                        let trailing_el = if selected {
                            icon(&icons::CIRCLE_CHECK, 14.0).color(k_row.c.border_focus)
                        } else if entry.page_count > 0
                            && entry.last_page + 1 >= entry.page_count
                        {
                            icon(&icons::CHECK, 14.0).color(k_row.c.icon_faint)
                        } else {
                            el()
                        };
                        let item = ListRow::new(&entry.title)
                            .description(sub)
                            .selected(selected)
                            .trailing(trailing_el)
                            .on_press(move |app: &mut State| app.open_cbz(open_path.clone()))
                            .build(&k_row);
                        let row_el = el().w_full().pb(4.0).child(item).on_secondary_press(
                            move |app: &mut State, p, _| {
                                app.library_menu = Some((p, menu_path.clone()));
                            },
                        );
                        let anchor = st
                            .library_menu
                            .as_ref()
                            .and_then(|(p, mp)| (*mp == path).then_some(*p));
                        let mut row_overlays = Vec::new();
                        let wrapped = library_item_menu(
                            format!("lib-row-menu-{idx}"),
                            row_el,
                            &path,
                            selected,
                            anchor,
                            &k_row,
                            &mut row_overlays,
                        );
                        if row_overlays.is_empty() {
                            wrapped
                        } else {
                            el().w_full().child(wrapped).children(row_overlays)
                        }
                    },
                ),
        );
    }

    let cols = ((pane_w - 40.0 + 16.0) / (180.0 + 16.0)).floor().max(1.0) as usize;
    let row_count = indices.len().div_ceil(cols);
    let k_grid = k.clone();
    // Keep non-virtualized grid when <= 24 items so overlays mount in root `overlays` layer
    // and headless tests can inspect `library-card-{idx}` directly; virtualize larger libraries.
    if indices.len() <= 24 {
        let mut grid = row().w_full().px(20.0).py(16.0).gap(16.0).wrap();
        for idx in indices {
            if let Some(entry) = out.library.get(idx) {
                let sub = match entry.series.as_deref() {
                    Some(series) if !series.is_empty() && series != entry.title => {
                        format!("{series} · p.{}/{}", entry.last_page + 1, entry.page_count)
                    }
                    _ => format!("{} pages · p.{}", entry.page_count, entry.last_page + 1),
                };
                let progress = if entry.page_count > 1 && entry.last_page > 0 {
                    Some((entry.last_page + 1) as f32 / entry.page_count as f32)
                } else {
                    None
                };
                let cover = out.covers.get(&entry.path);
                let path = entry.path.clone();
                let open_path = path.clone();
                let menu_path = path.clone();
                let selected = s.selected_paths.contains(&path);
                let mut card_inner = el()
                    .key(format!("library-card-{idx}"))
                    .w(180.0)
                    .on_press(move |st: &mut State| st.open_cbz(open_path.clone()))
                    .on_secondary_press(move |st: &mut State, p, _| {
                        st.library_menu = Some((p, menu_path.clone()));
                    })
                    .child(media_card(
                        &entry.title,
                        Some(&sub),
                        progress,
                        cover,
                        k,
                    ));
                if selected {
                    card_inner = card_inner.border(2.0, k.c.border_focus).radius(k.radius.md);
                }
                let anchor = s
                    .library_menu
                    .as_ref()
                    .and_then(|(p, mp)| (*mp == path).then_some(*p));
                let card = library_item_menu(
                    format!("lib-card-menu-{idx}"),
                    card_inner,
                    &path,
                    selected,
                    anchor,
                    k,
                    overlays,
                );
                grid = grid.child(card);
            }
        }
        return root.child(scroll_view(ScrollSpec::default(), grid));
    }

    root.child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(20.0)
            .py(16.0)
            .scroll(ScrollSpec::default())
            .growth(GrowthSpec::default())
            .virtual_rows::<State>(
                row_count,
                340.0,
                |_, r_idx| Cow::Owned(format!("library-grid-row-{r_idx}")),
                move |st, r_idx| {
                    let indices_slice: Vec<usize> = {
                        let cache = st.query_cache.borrow();
                        let start = r_idx * cols;
                        let end = (start + cols).min(cache.indices.len());
                        if start < end {
                            cache.indices[start..end].to_vec()
                        } else {
                            Vec::new()
                        }
                    };
                    let Ok(out) = st.out.lock() else {
                        return el().w_full().h(340.0);
                    };
                    let mut grid_row = row().w_full().gap(16.0).pb(16.0);
                    let mut row_overlays = Vec::new();
                    for idx in indices_slice {
                        if let Some(entry) = out.library.get(idx) {
                            let sub = match entry.series.as_deref() {
                                Some(series) if !series.is_empty() && series != entry.title => {
                                    format!(
                                        "{series} · p.{}/{}",
                                        entry.last_page + 1,
                                        entry.page_count
                                    )
                                }
                                _ => format!(
                                    "{} pages · p.{}",
                                    entry.page_count,
                                    entry.last_page + 1
                                ),
                            };
                            let progress = if entry.page_count > 1 && entry.last_page > 0 {
                                Some((entry.last_page + 1) as f32 / entry.page_count as f32)
                            } else {
                                None
                            };
                            let cover = out.covers.get(&entry.path);
                            let path = entry.path.clone();
                            let open_path = path.clone();
                            let menu_path = path.clone();
                            let selected = st.selected_paths.contains(&path);
                            let mut card_inner = el()
                                .key(format!("library-card-{idx}"))
                                .w(180.0)
                                .on_press(move |app: &mut State| app.open_cbz(open_path.clone()))
                                .on_secondary_press(move |app: &mut State, p, _| {
                                    app.library_menu = Some((p, menu_path.clone()));
                                })
                                .child(media_card(
                                    &entry.title,
                                    Some(&sub),
                                    progress,
                                    cover,
                                    &k_grid,
                                ));
                            if selected {
                                card_inner = card_inner
                                    .border(2.0, k_grid.c.border_focus)
                                    .radius(k_grid.radius.md);
                            }
                            let anchor = st
                                .library_menu
                                .as_ref()
                                .and_then(|(p, mp)| (*mp == path).then_some(*p));
                            let card = library_item_menu(
                                format!("lib-card-menu-{idx}"),
                                card_inner,
                                &path,
                                selected,
                                anchor,
                                &k_grid,
                                &mut row_overlays,
                            );
                            grid_row = grid_row.child(card);
                        }
                    }
                    if row_overlays.is_empty() {
                        grid_row
                    } else {
                        el().w_full().child(grid_row).children(row_overlays)
                    }
                },
            ),
    )
}

fn series_details_view(
    _s: &State,
    out: &WorkerOut,
    series_name: &str,
    k: &rune_kit::Kit,
) -> El {
    let groups = out.library.series_groups("", true);
    let group: Option<SeriesGroup> = groups.into_iter().find(|g| g.name == series_name);

    let back_btn = IconButton::new(&icons::CHEVRON_LEFT)
        .help("Back to Library")
        .on_press(|st: &mut State| st.selected_series = None)
        .build(k);

    let header = row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .child(back_btn)
        .child(
            text(series_name)
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        );

    let Some(group) = group else {
        return col().w_full().h_full().child(header).child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .child(text("Series not found").font(k.ty.body).color(k.c.text_muted)),
        );
    };

    let first_entry = group.entry_indices.first().and_then(|&i| out.library.get(i));
    let continue_entry = group
        .entry_indices
        .iter()
        .filter_map(|&i| out.library.get(i))
        .find(|e| e.last_page > 0 && e.last_page + 1 < e.page_count)
        .or(first_entry);

    let cover_box = el()
        .size(160.0, 224.0)
        .radius(k.radius.lg)
        .continuous_corners()
        .clip_soft(0.0)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base)
        .child(match out.covers.get(&group.cover_path) {
            Some(img) => ruka_ui::image_pipeline::cover_el(img),
            None => el().w_full().h_full().center().child(
                icon(&icons::LIBRARY, 32.0).color(k.c.icon_faint),
            ),
        });

    let mut info_col = col().grow(1.0).gap(8.0).child(
        text(format!("{} volumes · {} pages", group.entry_indices.len(), group.total_pages))
            .font(k.ty.caption())
            .color(k.c.text_muted),
    );
    if let Some(meta) = first_entry.map(|e| &e.meta) {
        let mut badges = row().gap(6.0).wrap();
        if let Some(writer) = meta.writer.as_deref() {
            badges = badges.child(Badge::new(writer).build(k));
        }
        if let Some(pub_name) = meta.publisher.as_deref() {
            badges = badges.child(Badge::new(pub_name).build(k));
        }
        if let Some(year) = meta.year {
            badges = badges.child(Badge::new(format!("{year}")).build(k));
        }
        if let Some(genre) = meta.genre.as_deref() {
            badges = badges.child(Badge::new(genre).build(k));
        }
        info_col = info_col.child(badges);
        if let Some(summary) = meta.summary.as_deref() {
            info_col = info_col.child(
                text(summary)
                    .font(k.ty.body)
                    .color(k.c.text_muted)
                    .wrap(),
            );
        }
    }
    if let Some(entry) = continue_entry {
        let label = if entry.last_page > 0 {
            format!("Continue {} (p.{})", entry.title, entry.last_page + 1)
        } else {
            format!("Start {}", entry.title)
        };
        let path = entry.path.clone();
        info_col = info_col.child(
            Button::new(label)
                .icon(&icons::READER)
                .on_press(move |st: &mut State| st.open_cbz(path.clone()))
                .build(k),
        );
    }

    let hero = row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(20.0)
        .child(cover_box)
        .child(info_col);

    let mut grid = row().w_full().px(20.0).py(12.0).gap(16.0).wrap();
    for idx in group.entry_indices {
        if let Some(entry) = out.library.get(idx) {
            let sub = format!("{} pages · p.{}", entry.page_count, entry.last_page + 1);
            let progress = if entry.page_count > 1 && entry.last_page > 0 {
                Some((entry.last_page + 1) as f32 / entry.page_count as f32)
            } else {
                None
            };
            let path = entry.path.clone();
            let card = el()
                .key(format!("series-vol-{idx}"))
                .w(180.0)
                .on_press(move |st: &mut State| st.open_cbz(path.clone()))
                .child(media_card(
                    &entry.title,
                    Some(&sub),
                    progress,
                    out.covers.get(&entry.path),
                    k,
                ));
            grid = grid.child(card);
        }
    }

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(scroll_view(
            ScrollSpec::default(),
            col().w_full().child(hero).child(grid),
        ))
}

fn continue_reading_view(s: &State, out: Option<&WorkerOut>, k: &rune_kit::Kit) -> El {
    let header = row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(10.0)
        .center_y()
        .child(
            text("Continue Reading")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        );
    let Some(out) = out else {
        return col().w_full().h_full().child(header);
    };

    let mut in_progress: Vec<(u64, usize, &LibraryEntry)> = out
        .library
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| e.last_page > 0)
        .map(|(i, e)| {
            let ts = s
                .progress_meta
                .get(&e.path)
                .map_or(0, |p| p.last_read_epoch_secs);
            (ts, i, e)
        })
        .collect();
    in_progress.sort_by(|a, b| b.0.cmp(&a.0));

    if in_progress.is_empty() {
        return col()
            .w_full()
            .h_full()
            .child(header)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .center()
                    .gap(8.0)
                    .child(icon(&icons::BOOKMARK, 36.0).color(k.c.icon_faint))
                    .child(
                        text("No books in progress yet. Open a CBZ from your Library to start.")
                            .font(k.ty.body)
                            .color(k.c.text_muted),
                    ),
            );
    }

    let mut grid = row().w_full().px(20.0).py(16.0).gap(16.0).wrap();
    for (_, idx, entry) in in_progress {
        let sub = format!("p.{} / {}", entry.last_page + 1, entry.page_count);
        let progress = if entry.page_count > 1 {
            Some(((entry.last_page + 1) as f32 / entry.page_count as f32).min(1.0))
        } else {
            None
        };
        let path = entry.path.clone();
        let card = el()
            .key(format!("continue-card-{idx}"))
            .w(180.0)
            .on_press(move |st: &mut State| st.open_cbz(path.clone()))
            .child(media_card(
                &entry.title,
                Some(&sub),
                progress,
                out.covers.get(&entry.path),
                k,
            ));
        grid = grid.child(card);
    }

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(scroll_view(ScrollSpec::default(), grid))
}

/// Grouped preference card in Apple System Settings / GNOME Adwaita style.
fn pref_group(title: &str, rows: Vec<El>, k: &rune_kit::Kit) -> El {
    let mut group = col()
        .w_full()
        .radius(k.radius.lg)
        .continuous_corners()
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base);

    let len = rows.len();
    for (idx, item) in rows.into_iter().enumerate() {
        group = group.child(item);
        if idx + 1 < len {
            group = group.child(Divider::horizontal().build(k));
        }
    }

    col()
        .w_full()
        .gap(8.0)
        .child(
            text(title)
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .px(4.0),
        )
        .child(group)
}

/// Single preference row with title, optional subtitle, and trailing control.
fn pref_row(title: &str, subtitle: Option<&str>, control: El, k: &rune_kit::Kit) -> El {
    let mut copy = col()
        .grow(1.0)
        .gap(2.0)
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_base));
    if let Some(sub) = subtitle {
        copy = copy.child(text(sub).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }
    row()
        .w_full()
        .px(14.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .child(copy)
        .child(control)
}

fn settings_pane_content(s: &State, k: &rune_kit::Kit) -> El {
    let vim_on = s.input_mode == InputMode::Vim;
    let heading = col()
        .w_full()
        .gap(2.0)
        .child(
            text(s.settings_tab.label())
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text(s.settings_tab.subtitle())
                .font(k.ty.caption())
                .color(k.c.text_muted),
        );

    let body = match s.settings_tab {
        SettingsTab::Appearance => {
            let theme_control = SegmentedControl::new(
                &ThemeMode::LABELS,
                Some(s.theme_mode.index()),
            )
            .fit()
            .label("Theme Mode")
            .on_pick(|st: &mut State, idx, _| {
                st.theme_mode = ThemeMode::from_index(idx);
                st.schedule_save();
            })
            .build(k);

            let rounding_control = SegmentedControl::new(
                &CardRounding::LABELS,
                Some(s.card_rounding.index()),
            )
            .fit()
            .label("Card Corner Rounding")
            .on_pick(|st: &mut State, idx, _| {
                st.card_rounding = CardRounding::from_index(idx);
                st.schedule_save();
            })
            .build(k);

            let preview_tile = el()
                .size(34.0, 44.0)
                .radius(k.radius.md)
                .continuous_corners()
                .fill(k.c.layer_03)
                .border(1.0, k.c.border_strong);

            let group_switch = Switch::new(s.group_series)
                .on_toggle(|st: &mut State| {
                    st.group_series = !st.group_series;
                    st.selected_series = None;
                    st.schedule_save();
                })
                .build(k);

            pref_group(
                "Interface & Cards",
                vec![
                    pref_row(
                        "Theme Mode",
                        Some("Follow OS appearance or force Light / Dark theme"),
                        theme_control,
                        k,
                    ),
                    pref_row(
                        "Group by Series",
                        Some("Group volumes by ComicInfo series or parent folder in Library"),
                        group_switch,
                        k,
                    ),
                    pref_row(
                        "Corner Rounding",
                        Some("Adjust corner roundness across cards, controls, and dialogs"),
                        rounding_control,
                        k,
                    ),
                    pref_row(
                        "Corner Preview",
                        Some("Live preview of the active corner radius"),
                        preview_tile,
                        k,
                    ),
                ],
                k,
            )
        }
        SettingsTab::Reader => {
            let dir_idx = match s.direction {
                ReadingDirection::RightToLeft => 0,
                ReadingDirection::LeftToRight => 1,
                ReadingDirection::VerticalScroll => 2,
            };
            let dir_control =
                SegmentedControl::new(&["Manga (RTL)", "Comic (LTR)", "Webtoon"], Some(dir_idx))
                    .fit()
                    .label("Reading Direction")
                    .on_pick(|st: &mut State, idx, _| {
                        st.direction = match idx {
                            1 => ReadingDirection::LeftToRight,
                            2 => ReadingDirection::VerticalScroll,
                            _ => ReadingDirection::RightToLeft,
                        };
                        st.schedule_save();
                    })
                    .build(k);

            let spread_switch = Switch::new(s.double_spread)
                .on_toggle(|st: &mut State| {
                    st.double_spread = !st.double_spread;
                    st.schedule_save();
                })
                .build(k);

            let cover_switch = Switch::new(s.first_page_is_cover)
                .on_toggle(|st: &mut State| {
                    st.first_page_is_cover = !st.first_page_is_cover;
                    st.schedule_save();
                })
                .build(k);

            let remember_zoom_switch = Switch::new(s.remember_zoom)
                .on_toggle(|st: &mut State| {
                    st.remember_zoom = !st.remember_zoom;
                    st.schedule_save();
                })
                .build(k);

            let webtoon_gapless_switch = Switch::new(s.webtoon_gapless)
                .on_toggle(|st: &mut State| {
                    st.webtoon_gapless = !st.webtoon_gapless;
                    st.schedule_save();
                })
                .build(k);

            let vim_switch = Switch::new(vim_on)
                .on_toggle(|st: &mut State| {
                    st.input_mode = if st.input_mode == InputMode::Vim {
                        InputMode::Standard
                    } else {
                        InputMode::Vim
                    };
                    st.pending_g = false;
                    st.schedule_save();
                })
                .build(k);

            pref_group(
                "Reading & Navigation",
                vec![
                    pref_row(
                        "Reading Direction",
                        Some("Page turn order and layout mode for opened CBZ volumes"),
                        dir_control,
                        k,
                    ),
                    pref_row(
                        "Double-Page Spread",
                        Some("Display two pages side-by-side in Manga and Comic modes"),
                        spread_switch,
                        k,
                    ),
                    pref_row(
                        "First Page as Cover",
                        Some("Keep page 1 solo in double-page spread mode"),
                        cover_switch,
                        k,
                    ),
                    pref_row(
                        "Remember Zoom",
                        Some("Keep zoom level when turning pages or switching books"),
                        remember_zoom_switch,
                        k,
                    ),
                    pref_row(
                        "Gapless Webtoon Strip",
                        Some("Remove vertical spacing between pages in Webtoon mode"),
                        webtoon_gapless_switch,
                        k,
                    ),
                    pref_row(
                        "Vim Mode",
                        Some("Use h/j/k/l, gg/G, m, and / across the app"),
                        vim_switch,
                        k,
                    ),
                ],
                k,
            )
        }
        SettingsTab::Shortcuts => {
            let mode_badge = Badge::new(if vim_on { "Vim Mode" } else { "Standard Mode" }).build(k);
            let mut rows = Vec::with_capacity(KEYBINDINGS.len() + 1);
            rows.push(pref_row(
                "Active Keymap",
                Some("Switch between Standard and Vim keymaps in Reader preferences"),
                mode_badge,
                k,
            ));
            for entry in KEYBINDINGS {
                let cap = Keybind::new(&[entry.hint(s.input_mode)]).keep_case().build(k);
                rows.push(pref_row(entry.label, None, cap, k));
            }
            pref_group("Keyboard Shortcuts", rows, k)
        }
        SettingsTab::Libraries => {
            let mut folder_rows: Vec<El> = s
                .library_folders
                .iter()
                .map(|folder| {
                    let rescan_path = folder.clone();
                    let remove_path = folder.clone();
                    let label = folder.to_string_lossy().into_owned();
                    let actions = row()
                        .gap(6.0)
                        .child(
                            IconButton::new(&icons::REFRESH)
                                .help("Rescan Folder")
                                .on_press(move |st: &mut State| st.scan_folder(rescan_path.clone()))
                                .build(k),
                        )
                        .child(
                            IconButton::new(&icons::TRASH)
                                .help("Remove Folder")
                                .on_press(move |st: &mut State| {
                                    st.library_folders.retain(|p| p != &remove_path);
                                    st.schedule_save();
                                })
                                .build(k),
                        );
                    pref_row(&label, None, actions, k)
                })
                .collect();
            if folder_rows.is_empty() {
                folder_rows.push(pref_row(
                    "No folders added",
                    Some("Add a manga or comic folder to scan for CBZ archives"),
                    Button::new("Add Folder")
                        .icon(&icons::PLUS)
                        .on_press(|_: &mut State, tx: &mut Tx| {
                            let opts = FileDialogOptions {
                                title: "Select Manga/Comic Folder".into(),
                                ..Default::default()
                            };
                            tx.open_folder(opts, |st: &mut State, res, _| {
                                if let Ok(Some(path)) = res {
                                    st.scan_folder(path);
                                }
                            });
                        })
                        .build(k),
                    k,
                ));
            }

            let cache_bytes = cover_cache_bytes(&cover_cache_dir());
            let cache_label = if cache_bytes >= 1024 * 1024 {
                format!("{:.1} MB", cache_bytes as f64 / (1024.0 * 1024.0))
            } else {
                format!("{} KB", cache_bytes / 1024)
            };

            let data_group = pref_group(
                "Data & Cache",
                vec![
                    pref_row(
                        "Disk Cover Cache",
                        Some("Cached cover thumbnails for instant library startup"),
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(Badge::new(cache_label).build(k))
                            .child(
                                IconButton::new(&icons::TRASH)
                                    .help("Clear Cover Cache")
                                    .on_press(|st: &mut State| {
                                        let _ = clear_cover_cache(&cover_cache_dir());
                                        st.show_toast("Cover cache cleared");
                                    })
                                    .build(k),
                            ),
                        k,
                    ),
                    pref_row(
                        "Reading Progress",
                        Some("Reset last-read page and bookmarks for all volumes"),
                        IconButton::new(&icons::REFRESH)
                            .help("Reset Reading Progress")
                            .on_press(|st: &mut State| {
                                st.confirm_action = Some(ConfirmAction::ResetProgress);
                            })
                            .build(k),
                        k,
                    ),
                    pref_row(
                        "Library Index",
                        Some("Remove all indexed CBZ entries from Ruka (files stay on disk)"),
                        IconButton::new(&icons::TRASH)
                            .help("Clear Library Index")
                            .on_press(|st: &mut State| {
                                st.confirm_action = Some(ConfirmAction::ClearLibrary);
                            })
                            .build(k),
                        k,
                    ),
                ],
                k,
            );

            let count_badge = Badge::new(format!("{}", s.remote_sources.len())).build(k);
            let remote_sub = if s.remote_sources.is_empty() {
                "No Komga, OPDS, or WebDAV sources configured"
            } else {
                "Configured remote sources sync progress and chapters"
            };
            col()
                .w_full()
                .gap(16.0)
                .child(pref_group("Local Folders", folder_rows, k))
                .child(data_group)
                .child(pref_group(
                    "Remote Sources",
                    vec![pref_row(
                        "Komga, OPDS & WebDAV",
                        Some(remote_sub),
                        count_badge,
                        k,
                    )],
                    k,
                ))
        }
    };

    scroll_view(
        ScrollSpec::default(),
        col()
            .w_full()
            .px(22.0)
            .py(18.0)
            .gap(16.0)
            .child(heading)
            .child(body),
    )
}

fn settings_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    let mut rail = col()
        .w(176.0)
        .h_full()
        .px(10.0)
        .py(12.0)
        .gap(4.0)
        .fill(k.c.bg_deep);
    for tab in SettingsTab::ALL {
        rail = rail.child(
            SidebarRow::new(tab.label())
                .icon(tab.icon())
                .selected(s.settings_tab == tab)
                .on_select(move |st: &mut State, _| st.settings_tab = tab)
                .build(k),
        );
    }

    let split = row()
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .child(rail)
        .child(Divider::vertical().build(k))
        .child(
            col()
                .grow(1.0)
                .h_full()
                .min_h(0.0)
                .child(settings_pane_content(s, k)),
        );

    Dialog::new("settings-modal", "Preferences")
        .open(s.settings_open)
        .modal(true)
        .click_outside(false)
        .width(680.0)
        .height(490.0)
        .movable(s.settings_offset, |st: &mut State, at| st.settings_offset = at)
        .on_close(|st: &mut State| st.settings_open = false)
        .child(split)
        .build(k, overlays);
}

fn properties_modal(
    s: &State,
    out: Option<&WorkerOut>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) {
    let Some(path) = s.properties_path.as_deref() else {
        return;
    };
    let Some(entry) = out.and_then(|o| o.library.get_by_path(path)) else {
        return;
    };
    let mut rows = vec![
        pref_row("Title", None, text(&entry.title).font(k.ty.small_medium).color(k.c.text_base), k),
        pref_row(
            "Pages",
            None,
            text(format!("{} (at p.{})", entry.page_count, entry.last_page + 1))
                .font(k.ty.small_medium)
                .color(k.c.text_base),
            k,
        ),
    ];
    if let Some(series) = entry.series.as_deref() {
        rows.push(pref_row("Series", None, text(series).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(num) = entry.meta.number.as_deref() {
        rows.push(pref_row("Number", None, text(num).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(writer) = entry.meta.writer.as_deref() {
        rows.push(pref_row("Writer", None, text(writer).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(penciller) = entry.meta.penciller.as_deref() {
        rows.push(pref_row("Penciller", None, text(penciller).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(publisher) = entry.meta.publisher.as_deref() {
        rows.push(pref_row("Publisher", None, text(publisher).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(year) = entry.meta.year {
        rows.push(pref_row("Year", None, text(format!("{year}")).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    if let Some(genre) = entry.meta.genre.as_deref() {
        rows.push(pref_row("Genre", None, text(genre).font(k.ty.small_medium).color(k.c.text_base), k));
    }
    let mut body_col = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .child(pref_group("ComicInfo & File", rows, k));
    if let Some(summary) = entry.meta.summary.as_deref() {
        body_col = body_col.child(pref_group(
            "Summary",
            vec![col()
                .w_full()
                .px(14.0)
                .py(12.0)
                .child(text(summary).font(k.ty.body).color(k.c.text_muted).wrap())],
            k,
        ));
    }
    body_col = body_col.child(pref_group(
        "File Path",
        vec![col().w_full().px(14.0).py(12.0).child(
            text(entry.path.to_string_lossy().into_owned())
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap(),
        )],
        k,
    ));

    Dialog::new("properties-dialog", "Properties")
        .open(true)
        .width(500.0)
        .height(460.0)
        .on_close(|st: &mut State| st.properties_path = None)
        .child(scroll_view(ScrollSpec::default(), body_col))
        .build(k, overlays);
}

fn confirm_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    let Some(action) = s.confirm_action else {
        return;
    };
    let (title, body, confirm_label) = match action {
        ConfirmAction::ResetProgress => (
            "Reset Reading Progress?",
            "This will reset the last-read page and bookmarks for all volumes.",
            "Reset Progress",
        ),
        ConfirmAction::ClearLibrary => (
            "Clear Library Index?",
            "This removes all entries from Ruka. Your CBZ files on disk are not deleted.",
            "Clear Library",
        ),
    };
    let content = col()
        .w_full()
        .px(20.0)
        .py(20.0)
        .gap(16.0)
        .child(text(body).font(k.ty.body).color(k.c.text_muted).wrap())
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .on_press(|st: &mut State| st.confirm_action = None)
                        .build(k),
                )
                .child(
                    Button::new(confirm_label)
                        .on_press(move |st: &mut State| {
                            st.confirm_action = None;
                            match action {
                                ConfirmAction::ResetProgress => {
                                    st.progress_meta.clear();
                                    st.bookmarks.clear();
                                    st.bookmarks_by_path.clear();
                                    if let Ok(mut out) = st.out.lock() {
                                        let entries: Vec<LibraryEntry> = out
                                            .library
                                            .entries()
                                            .iter()
                                            .cloned()
                                            .map(|mut e| {
                                                e.last_page = 0;
                                                e
                                            })
                                            .collect();
                                        out.library = LibraryIndex::from_entries(entries);
                                    }
                                    st.show_toast("Reading progress reset");
                                }
                                ConfirmAction::ClearLibrary => {
                                    st.selected_paths.clear();
                                    st.selected_series = None;
                                    if let Ok(mut out) = st.out.lock() {
                                        out.library = LibraryIndex::default();
                                        out.covers.clear();
                                    }
                                    st.show_toast("Library cleared");
                                }
                            }
                            st.schedule_save();
                        })
                        .build(k),
                ),
        );

    Dialog::new("confirm-dialog", title)
        .open(true)
        .width(420.0)
        .height(190.0)
        .on_close(|st: &mut State| st.confirm_action = None)
        .child(content)
        .build(k, overlays);
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (vw, vh) = cx.unoccluded_viewport_size();
    s.viewport_narrow.store(vw < vh, Ordering::Relaxed);
    s.last_viewport_width.store(vw.to_bits(), Ordering::Relaxed);
    let dark = match s.theme_mode {
        ThemeMode::System => cx.system_dark(),
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    };
    let compositor_blur = cx.window_backdrop_supported(WindowBackdrop::Blur);
    let reduced_transparency = cx.system_reduced_transparency();
    let k = ruka_kit(
        dark,
        cx.system_text_scale(),
        s.card_rounding,
        compositor_blur,
        reduced_transparency,
    );
    let mut overlays = Vec::new();
    let out = s.out.lock().ok();
    let title = if s.reading {
        out.as_ref()
            .and_then(|o| o.title.as_deref())
            .unwrap_or("Ruka")
    } else {
        match s.shell.active {
            NavSection::ContinueReading => "Continue Reading",
            NavSection::Library => s.selected_series.as_deref().unwrap_or("Library"),
        }
    };

    let open_btn = action_icon_button(&icons::FOLDER_OPEN, Action::OpenArchive, s.input_mode)
        .on_press(|_: &mut State, tx: &mut Tx| {
            let opts = FileDialogOptions {
                title: "Open CBZ Archive".into(),
                ..Default::default()
            }
            .filter("CBZ Archives", &["cbz"]);
            tx.open_file(opts, |s: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    s.open_cbz(path);
                }
            });
        })
        .build(&k);

    let dir_icon = if s.direction == ReadingDirection::VerticalScroll {
        &icons::VERTICAL_SCROLL
    } else {
        &icons::READER
    };
    let dir_btn = IconButton::new(dir_icon)
        .help(s.direction.label())
        .on_press(|s: &mut State| {
            s.direction = s.direction.next();
            s.schedule_save();
        })
        .build(&k);

    let spread_btn = action_icon_button(&icons::SPREAD, Action::ToggleDoubleSpread, s.input_mode)
        .pressed(s.double_spread)
        .on_press(|s: &mut State| {
            s.double_spread = !s.double_spread;
            s.schedule_save();
        })
        .build(&k);

    let rtl = s.direction == ReadingDirection::RightToLeft;
    let left_btn = action_icon_button(
        &icons::CHEVRON_LEFT,
        if rtl { Action::NextPage } else { Action::PrevPage },
        s.input_mode,
    )
    .on_press(move |s: &mut State| s.turn_page(rtl))
    .build(&k);

    let right_btn = action_icon_button(
        &icons::CHEVRON_RIGHT,
        if rtl { Action::PrevPage } else { Action::NextPage },
        s.input_mode,
    )
    .on_press(move |s: &mut State| s.turn_page(!rtl))
    .build(&k);

    let settings_btn = action_icon_button(&icons::SETTINGS, Action::OpenSettings, s.input_mode)
        .pressed(s.settings_open)
        .on_press(|s: &mut State| s.settings_open = true)
        .build(&k);

    let back_btn = action_icon_button(&icons::CHEVRON_LEFT, Action::ExitOrClose, s.input_mode)
        .help("Back to Library")
        .on_press(|st: &mut State| st.close_reader())
        .build(&k);

    let mut toolbar = Toolbar::new().title(title);
    if s.reading {
        toolbar = toolbar
            .leading(back_btn)
            .leading(open_btn)
            .trailing(dir_btn)
            .trailing(spread_btn)
            .trailing(left_btn)
            .trailing(right_btn);
    } else {
        toolbar = toolbar.leading(open_btn);
    }
    let toolbar = toolbar.trailing(settings_btn);

    let pane_w = if s.reading || !s.shell.sidebar.is_open() || s.shell.is_compact() {
        vw.max(320.0)
    } else {
        (vw - 240.0).max(320.0)
    };
    let pane_size = [pane_w, (vh - 48.0).max(240.0)];

    let is_full_screen = cx.is_full_screen();
    let main = if s.reading {
        reader_view(s, out.as_deref(), pane_size, is_full_screen, &k, &mut overlays)
    } else {
        match s.shell.active {
            NavSection::ContinueReading => continue_reading_view(s, out.as_deref(), &k),
            NavSection::Library => library_view(s, out.as_deref(), pane_w, &k, &mut overlays),
        }
    };

    let modal_start = overlays.len();
    settings_modal(s, &k, &mut overlays);
    properties_modal(s, out.as_deref(), &k, &mut overlays);
    confirm_modal(s, &k, &mut overlays);
    if let Some(msg) = s.toast_msg.as_deref() {
        let toast = Toast::new("ruka-toast", msg)
            .on_close(|st: &mut State| st.toast_msg = None)
            .build(&k);
        overlays.push(ToastRegion::new().toast(toast).build(&k));
    }
    frost_new_overlays(&mut overlays, modal_start, &k);

    let root_view = if s.reading {
        let inset = cx.titlebar_inset();
        let toolbar_el = toolbar.material(rune::SystemMaterial::Popover).build(&k);
        let header = if inset > 0.0 {
            el().w_full().pl(inset).child(toolbar_el)
        } else {
            toolbar_el
        };
        col()
            .w_full()
            .h_full()
            .fill(k.c.bg_base)
            .child(header)
            .child(el().w_full().grow(1.0).min_h(0.0).child(main))
    } else {
        build_shell(
            &s.shell,
            |app: &mut State| &mut app.shell,
            |app: &mut State| app.settings_open = true,
            s.settings_open,
            toolbar,
            cx.titlebar_inset(),
            main,
            &k,
        )
    };

    el().w_full()
        .h_full()
        .on_drop_files(|st: &mut State, files: &[PathBuf], _| {
            let mut cbz_files = Vec::new();
            for path in files {
                if path.is_dir() {
                    st.scan_folder(path.clone());
                } else if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
                {
                    cbz_files.push(path.clone());
                }
            }
            if !cbz_files.is_empty() {
                st.import_files(cbz_files);
            }
        })
        .child(root_view)
        .children(overlays)
}

fn on_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    let key = match &e.key {
        Key::Left => KeyPress::Left,
        Key::Right => KeyPress::Right,
        Key::Up => KeyPress::Up,
        Key::Down => KeyPress::Down,
        Key::Home => KeyPress::Home,
        Key::End => KeyPress::End,
        Key::Tab => KeyPress::Tab,
        Key::Escape => KeyPress::Escape,
        Key::Command(ch) => KeyPress::Command(*ch),
        Key::Text(t) => KeyPress::Text(t.as_str()),
        _ => return false,
    };

    let Some(action) = resolve_key(s.input_mode, &mut s.pending_g, key, e.mods.shift) else {
        return false;
    };

    let rtl = s.direction == ReadingDirection::RightToLeft;
    match action {
        Action::NextPage => s.turn_page(true),
        Action::PrevPage => s.turn_page(false),
        Action::TurnLeft => s.turn_page(rtl),
        Action::TurnRight => s.turn_page(!rtl),
        Action::ScrollDown => {
            if s.direction == ReadingDirection::VerticalScroll
                || !s.zoom_pan.pan_by([0.0, -120.0], tx)
            {
                s.turn_page(true);
            }
        }
        Action::ScrollUp => {
            if s.direction == ReadingDirection::VerticalScroll
                || !s.zoom_pan.pan_by([0.0, 120.0], tx)
            {
                s.turn_page(false);
            }
        }
        Action::FirstPage => s.jump_to_page(0),
        Action::LastPage => {
            let last = s.out.lock().map_or(0, |o| o.page_count.saturating_sub(1));
            s.jump_to_page(last);
        }
        Action::ToggleDoubleSpread => {
            s.double_spread = !s.double_spread;
            s.schedule_save();
        }
        Action::FitPage => {
            s.fit = FitMode::FitPage;
            s.schedule_save();
        }
        Action::FitWidth => {
            s.fit = FitMode::FitWidth;
            s.schedule_save();
        }
        Action::FitOriginal => {
            s.fit = FitMode::Original;
            s.schedule_save();
        }
        Action::FitHeight => {
            s.fit = FitMode::FitHeight;
            s.schedule_save();
        }
        Action::CycleFit => {
            s.fit = s.fit.next();
            s.zoom_pan.fit(tx);
            s.schedule_save();
        }
        Action::ZoomIn => {
            s.zoom_pan.zoom_by(1.25, tx);
        }
        Action::ZoomOut => {
            s.zoom_pan.zoom_by(1.0 / 1.25, tx);
        }
        Action::ZoomReset => {
            s.zoom_pan.fit(tx);
        }
        Action::ToggleFullscreen => tx.toggle_full_screen(),
        Action::ToggleBookmark => s.toggle_bookmark(),
        Action::PrevVolume => s.step_volume(false),
        Action::NextVolume => s.step_volume(true),
        Action::OpenSettings => s.settings_open = true,
        Action::ToggleSidebar => {
            if !s.reading {
                let open = !s.shell.sidebar.is_open();
                s.shell.sidebar.set_open(open);
            }
        }
        Action::OpenArchive => {
            let opts = FileDialogOptions {
                title: "Open CBZ Archive".into(),
                ..Default::default()
            }
            .filter("CBZ Archives", &["cbz"]);
            tx.open_file(opts, |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.open_cbz(path);
                }
            });
        }
        Action::ExitOrClose => {
            if s.confirm_action.take().is_some()
                || s.properties_path.take().is_some()
                || s.library_menu.take().is_some()
            {
            } else if s.settings_open {
                s.settings_open = false;
            } else if s.reader_menu.take().is_none() && s.reading {
                s.close_reader();
            } else if s.selected_series.take().is_some() {
            }
        }
        Action::FocusSearch => {
            s.reading = false;
            s.shell.select(NavSection::Library);
            tx.focus_when_shown_in("library-search-scope", "input", true);
        }
    }
    true
}

fn poll(s: &mut State, _now: f64, _tx: &mut Tx) -> bool {
    let mut changed = false;

    let vw = f32::from_bits(s.last_viewport_width.load(Ordering::Relaxed));
    if vw > 0.0 && (vw < ruka_ui::shell::COMPACT_BREAKPOINT) != s.shell.is_compact() {
        s.shell.sync_viewport(vw);
        changed = true;
    }

    if s.reading && s.direction == ReadingDirection::VerticalScroll {
        let visible_page = s.last_webtoon_page.load(Ordering::Relaxed);
        if visible_page != usize::MAX {
            let updated_path = {
                let Ok(mut out) = s.out.lock() else {
                    return changed;
                };
                if out.page_count > 0 && visible_page != out.current_page {
                    let target = visible_page.min(out.page_count - 1);
                    out.current_page = target;
                    if let Some(path) = out.active_path.clone() {
                        out.library.set_progress(&path, target);
                        Some((path, target))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some((path, target)) = updated_path {
                let entry = s.progress_meta.entry(path).or_default();
                entry.last_page = target;
                entry.last_read_epoch_secs = now_epoch_secs();
                s.schedule_save();
                changed = true;
            }
        }
    }

    if let Some(until) = s.toast_until
        && Instant::now() >= until
    {
        s.toast_msg = None;
        s.toast_until = None;
        changed = true;
    }

    changed
}

fn main() {
    rune::App::new(AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Ruka", (1100.0, 760.0), State::default, view)
    })
    .transparent(true)
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    #[test]
    fn reader_hud_bookmarks_and_context_menu_render_headlessly() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.reading = true;
        if let Ok(mut out) = rt.state.out.lock() {
            out.page_count = 12;
            out.current_page = 3;
        }
        rt.state.toggle_bookmark();
        assert!(rt.state.bookmarks.contains(&3));

        rt.frame(0.0);

        rt.state.reader_menu = Some(PointerPress { x: 200.0, y: 200.0 });
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn vim_and_standard_key_dispatch_respect_mode() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.reading = true;
        if let Ok(mut out) = rt.state.out.lock() {
            out.page_count = 10;
            out.current_page = 2;
        }

        // Standard mode: 'd' toggles spread; 'm' does nothing
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("d".into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.double_spread);

        // Switch to Vim mode: 'm' bookmarks page 2
        rt.state.input_mode = InputMode::Vim;
        rt.key(KeyEvent {
            key: Key::Text("m".into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.bookmarks.contains(&2));
    }

    #[test]
    fn library_grid_renders_entries_and_filters_headlessly() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        if let Ok(mut out) = rt.state.out.lock() {
            out.library.upsert(LibraryEntry {
                path: PathBuf::from("/comics/ruka_01.cbz"),
                title: "Ruka Vol 1".into(),
                series: Some("Ruka".into()),
                page_count: 18,
                last_page: 4,
                ..Default::default()
            });
        }
        rt.frame(0.0);
        assert!(rt.presented("library-card-0").is_some());

        rt.state.sort_asc = false;
        rt.frame(1.0 / 60.0);

        for (idx, tier) in CardRounding::ALL.into_iter().enumerate() {
            rt.state.card_rounding = tier;
            rt.frame((idx + 2) as f64 / 60.0);
            assert!(rt.presented("library-card-0").is_some());
        }
    }

    #[test]
    fn settings_renders_dynamic_standard_and_vim_shortcuts_headlessly() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.settings_open = true;
        for (i, tab) in SettingsTab::ALL.into_iter().enumerate() {
            rt.state.settings_tab = tab;
            rt.frame(i as f64 / 60.0);
        }

        rt.state.card_rounding = CardRounding::Rounded;
        rt.state.input_mode = InputMode::Vim;
        rt.state.settings_tab = SettingsTab::Shortcuts;
        rt.frame(5.0 / 60.0);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(6.0 / 60.0);
        assert!(!rt.state.settings_open);
    }

    #[test]
    fn responsive_narrow_and_wide_layouts_render_headlessly() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(State::default(), view, (520.0, 760.0), env);
        rt.state.shell.sync_viewport(520.0);
        assert!(!rt.state.shell.sidebar.is_open());
        rt.frame(0.0);

        rt.state.shell.sidebar.set_open(true);
        rt.state.shell.sync_viewport(520.0);
        rt.frame(1.0 / 60.0);

        rt.state.shell.select(NavSection::ContinueReading);
        assert!(!rt.state.shell.sidebar.is_open());
        rt.frame(2.0 / 60.0);

        rt.state.shell.sync_viewport(1200.0);
        assert!(rt.state.shell.sidebar.is_open());
        rt.frame(3.0 / 60.0);
    }

    #[test]
    fn decoded_png_page_renders_across_all_reader_modes_headlessly() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let cache = ImageCache::new(Arc::new(|| {}));
        let img = cache.load(PNG_1X1);
        assert_eq!(img.wait(), Ok([1, 1]));

        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.state.reading = true;
        if let Ok(mut out) = rt.state.out.lock() {
            out.page_count = 2;
            out.current_page = 0;
            out.pages.insert(0, img.clone());
            out.pages.insert(1, img);
        }

        // Single-page RTL
        rt.frame(0.0);
        let (canvas_rect, _) = rt.presented("reader-zoom-canvas").expect("zoom canvas presented");
        assert!(canvas_rect[2] > 100.0 && canvas_rect[3] > 100.0, "canvas must fill pane: {canvas_rect:?}");
        let (rect, _) = rt.presented("reader-page-left").expect("page element presented");
        assert!(rect[2] > 0.0 && rect[3] > 0.0, "page must have non-zero size: {rect:?}");

        // Double-page spread (cover isolation)
        let mut rt_cover = Runtime::new(State::default(), view, (1100.0, 760.0), Env { system_dark: true, scale: 2.0 });
        rt_cover.state.reading = true;
        rt_cover.state.double_spread = true;
        if let Ok(mut out) = rt_cover.state.out.lock()
            && let Ok(src) = rt.state.out.lock()
        {
            out.page_count = src.page_count;
            out.pages = src.pages.clone();
        }
        rt_cover.frame(0.0);
        assert!(rt_cover.presented("reader-page-left").is_some(), "solo cover presented");
        assert!(rt_cover.presented("reader-page-right").is_none(), "cover should not pair with page 1");

        // Double-page spread (paired pages)
        let mut rt2 = Runtime::new(State::default(), view, (1100.0, 760.0), Env { system_dark: true, scale: 2.0 });
        rt2.state.reading = true;
        rt2.state.double_spread = true;
        rt2.state.first_page_is_cover = false;
        if let Ok(mut out) = rt2.state.out.lock()
            && let Ok(src) = rt.state.out.lock()
        {
            out.page_count = src.page_count;
            out.pages = src.pages.clone();
        }
        rt2.frame(0.0);
        let (l_rect, _) = rt2.presented("reader-page-left").expect("spread left presented");
        let (r_rect, _) = rt2.presented("reader-page-right").expect("spread right presented");
        assert!(l_rect[2] > 0.0 && r_rect[2] > 0.0, "both spread pages must have non-zero width");

        // Webtoon vertical virtual_rows
        rt2.state.direction = ReadingDirection::VerticalScroll;
        rt2.frame(1.0 / 60.0);
    }

    #[test]
    fn importing_cbz_populates_library_and_cover_cache() {
        use std::io::Write;
        let dir = std::env::temp_dir().join("ruka_import_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let cbz_path = dir.join("test_manga.cbz");

        {
            let file = File::create(&cbz_path).expect("create cbz");
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("001.png", opts).expect("entry");
            const PNG_1X1: &[u8] = &[
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
                0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
            ];
            zw.write_all(PNG_1X1).expect("write png");
            zw.finish().expect("finish");
        }

        let found = scan_cbz_folder(&dir);
        assert_eq!(found, vec![cbz_path.clone()]);

        let cache = ImageCache::new(Arc::new(|| {}));
        let out = Arc::new(Mutex::new(WorkerOut::default()));
        let mut cbz = CbzArchive::open(File::open(&cbz_path).expect("open")).expect("cbz");
        index_cbz_entry(&cbz_path, &mut cbz, &cache, &out);

        {
            let guard = out.lock().expect("lock");
            assert_eq!(guard.library.len(), 1);
            assert!(guard.covers.contains_key(&cbz_path));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn series_continue_reading_list_and_modals_render_headlessly() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };

        let make_state = || {
            let st = State::default();
            if let Ok(mut out) = st.out.lock() {
                out.library.upsert(LibraryEntry {
                    path: PathBuf::from("/manga/ruka_01.cbz"),
                    title: "Ruka Vol 1".into(),
                    series: Some("Ruka".into()),
                    page_count: 20,
                    last_page: 5,
                    ..Default::default()
                });
            }
            st
        };

        // List view
        let mut s_list = make_state();
        s_list.list_view = true;
        let mut rt_list = Runtime::new(s_list, view, (1100.0, 760.0), env);
        rt_list.frame(0.0);
        assert!(rt_list.presented("library-row-0").is_some());

        // Series grouped grid -> Series details
        let mut s_series = make_state();
        s_series.group_series = true;
        let mut rt_series = Runtime::new(s_series, view, (1100.0, 760.0), env);
        rt_series.frame(0.0);
        assert!(rt_series.presented("series-card-0").is_some());

        let mut s_details = make_state();
        s_details.selected_series = Some("Ruka".into());
        let mut rt_details = Runtime::new(s_details, view, (1100.0, 760.0), env);
        rt_details.frame(0.0);
        assert!(rt_details.presented("series-vol-0").is_some());

        // Continue Reading view
        let mut s_cont = make_state();
        s_cont.shell.select(NavSection::ContinueReading);
        let mut rt_cont = Runtime::new(s_cont, view, (1100.0, 760.0), env);
        rt_cont.frame(0.0);
        assert!(rt_cont.presented("continue-card-0").is_some());

        // Properties modal + toast
        let mut s_prop = make_state();
        s_prop.properties_path = Some(PathBuf::from("/manga/ruka_01.cbz"));
        s_prop.toast_msg = Some("Cover cache cleared".into());
        let mut rt_prop = Runtime::new(s_prop, view, (1100.0, 760.0), env);
        rt_prop.frame(0.0);
    }
}
