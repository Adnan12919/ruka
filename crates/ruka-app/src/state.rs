//! Application state, settings enums, persistence snapshots, and domain actions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ruka_core::input::{ExCommand, InputMode, VimState, parse_ex_command};
use ruka_core::library::{
    CardSize, LibraryFilter, LibraryIndex, SeriesGroup, SortBy, normalize_series_name,
};
use rune_core::{FxHashMap, FxHashSet};
use ruka_core::persistence::{
    BookProgress, PersistedSettings, PersistedState, SaveWorker, ThemeMode, now_epoch_secs,
};
use ruka_core::reader::{
    DEFAULT_SPREAD_RATIO_THRESHOLD, FitMode, ReadingDirection, SpreadOverride, SpreadPlan,
    is_wide_page_smart, median_portrait_aspect,
};
use ruka_core::remote::RemoteSourceConfig;
use ruka_core::themes::{
    BuiltinTheme, CustomTheme, ReaderBackdrop, find_builtin_theme, load_custom_themes,
    themes_toml_path,
};
use ruka_ui::icons;
use ruka_ui::shell::{NavSection, ShellState};
use ruka_ui::theme::CardRounding;
use rune::{Image, ImageCache, PointerPress, TextEdit, Waker};
use rune_kit::shell::PaneState;
use rune_kit::zoom_pan::ZoomPanView;
use rune_kit::{SelectState, ZoomPan};

use crate::watcher::FsWatcherService;

/// Commands sent from the UI thread to the dedicated reader/page worker.
pub enum ReaderCmd {
    Open(PathBuf),
    LoadWindow(usize),
}

/// Commands sent from the UI thread to the multi-threaded import coordinator.
pub enum ImportCmd {
    ImportFiles(Vec<PathBuf>),
    ScanFolder(PathBuf),
    RefreshStats,
}

/// Results posted back from the background CBZ workers.
#[derive(Default)]
pub struct WorkerOut {
    pub active_path: Option<PathBuf>,
    pub title: Option<String>,
    pub page_count: usize,
    pub current_page: usize,
    pub archive_loaded: bool,
    pub pages: FxHashMap<usize, Image>,
    pub probed_dims: FxHashMap<usize, (u32, u32)>,
    /// Monotonic counter bumped whenever `probed_dims` or `pages` changes, keeping
    /// `SpreadPlan` cache hits O(1) on steady frames.
    pub dims_version: u64,
    pub failed_pages: FxHashSet<usize>,
    pub active_cancel: Option<Arc<AtomicBool>>,
    pub library: LibraryIndex,
    pub covers: FxHashMap<PathBuf, Image>,
    pub missing_paths: FxHashSet<PathBuf>,
    pub series_overrides: FxHashMap<PathBuf, String>,
    pub added_timestamps: Vec<(PathBuf, u64)>,
    pub cover_cache_bytes: u64,
    pub import_in_flight: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Reader,
    Libraries,
    Shortcuts,
    About,
}

impl SettingsTab {
    #[cfg(test)]
    pub const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Reader,
        Self::Libraries,
        Self::Shortcuts,
        Self::About,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Reader => "Reader",
            Self::Libraries => "Library & Storage",
            Self::Shortcuts => "Shortcuts",
            Self::About => "About & System",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Theme mode, color presets, reader backdrop, and custom themes",
            Self::Reader => "Reading direction, fit mode, spreads, webtoon, and input mode",
            Self::Libraries => "Library layout, watched folders, cache, and remote sources",
            Self::Shortcuts => "Active keyboard bindings grouped by category",
            Self::About => "Version, paths, memory budget, and desktop integration",
        }
    }

    pub const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Appearance => &icons::PALETTE,
            Self::Reader => &icons::READER,
            Self::Libraries => &icons::FOLDER_OPEN,
            Self::Shortcuts => &icons::KEYBOARD,
            Self::About => &icons::INFO,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    ResetProgress,
    ClearLibrary,
    ResetSettings,
    RemoveBooks(Vec<PathBuf>),
}

#[derive(Default)]
pub struct LibraryQueryCache {
    pub lib_version: u64,
    pub progress_version: u64,
    pub query: String,
    pub sort_by: SortBy,
    pub sort_asc: bool,
    pub filter: LibraryFilter,
    pub indices: Vec<usize>,
    pub series_lib_version: u64,
    pub series_query: String,
    pub series_sort_asc: bool,
    pub series_filter: LibraryFilter,
    pub series_groups: Rc<[SeriesGroup]>,
    pub continue_lib_version: u64,
    pub continue_progress_version: u64,
    pub continue_indices: Vec<usize>,
}

/// Shared reference-counted `Kit` variants cached once per theme/env change so `view()`,
/// `library_view()`, and modals incur zero deep `Kit` clones per frame.
#[derive(Clone)]
pub struct CachedKits {
    pub main: Rc<rune_kit::Kit>,
    pub glass: Rc<rune_kit::Kit>,
    pub dialog: Rc<rune_kit::Kit>,
    pub neutral: Rc<rune_kit::Kit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpreadPlanKey {
    pub active_path: Option<PathBuf>,
    pub page_count: usize,
    pub direction: ReadingDirection,
    pub double_spread: bool,
    pub first_page_is_cover: bool,
    pub narrow: bool,
    pub threshold_bits: u32,
    pub dims_version: u64,
    pub async_dims_fingerprint: u64,
    pub overrides_version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitCacheKey {
    pub dark: bool,
    pub text_scale_bits: u32,
    pub rounding: u8,
    pub compositor_blur: bool,
    pub reduced_transparency: bool,
    pub increased_contrast: bool,
    pub builtin_theme: String,
    pub custom_theme: Option<String>,
    pub custom_themes_gen: u64,
}

pub struct State {
    pub shell: ShellState,
    pub reading: bool,
    pub settings_open: bool,
    pub help_open: bool,
    pub bookmarks_drawer_open: bool,
    pub incognito: bool,
    pub incognito_flag: Arc<AtomicBool>,
    pub settings_tab: SettingsTab,
    pub settings_sidebar: PaneState,
    pub input_mode: InputMode,
    pub vim: VimState,
    pub direction: ReadingDirection,
    pub prev_non_webtoon_dir: ReadingDirection,
    pub fit: FitMode,
    pub fit_select: SelectState,
    pub double_spread: bool,
    pub sort_asc: bool,
    pub card_rounding: CardRounding,
    pub search_edit: TextEdit,
    pub bookmarks: HashSet<usize>,
    pub jump_history: Option<usize>,
    pub bookmarks_by_path: HashMap<PathBuf, Vec<usize>>,
    pub spread_overrides_by_path: HashMap<PathBuf, HashMap<usize, SpreadOverride>>,
    pub series_overrides_by_path: HashMap<PathBuf, String>,
    pub marks_by_path: HashMap<PathBuf, HashMap<char, usize>>,
    pub progress_meta: HashMap<PathBuf, BookProgress>,
    pub library_folders: Vec<PathBuf>,
    pub watch_folders: bool,
    pub webtoon_padding: f32,
    pub spread_ratio_threshold: f32,
    pub series_dialog_paths: Option<Vec<PathBuf>>,
    pub series_edit: TextEdit,
    pub first_page_is_cover: bool,
    pub remember_zoom: bool,
    pub zoom_level: f32,
    pub pending_zoom_restore: Option<f32>,
    pub pending_fit_apply: bool,
    pub webtoon_gapless: bool,
    pub group_series: bool,
    pub card_size: CardSize,
    pub sort_by: SortBy,
    pub library_filter: LibraryFilter,
    pub theme_mode: ThemeMode,
    pub transparency_blur: bool,
    pub reader_backdrop: ReaderBackdrop,
    pub builtin_theme: String,
    pub custom_theme: Option<String>,
    pub custom_themes: Vec<CustomTheme>,
    pub custom_themes_error: Option<String>,
    pub selected_series: Option<String>,
    pub selected_paths: HashSet<PathBuf>,
    pub library_menu: Option<(PointerPress, PathBuf)>,
    pub series_menu: Option<(PointerPress, String)>,
    pub details_path: Option<PathBuf>,
    pub properties_path: Option<PathBuf>,
    pub confirm_action: Option<ConfirmAction>,
    pub toast_msg: Option<String>,
    pub toast_until: Option<Instant>,
    pub zoom_pan: ZoomPan,
    pub webtoon_zoom: f32,
    pub viewport_narrow: AtomicBool,
    pub reduced_motion: AtomicBool,
    pub last_viewport_width: AtomicU32,
    pub last_viewport_height: AtomicU32,
    pub last_webtoon_prefetch: AtomicUsize,
    pub pending_webtoon_scroll_page: Cell<Option<usize>>,
    pub slide_dir: f32,
    pub query_cache: RefCell<LibraryQueryCache>,
    pub spread_plan_cache: RefCell<Option<(SpreadPlanKey, Rc<SpreadPlan>)>>,
    pub overrides_version: u64,
    pub progress_version: u64,
    pub kit_cache: RefCell<Option<(KitCacheKey, CachedKits)>>,
    pub custom_themes_gen: u64,
    pub save_dirty: Cell<bool>,
    pub save_dirty_at: Cell<Option<Instant>>,
    pub remote_sources: Vec<RemoteSourceConfig>,
    pub reader_menu: Option<PointerPress>,
    pub cache: Option<Arc<ImageCache>>,
    pub waker: Option<Waker>,
    pub worker_dirty: Arc<AtomicBool>,
    pub themes_dirty: Arc<AtomicBool>,
    pub watcher: Option<FsWatcherService>,
    pub reader_tx: Option<mpsc::Sender<ReaderCmd>>,
    pub import_tx: Option<mpsc::Sender<ImportCmd>>,
    pub save_worker: Option<SaveWorker>,
    pub out: Arc<Mutex<WorkerOut>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            shell: ShellState::default(),
            reading: false,
            settings_open: false,
            help_open: false,
            bookmarks_drawer_open: false,
            incognito: false,
            incognito_flag: Arc::new(AtomicBool::new(false)),
            settings_tab: SettingsTab::default(),
            settings_sidebar: PaneState::new(220.0),
            input_mode: InputMode::Standard,
            vim: VimState::default(),
            direction: ReadingDirection::RightToLeft,
            prev_non_webtoon_dir: ReadingDirection::RightToLeft,
            fit: FitMode::FitPage,
            fit_select: SelectState::default(),
            double_spread: false,
            sort_asc: true,
            card_rounding: CardRounding::default(),
            search_edit: TextEdit::default(),
            bookmarks: HashSet::new(),
            jump_history: None,
            bookmarks_by_path: HashMap::new(),
            spread_overrides_by_path: HashMap::new(),
            series_overrides_by_path: HashMap::new(),
            marks_by_path: HashMap::new(),
            progress_meta: HashMap::new(),
            library_folders: Vec::new(),
            watch_folders: true,
            webtoon_padding: 0.0,
            spread_ratio_threshold: DEFAULT_SPREAD_RATIO_THRESHOLD,
            series_dialog_paths: None,
            series_edit: TextEdit::default(),
            first_page_is_cover: true,
            remember_zoom: false,
            zoom_level: 1.0,
            pending_zoom_restore: None,
            pending_fit_apply: false,
            webtoon_gapless: true,
            group_series: false,
            card_size: CardSize::default(),
            sort_by: SortBy::Title,
            library_filter: LibraryFilter::All,
            theme_mode: ThemeMode::System,
            transparency_blur: true,
            reader_backdrop: ReaderBackdrop::MatchTheme,
            builtin_theme: "neutral".to_owned(),
            custom_theme: None,
            custom_themes: Vec::new(),
            custom_themes_error: None,
            selected_series: None,
            selected_paths: HashSet::new(),
            library_menu: None,
            series_menu: None,
            details_path: None,
            properties_path: None,
            confirm_action: None,
            toast_msg: None,
            toast_until: None,
            zoom_pan: ZoomPan::new(),
            webtoon_zoom: 1.0,
            viewport_narrow: AtomicBool::new(false),
            reduced_motion: AtomicBool::new(false),
            last_viewport_width: AtomicU32::new(0.0f32.to_bits()),
            last_viewport_height: AtomicU32::new(0.0f32.to_bits()),
            last_webtoon_prefetch: AtomicUsize::new(usize::MAX),
            pending_webtoon_scroll_page: Cell::new(None),
            slide_dir: 0.0,
            query_cache: RefCell::new(LibraryQueryCache::default()),
            spread_plan_cache: RefCell::new(None),
            overrides_version: 0,
            progress_version: 0,
            kit_cache: RefCell::new(None),
            custom_themes_gen: 0,
            save_dirty: Cell::new(false),
            save_dirty_at: Cell::new(None),
            remote_sources: Vec::new(),
            reader_menu: None,
            cache: None,
            waker: None,
            worker_dirty: Arc::new(AtomicBool::new(false)),
            themes_dirty: Arc::new(AtomicBool::new(false)),
            watcher: None,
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
    pub fn current_settings(&self) -> PersistedSettings {
        PersistedSettings {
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
            card_size: self.card_size,
            sort_by: self.sort_by,
            library_filter: self.library_filter,
            theme_mode: self.theme_mode,
            transparency_blur: self.transparency_blur,
            reader_backdrop: self.reader_backdrop,
            builtin_theme: self.builtin_theme.clone(),
            custom_theme: self.custom_theme.clone(),
            watch_folders: self.watch_folders,
            webtoon_padding: self.webtoon_padding,
            spread_ratio_threshold: self.spread_ratio_threshold,
        }
    }

    pub fn settings_are_default(&self) -> bool {
        self.current_settings() == PersistedSettings::default()
    }

    pub fn apply_settings(&mut self, settings: PersistedSettings) {
        self.input_mode = settings.input_mode;
        self.vim.clear_pending();
        self.direction = settings.direction;
        if settings.direction != ReadingDirection::VerticalScroll {
            self.prev_non_webtoon_dir = settings.direction;
        }
        self.fit = settings.fit;
        self.double_spread = settings.double_spread;
        self.sort_asc = settings.sort_asc;
        self.card_rounding = CardRounding::from_index(settings.card_rounding as usize);
        self.first_page_is_cover = settings.first_page_is_cover;
        self.remember_zoom = settings.remember_zoom;
        self.zoom_level = settings.zoom_level.clamp(0.25, 8.0);
        self.webtoon_gapless = settings.webtoon_gapless;
        self.group_series = settings.group_series;
        self.card_size = settings.card_size;
        self.sort_by = settings.sort_by;
        self.library_filter = settings.library_filter;
        self.theme_mode = settings.theme_mode;
        self.transparency_blur = settings.transparency_blur;
        self.reader_backdrop = settings.reader_backdrop;
        self.builtin_theme = settings.builtin_theme;
        self.custom_theme = settings.custom_theme;
        self.watch_folders = settings.watch_folders;
        self.webtoon_padding = settings.webtoon_padding.clamp(0.0, 240.0);
        self.spread_ratio_threshold = settings.spread_ratio_threshold.clamp(1.0, 2.5);
    }

    /// Return a cached `Rc<SpreadPlan>` in O(1) with zero per-frame allocations on cache hits.
    /// Only checks `Image::size()` for pages not already covered by header probing (e.g. AVIF/JXL).
    pub fn build_spread_plan(&self, out: &WorkerOut, narrow: bool) -> Rc<SpreadPlan> {
        let mut async_dims_fingerprint: u64 = 0;
        let mix = |idx: usize, w: u32, h: u32| -> u64 {
            let mut x = (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ ((w as u64) << 32)
                ^ (h as u64);
            x ^= x >> 30;
            x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x ^= x >> 27;
            x
        };
        for (&idx, img) in &out.pages {
            if !out.probed_dims.contains_key(&idx)
                && let Some([w, h]) = img.size()
            {
                async_dims_fingerprint ^= mix(idx, w, h);
            }
        }

        let threshold_bits = self.spread_ratio_threshold.to_bits();
        {
            let borrow = self.spread_plan_cache.borrow();
            if let Some((ref cached_key, ref cached_plan)) = *borrow
                && cached_key.active_path.as_deref() == out.active_path.as_deref()
                && cached_key.page_count == out.page_count
                && cached_key.direction == self.direction
                && cached_key.double_spread == self.double_spread
                && cached_key.first_page_is_cover == self.first_page_is_cover
                && cached_key.narrow == narrow
                && cached_key.threshold_bits == threshold_bits
                && cached_key.dims_version == out.dims_version
                && cached_key.async_dims_fingerprint == async_dims_fingerprint
                && cached_key.overrides_version == self.overrides_version
            {
                return Rc::clone(cached_plan);
            }
        }
        let key = SpreadPlanKey {
            active_path: out.active_path.clone(),
            page_count: out.page_count,
            direction: self.direction,
            double_spread: self.double_spread,
            first_page_is_cover: self.first_page_is_cover,
            narrow,
            threshold_bits,
            dims_version: out.dims_version,
            async_dims_fingerprint,
            overrides_version: self.overrides_version,
        };
        let overrides = out
            .active_path
            .as_deref()
            .and_then(|p| self.spread_overrides_by_path.get(p));
        let threshold = self.spread_ratio_threshold;
        let page_dim = |idx: usize| -> Option<(u32, u32)> {
            out.probed_dims
                .get(&idx)
                .copied()
                .or_else(|| out.pages.get(&idx).and_then(Image::size).map(|[w, h]| (w, h)))
        };
        let median_ratio = median_portrait_aspect(
            out.probed_dims.values().copied().chain(
                out.pages
                    .iter()
                    .filter(|(idx, _)| !out.probed_dims.contains_key(*idx))
                    .filter_map(|(_, img)| img.size().map(|[w, h]| (w, h))),
            ),
        );
        let plan = Rc::new(SpreadPlan::build(
            out.page_count,
            self.direction,
            self.double_spread,
            self.first_page_is_cover,
            narrow,
            |idx| {
                page_dim(idx).is_some_and(|(w, h)| {
                    is_wide_page_smart(w, h, threshold, median_ratio)
                })
            },
            |idx| overrides.and_then(|m| m.get(&idx).copied()).unwrap_or_default(),
        ));
        *self.spread_plan_cache.borrow_mut() = Some((key, Rc::clone(&plan)));
        plan
    }

    pub fn toggle_incognito(&mut self) {
        self.incognito = !self.incognito;
        self.incognito_flag.store(self.incognito, Ordering::Release);
        self.show_toast(if self.incognito {
            "Incognito Mode: On (history & progress paused)"
        } else {
            "Incognito Mode: Off"
        });
    }

    pub fn set_webtoon_zoom(&mut self, zoom: f32) -> bool {
        let next = if zoom.is_finite() {
            zoom.clamp(0.5, 4.0)
        } else {
            1.0
        };
        if (next - self.webtoon_zoom).abs() < 0.002 {
            return false;
        }
        self.webtoon_zoom = next;
        true
    }

    pub fn set_direction(&mut self, dir: ReadingDirection) {
        self.direction = dir;
        if dir != ReadingDirection::VerticalScroll {
            self.prev_non_webtoon_dir = dir;
        }
        self.last_webtoon_prefetch
            .store(usize::MAX, Ordering::Relaxed);
        if dir == ReadingDirection::VerticalScroll {
            let cur = self.out.lock().map_or(0, |o| o.current_page);
            self.pending_webtoon_scroll_page
                .set((cur > 0).then_some(cur));
        } else {
            self.pending_webtoon_scroll_page.set(None);
        }
        self.show_toast(dir.label());
        self.schedule_save();
    }

    pub fn toggle_webtoon(&mut self) {
        let next = if self.direction == ReadingDirection::VerticalScroll {
            self.prev_non_webtoon_dir
        } else {
            self.prev_non_webtoon_dir = self.direction;
            ReadingDirection::VerticalScroll
        };
        self.set_direction(next);
    }

    pub fn set_mark(&mut self, mark: char) {
        let (page, active_path) = {
            let Ok(out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            (out.current_page, out.active_path.clone())
        };
        if let Some(path) = active_path {
            self.marks_by_path.entry(path).or_default().insert(mark, page);
            if !self.incognito {
                self.schedule_save();
            }
        }
        self.show_toast(format!("Mark '{mark}' set at p.{}", page + 1));
    }

    pub fn jump_to_mark(&mut self, mark: char) {
        if mark == '\'' {
            if let Some(prev) = self.jump_history {
                self.jump_to_page(prev);
            }
            return;
        }
        let target = {
            let Ok(out) = self.out.lock() else { return };
            let Some(path) = out.active_path.as_deref() else {
                return;
            };
            self.marks_by_path
                .get(path)
                .and_then(|m| m.get(&mark).copied())
        };
        if let Some(page) = target {
            self.jump_to_page(page);
            self.show_toast(format!("Jumped to mark '{mark}' (p.{})", page + 1));
        } else {
            self.show_toast(format!("Mark '{mark}' not set"));
        }
    }

    pub fn execute_ex_command(&mut self, raw: &str) {
        let Some(cmd) = parse_ex_command(raw) else {
            self.show_toast(format!("Unknown command: {raw}"));
            return;
        };
        match cmd {
            ExCommand::Double => {
                self.double_spread = true;
                self.show_toast("Double-Page Spread: On");
                self.schedule_save();
            }
            ExCommand::Single => {
                self.double_spread = false;
                self.show_toast("Double-Page Spread: Off");
                self.schedule_save();
            }
            ExCommand::Layout => self.set_direction(self.direction.next()),
            ExCommand::Incognito => self.toggle_incognito(),
            ExCommand::Help => self.help_open = true,
            ExCommand::Quit => self.close_reader(),
            ExCommand::Page(idx) => self.jump_to_page(idx),
        }
    }

    pub fn remove_bookmark(&mut self, page: usize) {
        if !self.bookmarks.remove(&page) {
            return;
        }
        let active_path = self.out.lock().ok().and_then(|o| o.active_path.clone());
        if let Some(path) = active_path {
            let mut list: Vec<usize> = self.bookmarks.iter().copied().collect();
            list.sort_unstable();
            if list.is_empty() {
                self.bookmarks_by_path.remove(&path);
            } else {
                self.bookmarks_by_path.insert(path, list);
            }
            if !self.incognito {
                self.schedule_save();
            }
        }
    }

    pub fn clear_bookmarks(&mut self) {
        self.bookmarks.clear();
        let active_path = self.out.lock().ok().and_then(|o| o.active_path.clone());
        if let Some(path) = active_path {
            self.bookmarks_by_path.remove(&path);
            if !self.incognito {
                self.schedule_save();
            }
        }
        self.show_toast("Bookmarks cleared");
    }

    pub fn sync_watcher(&mut self) {
        if let Some(watcher) = self.watcher.as_mut() {
            watcher.sync_folders(self.watch_folders, &self.library_folders);
        }
    }

    pub fn open_series_dialog(&mut self, paths: Vec<PathBuf>) {
        let initial = paths
            .first()
            .and_then(|p| self.series_overrides_by_path.get(p).cloned())
            .or_else(|| {
                paths.first().and_then(|p| {
                    self.out
                        .lock()
                        .ok()
                        .and_then(|o| o.library.get_by_path(p).and_then(|e| e.series.clone()))
                })
            })
            .unwrap_or_default();
        self.series_edit = TextEdit::new(&initial);
        self.series_dialog_paths = Some(paths);
    }

    pub fn apply_series_dialog(&mut self) {
        let Some(paths) = self.series_dialog_paths.take() else {
            return;
        };
        let normalized = normalize_series_name(&self.series_edit.text);
        for path in &paths {
            if let Some(ref name) = normalized {
                self.series_overrides_by_path
                    .insert(path.clone(), name.clone());
            } else {
                self.series_overrides_by_path.remove(path);
            }
            if let Ok(mut out) = self.out.lock() {
                if let Some(ref name) = normalized {
                    out.series_overrides.insert(path.clone(), name.clone());
                } else {
                    out.series_overrides.remove(path);
                }
                let effective = normalized.clone().or_else(|| {
                    out.library
                        .get_by_path(path)
                        .and_then(|e| e.meta.series.clone())
                });
                out.library.set_series(path, effective);
            }
        }
        let msg = match normalized {
            Some(ref name) => format!("Series set to \"{name}\""),
            None => "Series override cleared".to_owned(),
        };
        self.show_toast(msg);
        self.schedule_save();
    }

    pub fn reset_book_progress(&mut self, path: &Path) {
        if let Ok(mut out) = self.out.lock() {
            out.library.set_progress(path, 0);
        }
        if let Some(meta) = self.progress_meta.get_mut(path) {
            meta.last_page = 0;
            self.progress_version = self.progress_version.wrapping_add(1);
        }
        self.show_toast("Progress reset");
        self.schedule_save();
    }

    pub fn active_builtin_theme(&self) -> &'static BuiltinTheme {
        find_builtin_theme(&self.builtin_theme)
    }

    pub fn active_custom_theme(&self) -> Option<&CustomTheme> {
        let name = self.custom_theme.as_deref()?;
        self.custom_themes.iter().find(|t| t.name == name)
    }

    pub fn reload_custom_themes(&mut self) {
        let path = themes_toml_path();
        match load_custom_themes(&path) {
            Ok(list) => {
                let count = list.len();
                self.custom_themes = list;
                self.custom_themes_error = None;
                self.custom_themes_gen = self.custom_themes_gen.wrapping_add(1);
                if let Some(selected) = self.custom_theme.as_deref()
                    && !self.custom_themes.iter().any(|t| t.name == selected)
                {
                    self.custom_theme = None;
                }
                self.show_toast(format!("Loaded {count} custom theme(s)"));
            }
            Err(err) => {
                self.custom_themes_error = Some(err.to_string());
                self.show_toast("Failed to reload themes.toml — keeping active theme");
            }
        }
    }

    pub fn snapshot_persisted(&self) -> PersistedState {
        let entries = self
            .out
            .lock()
            .map(|g| g.library.entries().to_vec())
            .unwrap_or_default();
        PersistedState {
            version: ruka_core::persistence::STATE_VERSION,
            settings: self.current_settings(),
            folders: self.library_folders.clone(),
            entries,
            progress: self.progress_meta.clone(),
            bookmarks: self.bookmarks_by_path.clone(),
            spread_overrides: self.spread_overrides_by_path.clone(),
            series_overrides: self.series_overrides_by_path.clone(),
            marks: self.marks_by_path.clone(),
        }
    }

    /// O(1) zero-allocation save trigger; the actual snapshot is built once in `poll()` on settle
    /// or immediately in `flush_save()`.
    pub fn schedule_save(&self) {
        self.save_dirty.set(true);
        if self.save_dirty_at.get().is_none() {
            self.save_dirty_at.set(Some(Instant::now()));
        }
    }

    /// Commit any deferred dirty save snapshot to the background SaveWorker.
    pub fn commit_deferred_save(&self) {
        if self.save_dirty.replace(false) {
            self.save_dirty_at.set(None);
            if let Some(worker) = &self.save_worker {
                worker.schedule(self.snapshot_persisted());
            }
        }
    }

    /// Single canonical feedback toast helper shared across HUD, layout changes, and errors.
    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some(msg.into());
        self.toast_until = Some(Instant::now() + Duration::from_millis(3500));
    }

    /// Active reader zoom percentage across both paged (`ZoomPan`) and Webtoon modes.
    pub fn effective_zoom_pct(&self) -> u32 {
        let scale = if self.direction == ReadingDirection::VerticalScroll {
            self.webtoon_zoom
        } else {
            self.zoom_pan.scale()
        };
        (scale * 100.0).round().max(1.0) as u32
    }

    /// Single formatted reader status string for `i` HUD toast and info button.
    pub fn reader_info_summary(&self) -> String {
        let (page, total) = self
            .out
            .lock()
            .map(|o| (o.current_page, o.page_count))
            .unwrap_or((0, 0));
        let page_str = if total == 0 {
            "0 / 0".to_owned()
        } else {
            format!("{} / {total}", page + 1)
        };
        let zoom_pct = self.effective_zoom_pct();
        let layout_label = if self.direction == ReadingDirection::VerticalScroll {
            "Webtoon"
        } else if self.double_spread {
            "Spread"
        } else {
            "Single"
        };
        let incog = if self.incognito { " · Incognito" } else { "" };
        format!(
            "Page {page_str} · {} · {zoom_pct}% · {} · {layout_label}{incog}",
            self.fit.label(),
            self.direction.label(),
        )
    }

    pub fn show_reader_info(&mut self) {
        let summary = self.reader_info_summary();
        self.show_toast(summary);
    }

    pub fn flush_save(&self) {
        self.save_dirty.set(false);
        self.save_dirty_at.set(None);
        if let Some(worker) = &self.save_worker {
            worker.flush_now(self.snapshot_persisted());
        }
    }

    /// Synchronize `zoom_level` with the active `ZoomPan` state, scheduling a save when changed.
    pub fn sync_zoom_level(&mut self) -> bool {
        let next = match self.zoom_pan.view() {
            ZoomPanView::Held { scale, .. } => scale.clamp(0.25, 8.0),
            ZoomPanView::Fit => 1.0,
        };
        if (next - self.zoom_level).abs() > 0.005 {
            self.zoom_level = next;
            if self.remember_zoom {
                self.schedule_save();
            }
            return true;
        }
        false
    }

    /// Apply a `FitMode` directly onto `ZoomPan` using the active spread's natural size.
    pub fn apply_fit_mode(&mut self, mode: FitMode, tx: &mut rune::Tx) {
        self.fit = mode;
        self.pending_fit_apply = false;
        if self.direction == ReadingDirection::VerticalScroll {
            self.webtoon_zoom = 1.0;
        }
        let vw = f32::from_bits(self.last_viewport_width.load(Ordering::Relaxed)).max(320.0);
        let vh = (f32::from_bits(self.last_viewport_height.load(Ordering::Relaxed)) - 48.0).max(240.0);
        let narrow = self.viewport_narrow.load(Ordering::Relaxed);
        let content = self
            .out
            .lock()
            .ok()
            .map(|out| {
                let plan = self.build_spread_plan(&out, narrow);
                let (li, ri) = plan.pair_for(out.current_page);
                let l = li.and_then(|i| out.pages.get(&i));
                let r = ri.and_then(|i| out.pages.get(&i));
                crate::views::reader::reader_content_size(l, r)
            })
            .unwrap_or([800.0, 1200.0]);
        let view = crate::views::reader::fit_mode_view(mode, content, [vw, vh]);
        self.zoom_pan.set_view(view, tx);
        self.sync_zoom_level();
    }

    pub fn open_cbz(&mut self, path: PathBuf) {
        self.flush_save();
        if self.remember_zoom && (self.zoom_level - 1.0).abs() > 0.01 {
            self.pending_zoom_restore = Some(self.zoom_level.clamp(0.25, 8.0));
            self.pending_fit_apply = false;
        } else {
            self.zoom_pan = ZoomPan::new();
            self.pending_zoom_restore = None;
            self.pending_fit_apply = self.fit != FitMode::FitPage;
        }
        self.jump_history = None;
        self.slide_dir = 0.0;
        self.last_webtoon_prefetch.store(usize::MAX, Ordering::Relaxed);
        self.webtoon_zoom = 1.0;
        self.reading = true;
        self.bookmarks = self
            .bookmarks_by_path
            .get(&path)
            .map(|v| v.iter().copied().collect())
            .unwrap_or_default();
        if let Ok(mut guard) = self.out.lock() {
            let entry = guard.library.get_by_path(&path);
            let saved_page = entry.map_or(0, |e| e.last_page);
            let saved_page_count = entry.map_or(0, |e| e.page_count);
            let title = entry
                .map(|e| e.title.clone())
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Untitled")
                        .to_owned()
                });
            guard.active_path = Some(path.clone());
            guard.title = Some(title);
            guard.page_count = saved_page_count;
            guard.current_page = saved_page;
            guard.archive_loaded = false;
            guard.pages.clear();
            guard.probed_dims.clear();
            guard.dims_version = guard.dims_version.wrapping_add(1);
            guard.failed_pages.clear();
            guard.error = None;
            self.pending_webtoon_scroll_page
                .set((saved_page > 0).then_some(saved_page));
        }
        if let Some(tx) = &self.reader_tx {
            let _ = tx.send(ReaderCmd::Open(path));
        }
    }

    pub fn close_reader(&mut self) {
        self.reading = false;
        self.bookmarks_drawer_open = false;
        self.reader_menu = None;
        self.pending_webtoon_scroll_page.set(None);
        self.vim.clear_pending();
        self.flush_save();
    }

    pub fn scan_folder(&mut self, path: PathBuf) {
        self.reading = false;
        self.shell.select(NavSection::Library);
        if !self.library_folders.contains(&path) {
            self.library_folders.push(path.clone());
            self.sync_watcher();
            self.schedule_save();
        }
        if let Some(tx) = &self.import_tx {
            let _ = tx.send(ImportCmd::ScanFolder(path));
        }
    }

    pub fn import_files(&mut self, paths: Vec<PathBuf>) {
        self.reading = false;
        self.shell.select(NavSection::Library);
        if let Some(tx) = &self.import_tx {
            let _ = tx.send(ImportCmd::ImportFiles(paths));
        }
    }

    pub fn step_volume(&mut self, next: bool) {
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

    pub fn jump_to_page(&mut self, page: usize) {
        let active = {
            let Ok(mut out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            let target = page.min(out.page_count - 1);
            if self.direction == ReadingDirection::VerticalScroll {
                self.pending_webtoon_scroll_page.set(Some(target));
            }
            if target == out.current_page {
                return;
            }
            let prev = out.current_page;
            out.current_page = target;
            if let Some(path) = out.active_path.clone() {
                if !self.incognito {
                    out.library.set_progress(&path, target);
                }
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
                self.pending_fit_apply = self.fit != FitMode::FitPage;
            }
            if !self.incognito {
                let entry = self.progress_meta.entry(path).or_default();
                entry.last_page = target;
                entry.last_read_epoch_secs = now_epoch_secs();
                self.progress_version = self.progress_version.wrapping_add(1);
                self.schedule_save();
            }
        }
    }

    pub fn spread_override_for(&self, path: Option<&Path>, page: usize) -> SpreadOverride {
        path.and_then(|p| self.spread_overrides_by_path.get(p))
            .and_then(|m| m.get(&page).copied())
            .unwrap_or_default()
    }

    pub fn cycle_spread_override(&mut self) {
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
        self.overrides_version = self.overrides_version.wrapping_add(1);
        self.show_toast(next.label());
        self.schedule_save();
    }

    /// Move forward (`forward = true`) or backward (`forward = false`), respecting smart spreads.
    pub fn turn_page(&mut self, forward: bool) {
        let narrow = self.viewport_narrow.load(Ordering::Relaxed);
        let active = {
            let Ok(mut out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            let plan = self.build_spread_plan(&out, narrow);
            let next = plan.step_from(out.current_page, forward);
            if next == out.current_page {
                return;
            }
            out.current_page = next;
            if let Some(path) = out.active_path.clone() {
                if !self.incognito {
                    out.library.set_progress(&path, next);
                }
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
                self.pending_fit_apply = self.fit != FitMode::FitPage;
            }
            if self.direction != ReadingDirection::VerticalScroll
                && !self.reduced_motion.load(Ordering::Relaxed)
            {
                let rtl = self.direction == ReadingDirection::RightToLeft;
                self.slide_dir = match (forward, rtl) {
                    (true, true) | (false, false) => 1.0,
                    (true, false) | (false, true) => -1.0,
                };
            } else {
                self.slide_dir = 0.0;
            }
            if !self.incognito {
                let entry = self.progress_meta.entry(path).or_default();
                entry.last_page = next;
                entry.last_read_epoch_secs = now_epoch_secs();
                self.progress_version = self.progress_version.wrapping_add(1);
                self.schedule_save();
            }
        }
    }

    pub fn toggle_bookmark(&mut self) {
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
            if !self.incognito {
                self.schedule_save();
            }
        }
    }

    pub fn mark_read(&mut self, path: &Path, read: bool) {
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
        self.progress_version = self.progress_version.wrapping_add(1);
        self.schedule_save();
    }

    pub fn remove_from_library(&mut self, path: &Path) {
        if let Ok(mut out) = self.out.lock() {
            out.library.remove_by_path(path);
            out.covers.remove(path);
        }
        self.selected_paths.remove(path);
        self.progress_meta.remove(path);
        self.progress_version = self.progress_version.wrapping_add(1);
        self.bookmarks_by_path.remove(path);
        self.spread_overrides_by_path.remove(path);
        self.series_overrides_by_path.remove(path);
        if let Ok(mut out) = self.out.lock() {
            out.series_overrides.remove(path);
            out.missing_paths.remove(path);
        }
        self.marks_by_path.remove(path);
        self.schedule_save();
    }

    pub fn batch_mark_read(&mut self, read: bool) {
        let paths: Vec<PathBuf> = self.selected_paths.iter().cloned().collect();
        for p in paths {
            self.mark_read(&p, read);
        }
        self.selected_paths.clear();
    }
}
