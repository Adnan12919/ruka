//! Single canonical filesystem watcher service backed by native `rune-fs-watch`.
//!
//! Serves both:
//! - Watched local library folders (incremental `.cbz` add/remove without full rescans)
//! - `$XDG_CONFIG_HOME/ruka/themes.toml` live reload (sets `themes_dirty` for `poll()`)

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use rune::Waker;
use rune_fs_watch::{EventKind, RecursiveMode, Watcher};

use crate::state::{ImportCmd, WorkerOut};

fn is_cbz_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cbz"))
}

/// Shared native `rune-fs-watch` owner for both library folders and `themes.toml`.
pub struct FsWatcherService {
    watcher: Watcher,
    watched_folders: HashSet<PathBuf>,
    themes_parent_canon: Option<PathBuf>,
}

impl FsWatcherService {
    pub fn start(
        themes_file: PathBuf,
        themes_dirty: Arc<AtomicBool>,
        import_tx: mpsc::Sender<ImportCmd>,
        out: Arc<Mutex<WorkerOut>>,
        waker: Waker,
    ) -> Option<Self> {
        let watched_theme = std::fs::canonicalize(&themes_file).unwrap_or_else(|_| themes_file.clone());
        let watched_theme_name = watched_theme.file_name().map(std::ffi::OsStr::to_os_string);
        let themes_parent_canon = themes_file
            .parent()
            .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
        let mut watcher = Watcher::new(move |res| {
            let Ok(ev) = res else { return };
            let mut created_cbz = Vec::new();
            let mut modified_cbz = Vec::new();
            let mut removed_cbz = Vec::new();
            let mut theme_touched = false;

            for path in ev.paths {
                // Fast path: skip `fs::canonicalize()` syscall for unrelated files in watched trees.
                if watched_theme_name.as_deref() == path.file_name() {
                    let canon_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if canon_path == watched_theme {
                        theme_touched = true;
                        continue;
                    }
                }
                if is_cbz_path(&path) {
                    match ev.kind {
                        EventKind::Remove => removed_cbz.push(path),
                        EventKind::Modify => modified_cbz.push(path),
                        EventKind::Create => created_cbz.push(path),
                        _ => {}
                    }
                }
            }

            if theme_touched {
                themes_dirty.store(true, Ordering::Release);
                waker();
            }
            if !removed_cbz.is_empty()
                && let Ok(mut guard) = out.lock()
            {
                let mut any = false;
                for path in removed_cbz {
                    if !path.exists() {
                        // Preserve library entry, metadata, and progress; mark missing so atomic
                        // renames or temporary unmounts never silently destroy user data.
                        guard.covers.remove(&path);
                        guard.cover_lru.retain(|p| p != &path);
                        if guard.missing_paths.insert(path) {
                            any = true;
                        }
                    }
                }
                if any {
                    waker();
                }
            }
            let existing_created: Vec<PathBuf> =
                created_cbz.into_iter().filter(|p| p.exists()).collect();
            if !existing_created.is_empty() {
                let _ = import_tx.send(ImportCmd::ImportFiles(existing_created));
            }
            let existing_modified: Vec<PathBuf> =
                modified_cbz.into_iter().filter(|p| p.exists()).collect();
            if !existing_modified.is_empty() {
                let _ = import_tx.send(ImportCmd::ReindexFiles(existing_modified));
            }
        })
        .ok()?;

        if let Some(parent) = themes_file.parent() {
            let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
        }

        Some(Self {
            watcher,
            watched_folders: HashSet::new(),
            themes_parent_canon,
        })
    }

    /// Reconcile active watched folders with the user's current setting and folder list.
    pub fn sync_folders(&mut self, enabled: bool, folders: &[PathBuf]) {
        let target: HashSet<PathBuf> = if enabled {
            folders.iter().filter(|p| p.is_dir()).cloned().collect()
        } else {
            HashSet::new()
        };

        let to_remove: Vec<PathBuf> = self
            .watched_folders
            .difference(&target)
            .cloned()
            .collect();
        for dir in to_remove {
            let dir_canon = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if self.themes_parent_canon.as_deref() != Some(dir_canon.as_path()) {
                let _ = self.watcher.unwatch(&dir);
            }
            self.watched_folders.remove(&dir);
        }

        for dir in target {
            if self.watched_folders.insert(dir.clone()) {
                let _ = self.watcher.watch(&dir, RecursiveMode::Recursive);
            }
        }
    }
}
