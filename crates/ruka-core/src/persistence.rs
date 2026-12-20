//! Versioned atomic JSON persistence and debounced background save worker.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::input::InputMode;
use crate::library::{CardSize, LibraryEntry, LibraryFilter, SortBy};
use crate::reader::{FitMode, ReadingDirection, SpreadOverride};
use crate::themes::ReaderBackdrop;

/// Current on-disk state schema version.
pub const STATE_VERSION: u32 = 1;

const DEBOUNCE_DELAY: Duration = Duration::from_millis(500);
const MAX_DEBOUNCE_DELAY: Duration = Duration::from_millis(2000);

/// Resolve Ruka's data directory (`$RUKA_DATA_DIR`, `$XDG_DATA_HOME/ruka`, or `$HOME/.local/share/ruka`).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUKA_DATA_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("ruka");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(home).join(".local/share/ruka");
    }
    std::env::temp_dir().join("ruka")
}

/// Default path for the persisted state file.
pub fn default_state_path() -> PathBuf {
    data_dir().join("state.json")
}

/// Current UNIX epoch timestamp in seconds.
pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Theme appearance override.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const LABELS: [&'static str; 3] = ["Auto", "Light", "Dark"];

    pub const fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }
}

/// Persisted user settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedSettings {
    pub input_mode: InputMode,
    pub direction: ReadingDirection,
    pub fit: FitMode,
    pub double_spread: bool,
    pub sort_asc: bool,
    pub card_rounding: u8,
    pub first_page_is_cover: bool,
    pub remember_zoom: bool,
    pub zoom_level: f32,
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
    pub watch_folders: bool,
    pub webtoon_padding: f32,
    pub spread_ratio_threshold: f32,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            input_mode: InputMode::Standard,
            direction: ReadingDirection::RightToLeft,
            fit: FitMode::FitPage,
            double_spread: false,
            sort_asc: true,
            card_rounding: 1,
            first_page_is_cover: true,
            remember_zoom: false,
            zoom_level: 1.0,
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
            watch_folders: true,
            webtoon_padding: 0.0,
            spread_ratio_threshold: crate::reader::DEFAULT_SPREAD_RATIO_THRESHOLD,
        }
    }
}

/// Per-book reading timestamps alongside `last_page`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BookProgress {
    pub last_page: usize,
    pub last_read_epoch_secs: u64,
    pub date_added_epoch_secs: u64,
}

/// Complete persisted application state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub version: u32,
    pub settings: PersistedSettings,
    pub folders: Vec<PathBuf>,
    pub entries: Vec<LibraryEntry>,
    pub progress: HashMap<PathBuf, BookProgress>,
    pub bookmarks: HashMap<PathBuf, Vec<usize>>,
    pub spread_overrides: HashMap<PathBuf, HashMap<usize, SpreadOverride>>,
    pub series_overrides: HashMap<PathBuf, String>,
    pub marks: HashMap<PathBuf, HashMap<char, usize>>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            settings: PersistedSettings::default(),
            folders: Vec::new(),
            entries: Vec::new(),
            progress: HashMap::new(),
            bookmarks: HashMap::new(),
            spread_overrides: HashMap::new(),
            series_overrides: HashMap::new(),
            marks: HashMap::new(),
        }
    }
}

/// Load persisted state from `path`. If corrupt, backs up to `<path>.corrupt` and returns defaults.
pub fn load_state(path: &Path) -> PersistedState {
    let Ok(bytes) = fs::read(path) else {
        return PersistedState::default();
    };
    match serde_json::from_slice::<PersistedState>(&bytes) {
        Ok(mut state) => {
            state.version = STATE_VERSION;
            state
        }
        Err(_) => {
            let mut corrupt_path = path.as_os_str().to_os_string();
            corrupt_path.push(".corrupt");
            let _ = fs::rename(path, PathBuf::from(corrupt_path));
            PersistedState::default()
        }
    }
}

/// Atomically write `state` to `path` via temp file + `sync_all` + rename.
pub fn save_state_atomic(path: &Path, state: &PersistedState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp_path = PathBuf::from(tmp_name);

    let json =
        serde_json::to_vec(state).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let write_res = (|| -> io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(&json)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}

enum SaveCmd {
    Schedule(PersistedState),
    FlushNow(PersistedState),
    Shutdown,
}

/// Background worker that coalesces rapid state updates to avoid SSD wear.
pub struct SaveWorker {
    tx: Option<mpsc::Sender<SaveCmd>>,
    handle: Option<JoinHandle<()>>,
}

impl SaveWorker {
    /// Spawn a background save worker writing to `path`.
    pub fn spawn(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<SaveCmd>();
        let handle = thread::spawn(move || {
            let mut pending: Option<PersistedState> = None;
            let mut first_dirty_at: Option<Instant> = None;

            loop {
                let cmd = if let Some(first_at) = first_dirty_at {
                    let max_rem = MAX_DEBOUNCE_DELAY.saturating_sub(first_at.elapsed());
                    let wait = DEBOUNCE_DELAY.min(max_rem);
                    match rx.recv_timeout(wait) {
                        Ok(c) => Some(c),
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(state) = pending.take() {
                                let _ = save_state_atomic(&path, &state);
                            }
                            first_dirty_at = None;
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match rx.recv() {
                        Ok(c) => Some(c),
                        Err(_) => break,
                    }
                };

                match cmd {
                    Some(SaveCmd::Schedule(state)) => {
                        pending = Some(state);
                        if first_dirty_at.is_none() {
                            first_dirty_at = Some(Instant::now());
                        }
                    }
                    Some(SaveCmd::FlushNow(state)) => {
                        pending = None;
                        first_dirty_at = None;
                        let _ = save_state_atomic(&path, &state);
                    }
                    Some(SaveCmd::Shutdown) | None => break,
                }
            }

            if let Some(state) = pending.take() {
                let _ = save_state_atomic(&path, &state);
            }
        });

        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    /// Schedule a debounced background save (coalesced over 500ms..2000ms).
    pub fn schedule(&self, state: PersistedState) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(SaveCmd::Schedule(state));
        }
    }

    /// Flush `state` immediately in the background worker.
    pub fn flush_now(&self, state: PersistedState) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(SaveCmd::FlushNow(state));
        }
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(SaveCmd::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_state_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ruka_persist_test_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir.join("state.json")
    }

    #[test]
    fn round_trip_atomic_save_and_load_preserves_state() {
        let path = temp_state_path("roundtrip");
        let mut state = PersistedState::default();
        state.settings.input_mode = InputMode::Vim;
        state.settings.double_spread = true;
        state.folders.push(PathBuf::from("/manga"));
        state.entries.push(LibraryEntry {
            path: PathBuf::from("/manga/vol1.cbz"),
            title: "Vol 1".into(),
            series: Some("Test".into()),
            page_count: 24,
            last_page: 7,
            ..Default::default()
        });
        state.bookmarks.insert(PathBuf::from("/manga/vol1.cbz"), vec![3, 12]);

        save_state_atomic(&path, &state).expect("save succeeds");
        let loaded = load_state(&path);
        assert_eq!(loaded, state);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn corrupt_state_is_backed_up_and_returns_default() {
        let path = temp_state_path("corrupt");
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, b"{not valid json").expect("write corrupt");

        let loaded = load_state(&path);
        assert_eq!(loaded, PersistedState::default());

        let mut backup = path.as_os_str().to_os_string();
        backup.push(".corrupt");
        assert!(PathBuf::from(backup).exists());

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn save_worker_coalesces_and_flushes_on_drop() {
        let path = temp_state_path("worker");
        {
            let worker = SaveWorker::spawn(path.clone());
            let mut s1 = PersistedState::default();
            s1.settings.zoom_level = 1.5;
            worker.schedule(s1);

            let mut s2 = PersistedState::default();
            s2.settings.zoom_level = 2.0;
            worker.schedule(s2);
        } // Drop flushes pending state

        let loaded = load_state(&path);
        assert_eq!(loaded.settings.zoom_level, 2.0);

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
