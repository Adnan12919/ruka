//! Application state, settings enums, persistence snapshots, and domain actions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ruka_core::cache_store::{
    AniListCache, anilist_metadata_path, is_stale,
};
use ruka_core::input::{ExCommand, InputMode, VimState, parse_ex_command};
use ruka_core::library::{
    CardSize, LibraryFilter, LibraryIndex, SeriesGroup, SortBy, canonical_series_key,
    normalize_series_name,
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
use ruka_core::security::{AppLockConfig, hash_passcode, verify_passcode};
use ruka_core::tracker::{
    AniListSeriesDetails, AniListViewer, FuzzyDate, PendingTrackerUpdate, SeriesTrackerBinding,
    SyncUnit, TrackerMedia, TrackerMediaStatus, TrackerProviderKind,
    clean_series_search_query, compute_tracker_update, delete_tracker_token,
    detect_volume_or_chapter_number, enqueue_tracker_update, extract_comic_info_tracker_id,
};
use ruka_ui::icons;
use ruka_ui::shell::{NavSection, ShellState};
use ruka_ui::theme::CardRounding;
use rune::{Image, ImageCache, PointerPress, TextEdit, Waker};
use rune_kit::shell::PaneState;
use rune_kit::zoom_pan::ZoomPanView;
use rune_kit::{DrawerState, SelectState, ZoomPan};

use crate::tracker_worker::TrackerCmd;
use crate::watcher::FsWatcherService;

/// Commands sent from the UI thread to the dedicated reader/page worker.
pub enum ReaderCmd {
    Open(PathBuf),
    LoadWindow(usize),
}

/// Commands sent from the UI thread to the multi-threaded import coordinator.
pub enum ImportCmd {
    ImportFiles(Vec<PathBuf>),
    ReindexFiles(Vec<PathBuf>),
    ScanFolder(PathBuf),
    RefreshStats,
    ClearCoverCache,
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
    pub page_bytes: FxHashMap<usize, u64>,
    pub probed_dims: FxHashMap<usize, (u32, u32)>,
    /// Monotonic counter bumped whenever `probed_dims` or `pages` changes, keeping
    /// `SpreadPlan` cache hits O(1) on steady frames.
    pub dims_version: u64,
    pub failed_pages: FxHashSet<usize>,
    pub active_cancel: Option<Arc<AtomicBool>>,
    pub library: LibraryIndex,
    pub covers: FxHashMap<PathBuf, Image>,
    pub cover_lru: VecDeque<PathBuf>,
    pub missing_paths: FxHashSet<PathBuf>,
    pub series_overrides: FxHashMap<PathBuf, String>,
    pub added_timestamps: Vec<(PathBuf, u64)>,
    pub cover_cache_bytes: u64,
    pub import_in_flight: usize,
    pub error: Option<String>,
    pub tracker_search_results: Vec<TrackerMedia>,
    pub tracker_search_covers: HashMap<u64, rune::Image>,
    pub tracker_search_busy: bool,
    pub tracker_status: Option<String>,
    pub tracker_synced_queue: Option<Vec<PendingTrackerUpdate>>,
    pub tracker_sync_toast: Option<String>,
    pub tracker_auth_expired: bool,
    pub tracker_oauth_url: Option<String>,
    pub tracker_oauth_connected: Option<TrackerProviderKind>,
    pub tracker_details: HashMap<u64, AniListSeriesDetails>,
    pub tracker_details_fetched_at: HashMap<u64, u64>,
    pub tracker_details_in_flight: HashSet<u64>,
    pub anilist_viewer: Option<AniListViewer>,
    pub anilist_avatar: Option<rune::Image>,
    pub anilist_stats: Option<ruka_core::tracker::AniListStats>,
    pub anilist_anime_list: Vec<ruka_core::tracker::AniListListItem>,
    pub anilist_manga_list: Vec<ruka_core::tracker::AniListListItem>,
    pub anilist_hub_fetched_at: u64,
    pub anilist_browse_results: Vec<ruka_core::tracker::AniListListItem>,
    pub anilist_browse_kind: ruka_core::tracker::AniListMediaKind,
    pub anilist_hub_loading: bool,
    pub anilist_browse_loading: bool,
    pub anilist_hub_error: Option<String>,
    pub anilist_hub_covers: HashMap<u64, rune::Image>,
    pub anilist_banners: HashMap<u64, rune::Image>,
    pub anilist_banners_in_flight: HashSet<u64>,
    pub anilist_banner_checked: HashSet<u64>,
}

/// Active tab inside the native AniList Hub view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AniListHubTab {
    #[default]
    MyList,
    Discover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Reader,
    Libraries,
    Storage,
    Trackers,
    Privacy,
    Shortcuts,
    Updates,
    About,
}

impl SettingsTab {
    #[cfg(test)]
    pub const ALL: [Self; 9] = [
        Self::Appearance,
        Self::Reader,
        Self::Libraries,
        Self::Storage,
        Self::Trackers,
        Self::Privacy,
        Self::Shortcuts,
        Self::Updates,
        Self::About,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Reader => "Reader",
            Self::Libraries => "Library",
            Self::Storage => "Storage",
            Self::Trackers => "Trackers",
            Self::Privacy => "Privacy",
            Self::Shortcuts => "Shortcuts",
            Self::Updates => "Updates",
            Self::About => "About",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Theme, backdrop, surfaces, and custom themes.",
            Self::Reader => "Reading layout, spreads, and Webtoon strip.",
            Self::Libraries => "Display defaults and watched folders.",
            Self::Storage => "Cache, reading data, and reset options.",
            Self::Trackers => "AniList sync and linked series.",
            Self::Privacy => "App Lock and incognito reading.",
            Self::Shortcuts => "Keymap mode and keyboard bindings.",
            Self::Updates => "Check for new Ruka releases on GitHub.",
            Self::About => "Version, files, and desktop integration.",
        }
    }

    pub const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Appearance => &icons::PALETTE,
            Self::Reader => &icons::READER,
            Self::Libraries => &icons::LIBRARY,
            Self::Storage => &icons::DATABASE,
            Self::Trackers => &icons::LINK,
            Self::Privacy => &icons::LOCK,
            Self::Shortcuts => &icons::KEYBOARD,
            Self::Updates => &icons::DOWNLOAD,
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

/// Non-blocking AniList sync confirmation shown as an actionable corner toast after
/// closing a finished book or switching to another volume (never blocks the last page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSyncPrompt {
    pub series_name: String,
    pub update: PendingTrackerUpdate,
}

#[derive(Default)]
pub struct LibraryQueryCache {
    pub series_lib_version: u64,
    pub counts_lib_version: u64,
    pub counts_progress_version: u64,
    pub counts: (usize, usize, usize, usize),
    pub series_query: String,
    pub series_sort_by: SortBy,
    pub series_sort_asc: bool,
    pub series_progress_version: u64,
    pub series_filter: LibraryFilter,
    pub series_groups: Rc<[SeriesGroup]>,
    pub continue_lib_version: u64,
    pub continue_progress_version: u64,
    pub continue_indices: Rc<[usize]>,
}

/// Which library grid owns the currently active desktop marquee drag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MarqueeScope {
    #[default]
    Series,
    Volumes,
}

/// Active desktop-only rubber-band (marquee) selection rectangle in grid-container local coords.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarqueeState {
    pub scope: MarqueeScope,
    pub start: [f32; 2],
    pub current: [f32; 2],
    pub additive: bool,
    pub active: bool,
}

impl MarqueeState {
    /// Returns normalized `(left, top, width, height)`.
    pub fn rect(&self) -> (f32, f32, f32, f32) {
        let x0 = self.start[0].min(self.current[0]);
        let y0 = self.start[1].min(self.current[1]);
        let x1 = self.start[0].max(self.current[0]);
        let y1 = self.start[1].max(self.current[1]);
        (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    pub fn moved_enough(&self) -> bool {
        let dx = self.current[0] - self.start[0];
        let dy = self.current[1] - self.start[1];
        (dx * dx + dy * dy) >= 36.0
    }
}

/// Shared reference-counted `Kit` variants cached once per theme/env change so `view()`,
/// `library_view()`, and modals incur zero deep `Kit` clones per frame.
#[derive(Clone)]
pub struct CachedKits {
    pub main: Rc<rune_kit::Kit>,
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
    pub touch_controls: bool,
    pub builtin_theme: String,
    pub custom_theme: Option<String>,
    pub custom_themes_gen: u64,
}

pub struct State {
    pub shell: ShellState,
    pub reading: bool,
    pub settings_open: bool,
    pub help_open: bool,
    pub bookmarks_drawer: DrawerState,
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
    pub selected_series_keys: HashSet<String>,
    pub selected_paths: HashSet<PathBuf>,
    pub marquee: Option<MarqueeState>,
    pub marquee_seed_series: HashSet<String>,
    pub marquee_seed_paths: HashSet<PathBuf>,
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
    pub app_lock: Option<AppLockConfig>,
    pub app_locked: bool,
    pub lock_input: TextEdit,
    pub lock_error: Option<String>,
    pub lock_setup_input: TextEdit,
    pub lock_setup_error: Option<String>,
    pub anilist_client_id: String,
    pub anilist_connected: bool,
    pub anilist_tab: AniListHubTab,
    pub anilist_media_kind: ruka_core::tracker::AniListMediaKind,
    pub anilist_status_filter: Option<ruka_core::tracker::AniListListStatus>,
    pub anilist_search_edit: TextEdit,
    pub anilist_selected_item: Option<ruka_core::tracker::AniListListItem>,
    pub synopsis_expanded: bool,
    pub anilist_hub_requested_keys: HashSet<(ruka_core::tracker::AniListMediaKind, Option<ruka_core::tracker::AniListListStatus>)>,
    pub anilist_browse_requested_kinds: HashSet<ruka_core::tracker::AniListMediaKind>,
    pub tracker_bindings: HashMap<String, SeriesTrackerBinding>,
    pub tracker_queue: Vec<PendingTrackerUpdate>,
    pub prompted_completion_paths: HashSet<PathBuf>,
    pub pending_sync_prompt: Option<PendingSyncPrompt>,
    pub active_sync_prompt: Option<PendingSyncPrompt>,
    pub sync_prompt_until: Option<Instant>,
    pub sync_prompt_paused: bool,
    pub sync_prompt_remaining: Duration,
    pub link_dialog_series: Option<String>,
    pub link_provider: TrackerProviderKind,
    pub link_unit: SyncUnit,
    pub link_search_edit: TextEdit,
    pub tracker_tx: Option<mpsc::Sender<TrackerCmd>>,
    pub reader_menu: Option<PointerPress>,
    pub scrubber_hovered: bool,
    pub auto_hide_toolbar: bool,
    pub toolbar_hovered: bool,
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
            bookmarks_drawer: DrawerState::new(),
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
            group_series: true,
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
            selected_series_keys: HashSet::new(),
            selected_paths: HashSet::new(),
            marquee: None,
            marquee_seed_series: HashSet::new(),
            marquee_seed_paths: HashSet::new(),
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
            app_lock: None,
            app_locked: false,
            lock_input: TextEdit::default(),
            lock_error: None,
            lock_setup_input: TextEdit::default(),
            lock_setup_error: None,
            anilist_client_id: String::new(),
            anilist_connected: false,
            anilist_tab: AniListHubTab::MyList,
            anilist_media_kind: ruka_core::tracker::AniListMediaKind::Manga,
            anilist_status_filter: None,
            anilist_search_edit: TextEdit::default(),
            anilist_selected_item: None,
            synopsis_expanded: false,
            anilist_hub_requested_keys: HashSet::new(),
            anilist_browse_requested_kinds: HashSet::new(),
            tracker_bindings: HashMap::new(),
            tracker_queue: Vec::new(),
            prompted_completion_paths: HashSet::new(),
            pending_sync_prompt: None,
            active_sync_prompt: None,
            sync_prompt_until: None,
            sync_prompt_paused: false,
            sync_prompt_remaining: Duration::ZERO,
            link_dialog_series: None,
            link_provider: TrackerProviderKind::AniList,
            link_unit: SyncUnit::Volume,
            link_search_edit: TextEdit::default(),
            tracker_tx: None,
            reader_menu: None,
            scrubber_hovered: false,
            auto_hide_toolbar: false,
            toolbar_hovered: false,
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
        if self.save_dirty.get() {
            self.flush_save();
        }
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
            app_lock: self.app_lock.clone(),
            anilist_client_id: self.anilist_client_id.clone(),
            auto_hide_toolbar: self.auto_hide_toolbar,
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
        self.zoom_level = if settings.zoom_level.is_finite() {
            settings.zoom_level.clamp(0.25, 8.0)
        } else {
            1.0
        };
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
        self.webtoon_padding = if settings.webtoon_padding.is_finite() {
            settings.webtoon_padding.clamp(0.0, 240.0)
        } else {
            0.0
        };
        self.spread_ratio_threshold = if settings.spread_ratio_threshold.is_finite() {
            settings.spread_ratio_threshold.clamp(1.0, 2.5)
        } else {
            DEFAULT_SPREAD_RATIO_THRESHOLD
        };
        self.app_lock = settings.app_lock;
        self.anilist_client_id = settings.anilist_client_id;
        self.auto_hide_toolbar = settings.auto_hide_toolbar;
    }

    pub fn enable_app_lock(&mut self) {
        let pass = self.lock_setup_input.text.clone();
        match hash_passcode(&pass) {
            Ok(cfg) => {
                self.app_lock = Some(cfg);
                self.lock_setup_input = TextEdit::default();
                self.lock_setup_error = None;
                self.show_toast("App Lock enabled");
                self.schedule_save();
            }
            Err(err) => {
                self.lock_setup_error = Some(err.to_string());
            }
        }
    }

    pub fn disable_app_lock(&mut self) {
        self.app_lock = None;
        self.app_locked = false;
        self.lock_input = TextEdit::default();
        self.lock_error = None;
        self.lock_setup_error = None;
        self.show_toast("App Lock disabled");
        self.schedule_save();
    }

    pub fn lock_app(&mut self) {
        if self.app_lock.is_some() {
            self.app_locked = true;
            self.lock_input = TextEdit::default();
            self.lock_error = None;
            self.settings_open = false;
            self.vim.clear_pending();
        }
    }

    pub fn attempt_unlock(&mut self) -> bool {
        let Some(ref cfg) = self.app_lock else {
            self.app_locked = false;
            return true;
        };
        if verify_passcode(&self.lock_input.text, cfg) {
            self.app_locked = false;
            self.lock_input = TextEdit::default();
            self.lock_error = None;
            true
        } else {
            self.lock_error = Some("Incorrect passcode".to_owned());
            self.lock_input = TextEdit::default();
            false
        }
    }

    pub fn effective_anilist_client_id(&self) -> String {
        if !self.anilist_client_id.trim().is_empty() {
            return self.anilist_client_id.trim().to_owned();
        }
        if let Some(env_id) = option_env!("RUKA_ANILIST_CLIENT_ID")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return env_id.to_owned();
        }
        ruka_core::tracker::DEFAULT_ANILIST_CLIENT_ID.to_owned()
    }

    pub fn disconnect_tracker(&mut self, provider: TrackerProviderKind) {
        let _ = delete_tracker_token(provider);
        match provider {
            TrackerProviderKind::AniList => self.anilist_connected = false,
        }
        if let Ok(mut out) = self.out.lock() {
            out.anilist_viewer = None;
            out.anilist_avatar = None;
            out.anilist_stats = None;
            out.anilist_manga_list.clear();
            out.anilist_anime_list.clear();
            out.anilist_hub_fetched_at = 0;
        }
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::ClearAccountCache);
        }
        self.show_toast(format!("Disconnected from {}", provider.label()));
    }

    pub fn request_anilist_viewer(&self) {
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::FetchViewer);
        }
    }

    /// Lookup a tracker binding by series name using `canonical_series_key` first,
    /// with fallback to legacy `to_ascii_lowercase()` keys for backward compatibility.
    pub fn lookup_tracker_binding(&self, series_name: &str) -> Option<&SeriesTrackerBinding> {
        let canon = canonical_series_key(series_name);
        self.tracker_bindings
            .get(&canon)
            .or_else(|| self.tracker_bindings.get(&series_name.to_ascii_lowercase()))
    }

    /// Clear any active card selection and cancel any in-progress marquee drag.
    pub fn clear_selection(&mut self) {
        self.selected_paths.clear();
        self.selected_series_keys.clear();
        self.marquee = None;
        self.marquee_seed_series.clear();
        self.marquee_seed_paths.clear();
        self.library_menu = None;
        self.series_menu = None;
    }

    /// Canonical entry point for opening a Series Details view.
    /// Shows cached AniList details immediately and silently refreshes if missing or >= 24h old.
    pub fn open_series(&mut self, name: String) {
        if self.shell.is_compact() {
            self.shell.sidebar.set_open(false);
        }
        let media_id = self.lookup_tracker_binding(&name).map(|b| b.media_id);
        self.selected_series = Some(name);
        self.clear_selection();
        self.synopsis_expanded = false;
        self.shell.select(NavSection::Library);
        if let Some(id) = media_id {
            self.request_series_details(id);
            let banner_url = self
                .out
                .lock()
                .ok()
                .and_then(|o| o.tracker_details.get(&id).and_then(|d| d.banner_url.clone()));
            if let Some(url) = banner_url {
                self.request_banner(id, &url, true);
            }
        }
    }

    /// Hydrate cached AniList viewer, stats, lists, and series details from XDG cache
    /// before frame 1. Returns the loaded cache so the tracker worker can reuse it.
    pub fn hydrate_anilist_cache(&mut self) -> AniListCache {
        let cache = AniListCache::load_from(&anilist_metadata_path());
        if let Ok(mut out) = self.out.lock() {
            if let Some(v) = &cache.viewer {
                out.anilist_viewer = Some(v.data.clone());
            }
            if let Some(st) = &cache.stats {
                out.anilist_stats = Some(st.data);
            }
            if let Some(list) = &cache.manga_list {
                out.anilist_manga_list = list.data.clone();
            }
            if let Some(list) = &cache.anime_list {
                out.anilist_anime_list = list.data.clone();
            }
            let hub_ts = [
                cache.stats.as_ref().map(|e| e.fetched_at_epoch_secs),
                cache.manga_list.as_ref().map(|e| e.fetched_at_epoch_secs),
                cache.anime_list.as_ref().map(|e| e.fetched_at_epoch_secs),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(0);
            out.anilist_hub_fetched_at = hub_ts;
            for (&id, entry) in &cache.details {
                out.tracker_details.insert(id, entry.data.clone());
                out.tracker_details_fetched_at
                    .insert(id, entry.fetched_at_epoch_secs);
            }
        }
        cache
    }

    pub fn open_link_dialog(&mut self, series_name: String) {
        let mut query = clean_series_search_query(&series_name);
        let mut provider = self.link_provider;
        let mut unit = SyncUnit::Volume;
        if let Some(existing) = self.lookup_tracker_binding(&series_name) {
            provider = existing.provider;
            unit = existing.sync_unit;
        } else if let Ok(out) = self.out.lock()
            && let Some(group) = out.library.series_group_by_name(&series_name)
            && let Some(&first_idx) = group.entry_indices.first()
            && let Some(entry) = out.library.get(first_idx)
            && let Some((detected_provider, detected_id)) =
                extract_comic_info_tracker_id(&entry.meta)
        {
            provider = detected_provider;
            query = format!("{detected_id}");
        }
        self.link_provider = provider;
        self.link_unit = unit;
        self.link_search_edit = TextEdit::new(&query);
        self.link_dialog_series = Some(series_name);
        let auto_search = !query.trim().is_empty() && self.tracker_tx.is_some();
        if let Ok(mut out) = self.out.lock() {
            out.tracker_search_results.clear();
            out.tracker_search_covers.clear();
            out.tracker_search_busy = auto_search;
            out.tracker_status = None;
        }
        if auto_search && let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::Search { provider, query });
        }
    }

    pub fn bind_series_tracker(&mut self, series_name: &str, media: TrackerMedia, sync_unit: SyncUnit) {
        let legacy_key = series_name.to_ascii_lowercase();
        let key = canonical_series_key(series_name);
        if legacy_key != key {
            self.tracker_bindings.remove(&legacy_key);
        }
        let binding = SeriesTrackerBinding {
            provider: media.provider,
            media_id: media.media_id,
            title_snapshot: media.title.clone(),
            sync_unit,
            total_chapters: media.total_chapters,
            total_volumes: media.total_volumes,
        };
        self.tracker_bindings.insert(key, binding);
        self.link_dialog_series = None;
        self.request_series_details(media.media_id);
        self.show_toast(format!(
            "Linked \"{series_name}\" -> {} ({})",
            media.title,
            sync_unit.label()
        ));
        self.schedule_save();
    }

    /// Stale-while-revalidate fetch: hits the network if missing, >= 24h old,
    /// or cached before `banner_url` existed (checked at most once per session).
    pub fn request_series_details(&self, media_id: u64) {
        let now = now_epoch_secs();
        let (should_fetch, force) = self
            .out
            .lock()
            .ok()
            .map_or((false, false), |mut out| {
                if out.tracker_details_in_flight.contains(&media_id) {
                    return (false, false);
                }
                let cached = out.tracker_details.get(&media_id);
                let missing_banner_unverified = cached
                    .is_some_and(|d| d.banner_url.is_none())
                    && !out.anilist_banner_checked.contains(&media_id);
                let cached_fresh = cached.is_some()
                    && out
                        .tracker_details_fetched_at
                        .get(&media_id)
                        .is_some_and(|&ts| !is_stale(ts, now));
                if cached_fresh && !missing_banner_unverified {
                    (false, false)
                } else {
                    if missing_banner_unverified {
                        out.anilist_banner_checked.insert(media_id);
                    }
                    out.tracker_details_in_flight.insert(media_id);
                    (true, missing_banner_unverified)
                }
            });
        if should_fetch && let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::FetchDetails { media_id, force });
        }
    }

    /// Force-refresh series details from AniList, bypassing the 24h cache TTL.
    pub fn force_refresh_series_details(&self, media_id: u64) {
        let should_fetch = self.out.lock().ok().is_some_and(|mut out| {
            if out.tracker_details_in_flight.contains(&media_id) {
                false
            } else {
                out.tracker_details_in_flight.insert(media_id);
                true
            }
        });
        if should_fetch && let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::FetchDetails {
                media_id,
                force: true,
            });
        }
    }

    /// Fetch (or hydrate from XDG disk cache) a wide AniList `bannerImage` on demand.
    /// `persist_to_disk` is `true` for user-list / linked series and `false` for Discover-only items.
    pub fn request_banner(&self, media_id: u64, url: &str, persist_to_disk: bool) {
        let should_fetch = self.out.lock().ok().is_some_and(|mut out| {
            if out.anilist_banners.contains_key(&media_id)
                || out.anilist_banners_in_flight.contains(&media_id)
            {
                false
            } else {
                out.anilist_banners_in_flight.insert(media_id);
                true
            }
        });
        if should_fetch && let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::FetchBanner {
                media_id,
                url: url.to_owned(),
                persist_to_disk,
            });
        }
    }

    pub fn unlink_series_tracker(&mut self, series_key: &str) {
        let canon = canonical_series_key(series_key);
        let removed_canon = self.tracker_bindings.remove(&canon).is_some();
        let removed_exact = self.tracker_bindings.remove(series_key).is_some();
        let removed_lower = self
            .tracker_bindings
            .remove(&series_key.to_ascii_lowercase())
            .is_some();
        if removed_canon || removed_exact || removed_lower {
            self.show_toast("Tracker binding removed");
            self.schedule_save();
        }
    }

    pub fn flush_tracker_queue(&self) {
        if !self.tracker_queue.is_empty()
            && let Some(tx) = &self.tracker_tx
        {
            let _ = tx.send(TrackerCmd::FlushQueue(self.tracker_queue.clone()));
        }
    }

    /// Enqueue and immediately flush a user-confirmed tracker update.
    pub fn queue_and_flush_tracker_update(&mut self, update: PendingTrackerUpdate) {
        enqueue_tracker_update(&mut self.tracker_queue, update);
        self.schedule_save();
        self.flush_tracker_queue();
    }

    /// Show a non-blocking actionable sync toast for `prompt` (12s auto-dismiss, pauses on hover).
    pub fn show_sync_prompt_toast(&mut self, prompt: PendingSyncPrompt) {
        const SYNC_PROMPT_DURATION: Duration = Duration::from_secs(12);
        self.active_sync_prompt = Some(prompt);
        self.sync_prompt_paused = false;
        self.sync_prompt_remaining = SYNC_PROMPT_DURATION;
        self.sync_prompt_until = Some(Instant::now() + SYNC_PROMPT_DURATION);
    }

    /// Promote a silently queued completion prompt into the active corner toast when the user
    /// leaves the finished book (closing the reader or switching volumes).
    pub fn promote_pending_sync_prompt(&mut self) {
        if let Some(prompt) = self.pending_sync_prompt.take() {
            self.show_sync_prompt_toast(prompt);
        }
    }

    pub fn dismiss_sync_prompt(&mut self) {
        self.active_sync_prompt = None;
        self.sync_prompt_until = None;
        self.sync_prompt_paused = false;
        self.sync_prompt_remaining = Duration::ZERO;
    }

    pub fn set_sync_prompt_paused(&mut self, paused: bool) {
        if self.sync_prompt_paused == paused {
            return;
        }
        self.sync_prompt_paused = paused;
        if paused {
            if let Some(until) = self.sync_prompt_until.take() {
                self.sync_prompt_remaining = until.saturating_duration_since(Instant::now());
            }
        } else if self.active_sync_prompt.is_some() {
            let rem = self.sync_prompt_remaining.max(Duration::from_secs(2));
            self.sync_prompt_until = Some(Instant::now() + rem);
        }
    }

    /// Record a finished volume/chapter for AniList sync without ever blocking the last page.
    ///
    /// While reading, the prompt is held quietly in `pending_sync_prompt` and surfaced as a
    /// non-blocking corner toast when closing the reader or opening another volume.
    /// When triggered outside the reader (e.g. "Mark as Read"), the toast shows immediately.
    pub fn on_book_completed(&mut self, path: &Path) {
        if self.incognito || !self.anilist_connected {
            return;
        }
        if self.prompted_completion_paths.contains(path) {
            return;
        }
        let Some((series_name, series_key, title, meta, series_paths)) =
            self.out.lock().ok().and_then(|out| {
                let entry = out.library.get_by_path(path)?;
                let series = ruka_core::library::entry_series_display_name(entry).into_owned();
                let key = series.to_ascii_lowercase();
                let peer_paths: Vec<PathBuf> = out
                    .library
                    .series_group_by_name(&series)
                    .map(|g| {
                        g.entry_indices
                            .iter()
                            .filter_map(|&i| out.library.get(i).map(|e| e.path.clone()))
                            .collect()
                    })
                    .unwrap_or_else(|| vec![path.to_path_buf()]);
                Some((series, key, entry.title.clone(), entry.meta.clone(), peer_paths))
            })
        else {
            return;
        };
        let Some(binding) = self
            .tracker_bindings
            .get(&canonical_series_key(&series_name))
            .or_else(|| self.tracker_bindings.get(&series_key))
            .cloned()
        else {
            return;
        };
        let Some(number) = detect_volume_or_chapter_number(&title, &meta, binding.sync_unit) else {
            return;
        };
        let now = now_epoch_secs();
        let earliest_started = series_paths
            .iter()
            .filter_map(|p| self.progress_meta.get(p))
            .filter_map(|bp| {
                if bp.started_at_epoch_secs > 0 {
                    Some(bp.started_at_epoch_secs)
                } else if bp.last_read_epoch_secs > 0 {
                    Some(bp.last_read_epoch_secs)
                } else {
                    None
                }
            })
            .min()
            .unwrap_or(now);
        let (progress, status) = compute_tracker_update(&binding, number, 0);
        let started_at = FuzzyDate::from_epoch_secs(earliest_started);
        let completed_at = (status == TrackerMediaStatus::Completed)
            .then(|| FuzzyDate::from_epoch_secs(now))
            .flatten();

        self.prompted_completion_paths.insert(path.to_path_buf());
        let prompt = PendingSyncPrompt {
            series_name,
            update: PendingTrackerUpdate {
                provider: binding.provider,
                media_id: binding.media_id,
                sync_unit: binding.sync_unit,
                progress,
                status,
                queued_at_epoch_secs: now,
                started_at,
                completed_at,
            },
        };
        if self.reading {
            self.pending_sync_prompt = Some(prompt);
        } else {
            self.show_sync_prompt_toast(prompt);
        }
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
        if self.incognito {
            self.show_toast("Incognito: marks are paused");
            return;
        }
        if let Some(path) = active_path {
            self.marks_by_path.entry(path).or_default().insert(mark, page);
            self.schedule_save();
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
            ExCommand::Double => self.set_double_spread(true),
            ExCommand::Single => self.set_double_spread(false),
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
        if self.incognito {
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
            self.schedule_save();
        }
    }

    pub fn clear_bookmarks(&mut self) {
        self.bookmarks.clear();
        if !self.incognito {
            let active_path = self.out.lock().ok().and_then(|o| o.active_path.clone());
            if let Some(path) = active_path {
                self.bookmarks_by_path.remove(&path);
                self.schedule_save();
            }
        }
        self.show_toast("Bookmarks cleared");
    }

    pub fn set_bookmarks_drawer_open(&mut self, open: bool) {
        let _ = if open {
            self.bookmarks_drawer.open()
        } else {
            self.bookmarks_drawer.close()
        };
    }

    pub fn toggle_bookmarks_drawer(&mut self) {
        let _ = self.bookmarks_drawer.toggle();
    }

    pub fn retry_page(&mut self, page: usize) {
        if let Ok(mut out) = self.out.lock() {
            out.failed_pages.remove(&page);
        }
        if let Some(tx) = &self.reader_tx {
            let _ = tx.send(ReaderCmd::LoadWindow(page));
        }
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
        if let Ok(mut out) = self.out.lock() {
            for path in &paths {
                if let Some(ref name) = normalized {
                    self.series_overrides_by_path
                        .insert(path.clone(), name.clone());
                    out.series_overrides.insert(path.clone(), name.clone());
                } else {
                    self.series_overrides_by_path.remove(path);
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
            tracker_bindings: self.tracker_bindings.clone(),
            tracker_queue: self.tracker_queue.clone(),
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

    /// Apply a reader fit shortcut, resetting Webtoon zoom without overwriting paged `self.fit`.
    pub fn apply_fit_action(&mut self, mode: FitMode, tx: &mut rune::Tx) {
        if self.direction == ReadingDirection::VerticalScroll {
            self.webtoon_zoom = 1.0;
            self.show_toast("Zoom: 100%");
            self.schedule_save();
            return;
        }
        self.apply_fit_mode(mode, tx);
        self.show_toast(mode.label());
        self.schedule_save();
    }

    /// Set double-page spread mode when in a paged reading direction.
    pub fn set_double_spread(&mut self, on: bool) {
        if self.direction == ReadingDirection::VerticalScroll {
            self.show_toast("Not available in Webtoon mode");
            return;
        }
        self.double_spread = on;
        self.show_toast(if on {
            "Double-Page Spread: On"
        } else {
            "Double-Page Spread: Off"
        });
        self.schedule_save();
    }

    /// Toggle double-page spread mode when in a paged reading direction.
    pub fn toggle_double_spread(&mut self) {
        self.set_double_spread(!self.double_spread);
    }

    /// Toggle gapless vertical strip spacing for Webtoon mode.
    pub fn toggle_webtoon_gapless(&mut self) {
        self.webtoon_gapless = !self.webtoon_gapless;
        self.show_toast(if self.webtoon_gapless {
            "Gapless Strip: On"
        } else {
            "Gapless Strip: Off"
        });
        self.schedule_save();
    }

    /// Cycle Webtoon horizontal side padding through `0 → 40 → 80 → 140 px`.
    pub fn cycle_webtoon_padding(&mut self) {
        let next = match self.webtoon_padding.round() as i32 {
            0 => 40.0,
            40 => 80.0,
            80 => 140.0,
            _ => 0.0,
        };
        self.webtoon_padding = next;
        self.show_toast(format!("Side Padding: {} px", next as i32));
        self.schedule_save();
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
        self.promote_pending_sync_prompt();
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
        self.reader_menu = None;
        self.set_bookmarks_drawer_open(false);
        self.vim.clear_pending();
        self.last_webtoon_prefetch.store(usize::MAX, Ordering::Relaxed);
        self.webtoon_zoom = 1.0;
        if !self.incognito {
            let now = now_epoch_secs();
            let meta = self.progress_meta.entry(path.clone()).or_default();
            if meta.started_at_epoch_secs == 0 {
                meta.started_at_epoch_secs = now;
            }
            meta.last_read_epoch_secs = now;
        }
        self.reading = true;
        self.bookmarks = self
            .bookmarks_by_path
            .get(&path)
            .map(|v| v.iter().copied().collect())
            .unwrap_or_default();
        if let Ok(mut guard) = self.out.lock() {
            let entry = guard.library.get_by_path(&path);
            let saved_page_count = entry.map_or(0, |e| e.page_count);
            let saved_page = entry
                .map_or(0, |e| e.last_page)
                .min(saved_page_count.saturating_sub(1));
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
            guard.page_bytes.clear();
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
        self.set_bookmarks_drawer_open(false);
        self.reader_menu = None;
        self.pending_webtoon_scroll_page.set(None);
        self.vim.clear_pending();
        if self.save_dirty.get() {
            self.flush_save();
        }
        self.promote_pending_sync_prompt();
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
        let mut completed_path: Option<PathBuf> = None;
        if let Some((path, target, prev)) = active {
            self.jump_history = Some(prev);
            self.slide_dir = 0.0;
            if !self.remember_zoom {
                self.zoom_pan = ZoomPan::new();
                self.pending_fit_apply = self.fit != FitMode::FitPage;
            }
            if !self.incognito {
                let page_count = self.out.lock().map_or(0, |o| o.page_count);
                if page_count > 0 && target + 1 >= page_count {
                    completed_path = Some(path.clone());
                }
                let now = now_epoch_secs();
                let entry = self.progress_meta.entry(path).or_default();
                if entry.started_at_epoch_secs == 0 {
                    entry.started_at_epoch_secs = now;
                }
                entry.last_page = target;
                entry.last_read_epoch_secs = now;
                self.progress_version = self.progress_version.wrapping_add(1);
                self.schedule_save();
            }
        }
        if let Some(p) = completed_path {
            self.on_book_completed(&p);
        }
    }

    pub fn spread_override_for(&self, path: Option<&Path>, page: usize) -> SpreadOverride {
        path.and_then(|p| self.spread_overrides_by_path.get(p))
            .and_then(|m| m.get(&page).copied())
            .unwrap_or_default()
    }

    pub fn cycle_spread_override(&mut self) {
        if self.direction == ReadingDirection::VerticalScroll {
            self.show_toast("Not available in Webtoon mode");
            return;
        }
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

    /// Move forward (`forward = true`) or backward (`forward = false`) by `steps` spreads in one shot.
    pub fn turn_pages(&mut self, forward: bool, steps: usize) {
        if steps == 0 {
            return;
        }
        let narrow = self.viewport_narrow.load(Ordering::Relaxed);
        let active = {
            let Ok(mut out) = self.out.lock() else { return };
            if out.page_count == 0 {
                return;
            }
            let plan = self.build_spread_plan(&out, narrow);
            let mut next = out.current_page;
            for _ in 0..steps {
                let stepped = plan.step_from(next, forward);
                if stepped == next {
                    break;
                }
                next = stepped;
            }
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
        let mut completed_path: Option<PathBuf> = None;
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
                let (page_count, is_at_end) = self.out.lock().map_or((0, false), |o| {
                    let plan = self.build_spread_plan(&o, narrow);
                    let (a, b) = plan.pair_for(next);
                    let end_page = next.max(a.unwrap_or(0)).max(b.unwrap_or(0));
                    (o.page_count, o.page_count > 0 && end_page + 1 >= o.page_count)
                });
                if page_count > 0 && is_at_end {
                    completed_path = Some(path.clone());
                }
                let now = now_epoch_secs();
                let entry = self.progress_meta.entry(path).or_default();
                if entry.started_at_epoch_secs == 0 {
                    entry.started_at_epoch_secs = now;
                }
                entry.last_page = next;
                entry.last_read_epoch_secs = now;
                self.progress_version = self.progress_version.wrapping_add(1);
                self.schedule_save();
            }
        }
        if let Some(p) = completed_path {
            self.on_book_completed(&p);
        }
    }

    /// Move forward (`forward = true`) or backward (`forward = false`), respecting smart spreads.
    pub fn turn_page(&mut self, forward: bool) {
        self.turn_pages(forward, 1);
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
        if self.incognito {
            return;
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
        let now = now_epoch_secs();
        let meta = self.progress_meta.entry(path.to_path_buf()).or_default();
        if read && meta.started_at_epoch_secs == 0 {
            meta.started_at_epoch_secs = now;
        }
        meta.last_page = target_page;
        meta.last_read_epoch_secs = if read { now } else { 0 };
        self.progress_version = self.progress_version.wrapping_add(1);
        self.schedule_save();
        if read {
            self.on_book_completed(path);
        }
    }

    pub fn remove_from_library(&mut self, path: &Path) {
        let series_empty = if let Ok(mut out) = self.out.lock() {
            out.library.remove_by_path(path);
            out.covers.remove(path);
            out.cover_lru.retain(|p| p != path);
            out.series_overrides.remove(path);
            out.missing_paths.remove(path);
            self.selected_series
                .as_deref()
                .is_some_and(|name| out.library.series_group_by_name(name).is_none())
        } else {
            false
        };
        if series_empty {
            self.selected_series = None;
        }
        if self.details_path.as_deref() == Some(path) {
            self.details_path = None;
        }
        if self.properties_path.as_deref() == Some(path) {
            self.properties_path = None;
        }
        self.selected_paths.remove(path);
        self.progress_meta.remove(path);
        self.progress_version = self.progress_version.wrapping_add(1);
        self.bookmarks_by_path.remove(path);
        self.spread_overrides_by_path.remove(path);
        self.series_overrides_by_path.remove(path);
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

    /// Scoped on-demand AniList fetch: requests ONLY the active `kind` (`Manga` or `Anime`)
    /// and active `status` filter slice (plus stats only when missing/force-refreshed).
    pub fn request_anilist_hub(&mut self) {
        self.request_anilist_hub_force(false);
    }

    pub fn request_anilist_hub_force(&mut self, force: bool) {
        let user_id = self
            .out
            .lock()
            .ok()
            .and_then(|o| o.anilist_viewer.as_ref().map(|v| v.id));
        let Some(user_id) = user_id else {
            self.request_anilist_viewer();
            return;
        };
        let kind = self.anilist_media_kind;
        let status = self.anilist_status_filter;
        let key = (kind, status);
        if !force
            && (self.anilist_hub_requested_keys.contains(&key)
                || (status.is_some() && self.anilist_hub_requested_keys.contains(&(kind, None))))
        {
            return;
        }
        let need_stats = force
            || self
                .out
                .lock()
                .ok()
                .is_some_and(|o| o.anilist_stats.is_none());
        self.anilist_hub_requested_keys.insert(key);
        if let Ok(mut out) = self.out.lock() {
            out.anilist_hub_loading = true;
            out.anilist_hub_error = None;
        }
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::FetchList {
                user_id,
                kind,
                status,
                fetch_stats: need_stats,
            });
        }
    }

    pub fn request_anilist_browse(&mut self) {
        let kind = self.anilist_media_kind;
        let query = self.anilist_search_edit.text.trim().to_owned();
        self.anilist_browse_requested_kinds.insert(kind);
        if let Ok(mut out) = self.out.lock() {
            out.anilist_browse_loading = true;
            out.anilist_hub_error = None;
        }
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::BrowseSearch { kind, query });
        }
    }

    /// Prioritized fetch for a single clicked AniList card's cover and optional banner
    /// so it jumps ahead of any background list thumbnail downloads.
    pub fn prioritize_anilist_card_media(
        &self,
        media_id: u64,
        cover_url: Option<&str>,
        banner_url: Option<&str>,
        persist_to_disk: bool,
    ) {
        if let Some(tx) = &self.tracker_tx {
            if let Some(url) = cover_url {
                let _ = tx.send(TrackerCmd::FetchPriorityCover {
                    media_id,
                    url: url.to_owned(),
                    persist_to_disk,
                });
            }
            if let Some(url) = banner_url {
                self.request_banner(media_id, url, persist_to_disk);
            }
        }
    }

    pub fn save_anilist_entry(
        &mut self,
        mut item: ruka_core::tracker::AniListListItem,
        status: ruka_core::tracker::AniListListStatus,
        progress: u32,
        progress_volumes: u32,
        score: f32,
    ) {
        let clamped_score = score.clamp(0.0, 10.0);
        item.list_status = Some(status);
        item.progress = progress;
        item.progress_volumes = progress_volumes;
        item.score = clamped_score;
        if self
            .anilist_selected_item
            .as_ref()
            .is_some_and(|cur| cur.media_id == item.media_id)
        {
            self.anilist_selected_item = Some(item.clone());
        }
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::SaveListEntry {
                item: Box::new(item),
                status,
                progress,
                progress_volumes,
                score: clamped_score,
            });
        }
    }

    pub fn delete_anilist_entry(&mut self, entry_id: u64, media_id: u64, kind: ruka_core::tracker::AniListMediaKind) {
        if let Some(cur) = self.anilist_selected_item.as_mut()
            && cur.media_id == media_id
        {
            cur.entry_id = None;
            cur.list_status = None;
            cur.progress = 0;
            cur.progress_volumes = 0;
            cur.score = 0.0;
        }
        if let Some(tx) = &self.tracker_tx {
            let _ = tx.send(TrackerCmd::DeleteListEntry {
                entry_id,
                media_id,
                kind,
            });
        }
    }
}
