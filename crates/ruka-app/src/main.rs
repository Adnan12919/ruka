#![forbid(unsafe_code)]

//! Ruka application entry point — slim composition root delegating to modular subsystems.

mod desktop;
mod dialogs;
mod keybindings;
mod state;
mod views;
mod watcher;
mod workers;

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use ruka_core::input::Action;
use ruka_core::library::LibraryIndex;
use ruka_core::persistence::{SaveWorker, ThemeMode, default_state_path, load_state};
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_core::themes::{ensure_starter_themes_file, load_custom_themes, themes_toml_path};
use ruka_ui::icons;
use ruka_ui::primitives::{action_icon_button, apply_surface_material, frost_new_overlays};
use ruka_ui::shell::{NavSection, build_shell};
use ruka_ui::theme::{glass_modal_kit, ruka_kit};
use rune::{
    AppSpec, Cx, El, GpuBudget, ImageCache, Tx, Waker, WindowBackdrop, col, el, text,
};
use rune_kit::shell::Toolbar;
use rune_kit::{IconButton, Select, SelectOption, Toast, ToastRegion};

use crate::desktop::{install_desktop_entry, install_desktop_icon, parse_cli_args};
use crate::dialogs::{
    bookmarks_drawer_modal, confirm_modal, details_modal, help_modal, properties_modal,
    series_dialog_modal, settings_modal, vim_command_bar,
};
use crate::keybindings::on_key;
use crate::state::{ImportCmd, ReaderCmd, State};
use crate::views::library::{continue_reading_view, library_view};
use crate::views::reader::reader_view;
use crate::watcher::FsWatcherService;
use crate::workers::{spawn_import_pool, spawn_reader_worker};

fn setup(s: &mut State, waker: Waker) {
    let state_path = default_state_path();
    let persisted = load_state(&state_path);
    s.apply_settings(persisted.settings);
    s.library_folders = persisted.folders;
    s.bookmarks_by_path = persisted.bookmarks;
    s.spread_overrides_by_path = persisted.spread_overrides;
    s.series_overrides_by_path = persisted.series_overrides;
    s.marks_by_path = persisted.marks;
    s.progress_meta = persisted.progress;

    let cli = parse_cli_args(std::env::args());
    if cli.force_vim {
        s.input_mode = ruka_core::input::InputMode::Vim;
    }

    let themes_path = themes_toml_path();
    ensure_starter_themes_file(&themes_path);
    match load_custom_themes(&themes_path) {
        Ok(list) => s.custom_themes = list,
        Err(err) => s.custom_themes_error = Some(err.to_string()),
    }

    let mut entries = persisted.entries;
    for entry in &mut entries {
        if let Some(prog) = s.progress_meta.get(&entry.path) {
            entry.last_page = prog.last_page.min(entry.page_count.saturating_sub(1));
        }
        if let Some(series_override) = s.series_overrides_by_path.get(&entry.path) {
            entry.series = Some(series_override.clone());
        }
    }
    let cover_paths: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
    if let Ok(mut guard) = s.out.lock() {
        guard.library = LibraryIndex::from_entries(entries);
        guard.series_overrides = s
            .series_overrides_by_path
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
    }

    s.save_worker = Some(SaveWorker::spawn(state_path));

    let (resident, volatile) =
        ruka_core::memory::gpu_budget_tiers(ruka_core::memory::system_memory_budget());
    ImageCache::set_gpu_budget(Some(GpuBudget { resident, volatile }));
    let dirty_flag = s.worker_dirty.clone();
    let waker: Waker = Arc::new(move || {
        dirty_flag.store(true, Ordering::Release);
        waker();
    });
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
    let _ = import_tx.send(ImportCmd::RefreshStats);
    let watcher_import_tx = import_tx.clone();
    s.import_tx = Some(import_tx);

    spawn_import_pool(import_rx, cache.clone(), out.clone(), waker.clone());
    spawn_reader_worker(
        reader_rx,
        cache,
        out.clone(),
        s.incognito_flag.clone(),
        waker.clone(),
    );

    s.watcher = FsWatcherService::start(
        themes_path,
        s.themes_dirty.clone(),
        watcher_import_tx,
        out,
        waker,
    );
    s.sync_watcher();

    if let Some(path) = cli.open_path {
        s.open_cbz(path);
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (vw, vh) = cx.unoccluded_viewport_size();
    let reduced_motion = cx.system_reduced_motion();
    s.viewport_narrow.store(vw < vh, Ordering::Relaxed);
    s.reduced_motion.store(reduced_motion, Ordering::Relaxed);
    s.last_viewport_width.store(vw.to_bits(), Ordering::Relaxed);
    s.last_viewport_height.store(vh.to_bits(), Ordering::Relaxed);
    let dark = match s.theme_mode {
        ThemeMode::System => cx.system_dark(),
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    };
    let compositor_blur = s.transparency_blur && cx.window_backdrop_supported(WindowBackdrop::Blur);
    let reduced_transparency = !s.transparency_blur || cx.system_reduced_transparency();
    let increased_contrast = cx.system_increased_contrast();
    let text_scale = cx.system_text_scale();
    let rounding = s.card_rounding.index() as u8;
    let kits = {
        let cached = s
            .kit_cache
            .borrow()
            .as_ref()
            .filter(|(ck, _)| {
                ck.dark == dark
                    && ck.text_scale_bits == text_scale.to_bits()
                    && ck.rounding == rounding
                    && ck.compositor_blur == compositor_blur
                    && ck.reduced_transparency == reduced_transparency
                    && ck.increased_contrast == increased_contrast
                    && ck.builtin_theme == s.builtin_theme
                    && ck.custom_theme == s.custom_theme
                    && ck.custom_themes_gen == s.custom_themes_gen
            })
            .map(|(_, kits)| kits.clone());
        match cached {
            Some(kits) => kits,
            None => {
                let built = ruka_kit(
                    dark,
                    text_scale,
                    s.card_rounding,
                    compositor_blur,
                    reduced_transparency,
                    increased_contrast,
                    Some(s.active_builtin_theme()),
                    s.active_custom_theme(),
                );
                let glass = glass_modal_kit(&built);
                let mut dialog = glass.clone();
                dialog.c.layer_01 = rune::Color::TRANSPARENT;
                let neutral = rune_kit::Kit::neutral(dark);
                let kits = crate::state::CachedKits {
                    main: Rc::new(built),
                    glass: Rc::new(glass),
                    dialog: Rc::new(dialog),
                    neutral: Rc::new(neutral),
                };
                let kit_key = crate::state::KitCacheKey {
                    dark,
                    text_scale_bits: text_scale.to_bits(),
                    rounding,
                    compositor_blur,
                    reduced_transparency,
                    increased_contrast,
                    builtin_theme: s.builtin_theme.clone(),
                    custom_theme: s.custom_theme.clone(),
                    custom_themes_gen: s.custom_themes_gen,
                };
                *s.kit_cache.borrow_mut() = Some((kit_key, kits.clone()));
                kits
            }
        }
    };
    let k: &rune_kit::Kit = &kits.main;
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

    let dir_icon = match s.direction {
        ReadingDirection::RightToLeft => &icons::DIR_RTL,
        ReadingDirection::LeftToRight => &icons::DIR_LTR,
        ReadingDirection::VerticalScroll => &icons::VERTICAL_SCROLL,
    };
    let dir_btn = IconButton::new(dir_icon)
        .help(s.direction.label())
        .on_press(|s: &mut State| s.set_direction(s.direction.next()))
        .build(&k);

    let spread_icon = if s.double_spread {
        &icons::SPREAD
    } else {
        &icons::SINGLE_PAGE
    };
    let spread_btn = action_icon_button(spread_icon, Action::ToggleDoubleSpread, s.input_mode)
        .pressed(s.double_spread)
        .on_press(|s: &mut State| {
            s.double_spread = !s.double_spread;
            s.show_toast(if s.double_spread {
                "Double-Page Spread: On"
            } else {
                "Double-Page Spread: Off"
            });
            s.schedule_save();
        })
        .build(&k);

    let settings_btn = action_icon_button(&icons::SETTINGS, Action::OpenSettings, s.input_mode)
        .pressed(s.settings_open)
        .on_press(|s: &mut State| {
            s.settings_open = true;
            if let Some(tx) = &s.import_tx {
                let _ = tx.send(ImportCmd::RefreshStats);
            }
        })
        .build(&k);

    let back_btn = action_icon_button(&icons::CHEVRON_LEFT, Action::ExitOrClose, s.input_mode)
        .help("Back to Library")
        .on_press(|st: &mut State| st.close_reader())
        .build(&k);

    let is_full_screen = cx.is_full_screen();
    let mut toolbar = Toolbar::new().title(title);
    if s.reading {
        let zoom_pct = s.effective_zoom_pct();
        let custom_zoom = if s.direction == ReadingDirection::VerticalScroll {
            (s.webtoon_zoom - 1.0).abs() > 0.01
        } else {
            !s.zoom_pan.fitted()
        };
        let mut fit_options: Vec<SelectOption> = FitMode::ALL
            .into_iter()
            .map(|m| SelectOption::new(m.id(), m.label()))
            .collect();
        let current_fit_id = if custom_zoom {
            fit_options.insert(0, SelectOption::new("custom-zoom", format!("{zoom_pct}%")));
            "custom-zoom"
        } else {
            s.fit.id()
        };
        let fit_select = Select::options("reader-fit-select", fit_options)
            .icon(&icons::FIT)
            .label("Zoom & Fit")
            .current(Some(current_fit_id))
            .open_state(&s.fit_select, |st: &mut State| &mut st.fit_select)
            .on_choose(|st: &mut State, id, tx| {
                if let Some(mode) = FitMode::from_id(id) {
                    st.apply_fit_mode(mode, tx);
                    st.show_toast(mode.label());
                    st.schedule_save();
                }
            })
            .build(&k, &mut overlays);

        let bookmarked = out
            .as_ref()
            .is_some_and(|o| s.bookmarks.contains(&o.current_page));
        let bm_btn = action_icon_button(&icons::BOOKMARK, Action::ToggleBookmark, s.input_mode)
            .pressed(bookmarked)
            .on_press(|st: &mut State| st.toggle_bookmark())
            .build(&k);

        let fs_btn = action_icon_button(&icons::FULLSCREEN, Action::ToggleFullscreen, s.input_mode)
            .pressed(is_full_screen)
            .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_full_screen())
            .build(&k);

        toolbar = toolbar.leading(back_btn);
        if let Some(o) = out.as_ref() {
            let counter = if o.page_count == 0 {
                "0 / 0".to_owned()
            } else {
                format!("{} / {}", o.current_page + 1, o.page_count)
            };
            toolbar = toolbar.leading(
                text(counter)
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            );
        }
        // Keep the reader toolbar minimal and uniform across all window widths.
        // Secondary actions (Bookmarks Drawer, Incognito, Reader Info) remain available via
        // keyboard shortcuts and the reader context menu.
        toolbar = toolbar
            .trailing(fit_select)
            .trailing(dir_btn)
            .trailing(spread_btn)
            .trailing(bm_btn)
            .trailing(fs_btn);
    }
    let toolbar = toolbar.trailing(settings_btn);

    let pane_w = if s.reading || !s.shell.sidebar.is_open() || s.shell.is_compact() {
        vw.max(320.0)
    } else {
        (vw - s.shell.sidebar.width()).max(320.0)
    };
    let pane_size = [pane_w, (vh - 48.0).max(240.0)];

    let main = if s.reading {
        reader_view(s, out.as_deref(), pane_size, &k, &mut overlays)
    } else {
        match s.shell.active {
            NavSection::ContinueReading => continue_reading_view(s, out.as_deref(), &k),
            NavSection::Library => library_view(s, out.as_deref(), pane_w, &kits.main, &mut overlays),
        }
    };

    // Settings uses its own opaque, clipped SplitView dialog surface; skip full-screen
    // wrapper backdrop blur on dialogs so Light Mode never clips or bleeds through.
    settings_modal(s, out.as_deref(), [vw, vh], reduced_motion, &kits, &mut overlays);
    help_modal(s, &kits.glass, &mut overlays);
    bookmarks_drawer_modal(s, &kits.glass, &mut overlays);
    series_dialog_modal(s, &kits.glass, &mut overlays);
    details_modal(s, out.as_deref(), &kits.glass, &mut overlays);
    properties_modal(s, out.as_deref(), &kits.glass, &mut overlays);
    confirm_modal(s, &kits.glass, &mut overlays);
    let modal_start = overlays.len();
    vim_command_bar(s, &k, &mut overlays);
    if let Some(msg) = s.toast_msg.as_deref() {
        let toast = Toast::new("ruka-toast", msg)
            .on_close(|st: &mut State| st.toast_msg = None)
            .build(&k);
        overlays.push(ToastRegion::new().toast(toast).build(&k));
    }
    frost_new_overlays(&mut overlays, modal_start, &k);

    let root_view = if s.reading {
        let inset = cx.titlebar_inset();
        let toolbar_el = if k.metrics.popup_backdrop.is_some() {
            toolbar.material(rune::SystemMaterial::Popover).build(&k)
        } else {
            toolbar.build(&k)
        };
        let header = if inset > 0.0 {
            el().w_full().pl(inset).child(toolbar_el)
        } else {
            toolbar_el
        };
        // Reader view paints its own single-layer translucent `backdrop_color` fill so
        // `reader_root` stays unfilled and only requests compositor blur (`ext_background_effect_v1`).
        let reader_root = col()
            .w_full()
            .h_full()
            .child(header)
            .child(el().w_full().grow(1.0).min_h(0.0).child(main));
        apply_surface_material(reader_root, &k, rune::SystemMaterial::Sidebar)
    } else {
        build_shell(
            &s.shell,
            |app: &mut State| &mut app.shell,
            |app: &mut State| app.settings_open = true,
            s.settings_open,
            reduced_motion,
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

fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = s.worker_dirty.swap(false, Ordering::AcqRel);

    let drained_added: Vec<(PathBuf, u64)> = s
        .out
        .lock()
        .ok()
        .map(|mut g| std::mem::take(&mut g.added_timestamps))
        .unwrap_or_default();
    if !drained_added.is_empty() {
        for (path, ts) in drained_added {
            let entry = s.progress_meta.entry(path).or_default();
            if entry.date_added_epoch_secs == 0 {
                entry.date_added_epoch_secs = ts;
            }
        }
        s.progress_version = s.progress_version.wrapping_add(1);
        s.schedule_save();
        changed = true;
    }

    if s.reading {
        if s.direction == ReadingDirection::VerticalScroll
            && let Some(target_page) = s.pending_webtoon_scroll_page.get()
        {
            let page_count = s.out.lock().map_or(0, |o| o.page_count);
            if page_count > 0 {
                let target = target_page.min(page_count - 1);
                s.pending_webtoon_scroll_page.set(None);
                tx.scroll_key_to(format!("reader-webtoon-rows/page-{target}"), 0.0);
                changed = true;
            }
        }
        if let Some(scale) = s.pending_zoom_restore.take() {
            s.zoom_pan.set_view(
                rune_kit::zoom_pan::ZoomPanView::Held {
                    scale,
                    pan: [0.0, 0.0],
                },
                tx,
            );
            changed = true;
        } else if s.pending_fit_apply {
            s.apply_fit_mode(s.fit, tx);
            changed = true;
        } else if s.sync_zoom_level() {
            changed = true;
        }
    }

    if s.themes_dirty.swap(false, Ordering::AcqRel) {
        s.reload_custom_themes();
        changed = true;
    }

    let vw = f32::from_bits(s.last_viewport_width.load(Ordering::Relaxed));
    if vw > 0.0 && (vw < ruka_ui::shell::COMPACT_BREAKPOINT) != s.shell.is_compact() {
        s.shell.sync_viewport(vw);
        changed = true;
    }

    // Schedule exact native wakeups for toast dismissal and debounced persistence saves
    // so timers fire on time with zero idle polling frames.
    if let Some(until) = s.toast_until {
        let now = Instant::now();
        if now >= until {
            s.toast_msg = None;
            s.toast_until = None;
            changed = true;
        } else {
            tx.wake_after(until.duration_since(now));
        }
    }

    if s.save_dirty.get()
        && let Some(dirty_at) = s.save_dirty_at.get()
    {
        const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
        let elapsed = dirty_at.elapsed();
        if elapsed >= SAVE_DEBOUNCE {
            s.commit_deferred_save();
        } else {
            tx.wake_after(SAVE_DEBOUNCE - elapsed);
        }
    }

    changed
}

fn main() {
    let cli = parse_cli_args(std::env::args());
    if cli.install_desktop || cli.install_icons {
        if cli.install_desktop
            && let Ok(exe) = std::env::current_exe()
        {
            match install_desktop_entry(&exe) {
                Ok(path) => eprintln!("Installed desktop entry at {}", path.display()),
                Err(err) => eprintln!("Failed to install desktop entry: {err}"),
            }
        }
        if cli.install_icons {
            match install_desktop_icon() {
                Ok(path) => eprintln!("Installed icon at {}", path.display()),
                Err(err) => eprintln!("Failed to install icon: {err}"),
            }
        }
        return;
    }
    rune::App::new(AppSpec::<State> {
        families: ("system-ui, ui-sans-serif, sans-serif, Inter", "ui-monospace"),
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Ruka", (1100.0, 760.0), State::default, view)
    })
    .transparent(true)
    .max_native_materials(16)
    .run();
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::sync::Mutex;

    use ruka_core::archive::CbzArchive;
    use ruka_core::input::InputMode;
    use ruka_core::library::{LibraryEntry, scan_cbz_folder};
    use ruka_core::themes::ReaderBackdrop;
    use ruka_ui::theme::CardRounding;
    use rune::{Env, Key, KeyEvent, Mods, PointerPress, Runtime};

    use super::*;
    use crate::state::{ConfirmAction, SettingsTab, WorkerOut};
    use crate::workers::index_cbz_entry;

    #[test]
    fn reader_toolbar_fit_select_bookmarks_and_context_menu_render_headlessly() {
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
        let (scrubber_rect, _) = rt
            .presented("reader-scrubber-pill")
            .expect("reader scrubber pill presented");
        assert!(
            scrubber_rect[1] > 600.0 && scrubber_rect[3] < 80.0,
            "scrubber must be pinned compactly at the bottom edge, got {scrubber_rect:?}"
        );
        let trigger_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("reader-fit-select-trigger") && !e.exiting)
            .expect("fit select trigger")
            .rect;
        let (tx, ty) = (
            trigger_rect[0] + trigger_rect[2] * 0.5,
            trigger_rect[1] + trigger_rect[3] * 0.5,
        );
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.fit_select.is_open());

        let opt_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("reader-fit-select-option-fit-width") && !e.exiting)
            .expect("fit-width option")
            .rect;
        let (ox, oy) = (
            opt_rect[0] + opt_rect[2] * 0.5,
            opt_rect[1] + opt_rect[3] * 0.5,
        );
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(2.0 / 60.0);
        assert_eq!(rt.state.fit, FitMode::FitWidth);
        assert!(!rt.state.fit_select.is_open());

        rt.state.reader_menu = Some(PointerPress { x: 200.0, y: 200.0 });
        rt.frame(3.0 / 60.0);
    }

    #[test]
    fn native_pinch_to_zoom_works_on_canvas_and_lateral_zones() {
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

        let mut rt = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.state.reading = true;
        if let Ok(mut out) = rt.state.out.lock() {
            out.page_count = 2;
            out.current_page = 0;
            out.pages.insert(0, img);
        }
        rt.frame(0.0);
        let initial_scale = rt.state.zoom_pan.scale();

        // On a 1x1 image in a 1100x712 pane, initial fit scale is clamped to max_scale (8.0).
        // Pinch in over the left lateral click zone, then pinch back out.
        rt.touch(1, rune::TouchPhase::Started, 60.0, 380.0, 0.0);
        rt.touch(2, rune::TouchPhase::Started, 220.0, 380.0, 0.01);
        rt.touch(2, rune::TouchPhase::Moved, 110.0, 380.0, 0.02);
        rt.touch(2, rune::TouchPhase::Ended, 110.0, 380.0, 0.03);
        rt.touch(1, rune::TouchPhase::Ended, 60.0, 380.0, 0.04);
        rt.frame(1.0 / 60.0);
        let after_pinch_in = rt.state.zoom_pan.scale();
        assert!(
            after_pinch_in < initial_scale,
            "pinch-in over lateral zone must zoom out natively ({after_pinch_in} vs {initial_scale})"
        );

        rt.touch(1, rune::TouchPhase::Started, 60.0, 380.0, 0.10);
        rt.touch(2, rune::TouchPhase::Started, 110.0, 380.0, 0.11);
        rt.touch(2, rune::TouchPhase::Moved, 220.0, 380.0, 0.12);
        rt.touch(2, rune::TouchPhase::Ended, 220.0, 380.0, 0.13);
        rt.touch(1, rune::TouchPhase::Ended, 60.0, 380.0, 0.14);
        rt.frame(2.0 / 60.0);
        assert!(
            rt.state.zoom_pan.scale() > after_pinch_in,
            "pinch-out over lateral zone must zoom back in natively"
        );
    }

    #[test]
    fn fit_modes_produce_distinct_scales_on_portrait_page() {
        use crate::views::reader::fit_mode_view;
        use rune_kit::zoom_pan::ZoomPanView;

        let content = [800.0, 1200.0];
        let pane = [1200.0, 800.0];

        assert_eq!(fit_mode_view(FitMode::FitPage, content, pane), ZoomPanView::Fit);
        assert_eq!(
            fit_mode_view(FitMode::FitWidth, content, pane),
            ZoomPanView::Held {
                scale: 1200.0 / 800.0,
                pan: [0.0, 0.0],
            }
        );
        assert_eq!(
            fit_mode_view(FitMode::FitHeight, content, pane),
            ZoomPanView::Held {
                scale: 800.0 / 1200.0,
                pan: [0.0, 0.0],
            }
        );
        assert_eq!(
            fit_mode_view(FitMode::Original, content, pane),
            ZoomPanView::Held {
                scale: 1.0,
                pan: [0.0, 0.0],
            }
        );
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

        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Text("d".into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.double_spread);

        // Switch to Vim mode: `m` + `a` sets mark 'a'
        rt.state.input_mode = InputMode::Vim;
        rt.key(KeyEvent {
            key: Key::Text("m".into()),
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.bookmarks.is_empty());
        assert!(rt.state.toast_msg.as_deref().is_some_and(|m| m.contains("Mark 'a'")));

        // Standard `b` toggles bookmark; `12` + `G` jumps via Vim count
        rt.state.input_mode = InputMode::Standard;
        rt.key(KeyEvent {
            key: Key::Text("b".into()),
            mods: Mods::default(),
        });
        rt.frame(2.0 / 60.0);
        assert!(rt.state.bookmarks.contains(&2));
    }

    #[test]
    fn phase3_bookmarks_drawer_incognito_and_vim_commands_work() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.reading = true;
        rt.state.input_mode = InputMode::Vim;
        if let Ok(mut out) = rt.state.out.lock() {
            out.active_path = Some(PathBuf::from("/comics/test.cbz"));
            out.page_count = 20;
            out.current_page = 0;
        }

        // Toggle Incognito -> turning page must not persist into progress_meta
        rt.state.toggle_incognito();
        assert!(rt.state.incognito);
        rt.state.turn_page(true);
        assert!(rt.state.progress_meta.is_empty());

        // Vim ex-command `:double` enables double spread
        rt.frame(0.0);
        rt.key(KeyEvent { key: Key::Text(":".into()), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.vim.command_open);
        for ch in ["d", "o", "u", "b", "l", "e"] {
            rt.key(KeyEvent { key: Key::Text(ch.into()), mods: Mods::default() });
        }
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        rt.frame(2.0 / 60.0);
        assert!(!rt.state.vim.command_open);
        assert!(rt.state.double_spread);

        // Bookmarks drawer renders cleanly
        rt.state.bookmarks.insert(4);
        rt.state.bookmarks_drawer_open = true;
        rt.frame(0.0);
    }

    #[test]
    fn empty_archive_hud_help_and_reset_settings_work_headlessly() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(State::default(), view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.reading = true;
        if let Ok(mut out) = rt.state.out.lock() {
            out.active_path = Some(PathBuf::from("/comics/empty.cbz"));
            out.archive_loaded = true;
            out.page_count = 0;
        }
        rt.frame(0.0);
        assert!(rt.presented("reader-empty-state").is_some());

        // HUD info key `i` populates toast with 0 / 0
        rt.key(KeyEvent {
            key: Key::Text("i".into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state
                .toast_msg
                .as_deref()
                .is_some_and(|m| m.contains("0 / 0"))
        );

        // Help modal opens on `?` and closes on `Esc`
        rt.key(KeyEvent {
            key: Key::Text("?".into()),
            mods: Mods::default(),
        });
        rt.frame(2.0 / 60.0);
        assert!(rt.state.help_open);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(3.0 / 60.0);
        assert!(!rt.state.help_open);

        // Backdrop + reset settings confirm modal render cleanly
        rt.state.reader_backdrop = ReaderBackdrop::Sepia;
        rt.state.builtin_theme = "tokyo-night".into();
        assert!(!rt.state.settings_are_default());
        rt.state.confirm_action = Some(ConfirmAction::ResetSettings);
        rt.frame(4.0 / 60.0);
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
        let mut rt = Runtime::new(State::default(), view, (1280.0, 860.0), env);
        rt.on_key = Some(on_key);
        rt.state.settings_open = true;
        rt.state.library_folders.push(PathBuf::from("/comics"));
        for (i, tab) in SettingsTab::ALL.into_iter().enumerate() {
            rt.state.settings_tab = tab;
            rt.frame(i as f64 / 60.0);
        }

        // Toggle settings sidebar collapse and expand via Cmd/Ctrl+\
        assert!(rt.state.settings_sidebar.is_open());
        rt.key(KeyEvent {
            key: Key::Command('\\'),
            mods: Mods::default(),
        });
        rt.frame(5.0 / 60.0);
        assert!(!rt.state.settings_sidebar.is_open());
        assert!(rt.state.shell.sidebar.is_open());

        rt.key(KeyEvent {
            key: Key::Command('\\'),
            mods: Mods::default(),
        });
        rt.frame(6.0 / 60.0);
        assert!(rt.state.settings_sidebar.is_open());

        // Render all tabs in Light Mode as well
        rt.state.theme_mode = ThemeMode::Light;
        rt.state.card_rounding = CardRounding::Rounded;
        rt.state.input_mode = InputMode::Vim;
        for (i, tab) in SettingsTab::ALL.into_iter().enumerate() {
            rt.state.settings_tab = tab;
            rt.frame((i + 7) as f64 / 60.0);
        }

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(12.0 / 60.0);
        assert!(!rt.state.settings_open);

        // Single-key shortcuts are guarded while Settings is open.
        rt.state.settings_open = true;
        rt.state.double_spread = false;
        rt.key(KeyEvent {
            key: Key::Text("d".into()),
            mods: Mods::default(),
        });
        assert!(!rt.state.double_spread);
        rt.state.settings_open = false;

        // remember_zoom queues pending_zoom_restore on open_cbz and close_reader closes drawer.
        rt.state.remember_zoom = true;
        rt.state.zoom_level = 1.75;
        rt.state.bookmarks_drawer_open = true;
        rt.state.open_cbz(PathBuf::from("/comics/zoom_test.cbz"));
        assert_eq!(rt.state.pending_zoom_restore, Some(1.75));
        rt.state.close_reader();
        assert!(!rt.state.bookmarks_drawer_open);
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

        rt.frame(0.0);
        let (canvas_rect, _) = rt
            .presented("reader-zoom-canvas")
            .expect("zoom canvas presented");
        assert!(
            canvas_rect[2] > 100.0 && canvas_rect[3] > 100.0,
            "canvas must fill pane: {canvas_rect:?}"
        );
        let (rect, _) = rt
            .presented("reader-page-left")
            .expect("page element presented");
        assert!(
            rect[2] > 0.0 && rect[3] > 0.0,
            "page must have non-zero size: {rect:?}"
        );

        let mut rt_cover = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt_cover.state.reading = true;
        rt_cover.state.double_spread = true;
        if let Ok(mut out) = rt_cover.state.out.lock()
            && let Ok(src) = rt.state.out.lock()
        {
            out.page_count = src.page_count;
            out.pages = src.pages.clone();
        }
        rt_cover.frame(0.0);
        assert!(rt_cover.presented("reader-page-left").is_some());
        assert!(rt_cover.presented("reader-page-right").is_none());

        let mut rt2 = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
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
        let (l_rect, _) = rt2
            .presented("reader-page-left")
            .expect("spread left presented");
        let (r_rect, _) = rt2
            .presented("reader-page-right")
            .expect("spread right presented");
        assert!(l_rect[2] > 0.0 && r_rect[2] > 0.0);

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

        let mut s_grid = make_state();
        s_grid.card_size = ruka_core::library::CardSize::ExtraLarge;
        let mut rt_grid = Runtime::new(s_grid, view, (1100.0, 760.0), env);
        rt_grid.frame(0.0);
        assert!(rt_grid.presented("library-card-0").is_some());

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

        let mut s_cont = make_state();
        s_cont.shell.select(NavSection::ContinueReading);
        let mut rt_cont = Runtime::new(s_cont, view, (1100.0, 760.0), env);
        rt_cont.frame(0.0);
        assert!(rt_cont.presented("continue-card-0").is_some());

        let mut s_prop = make_state();
        s_prop.properties_path = Some(PathBuf::from("/manga/ruka_01.cbz"));
        s_prop.toast_msg = Some("Cover cache cleared".into());
        let mut rt_prop = Runtime::new(s_prop, view, (1100.0, 760.0), env);
        rt_prop.frame(0.0);
    }

    #[test]
    fn webtoon_mode_does_not_loop_prefetch_or_drift_page() {
        let (tx, rx) = mpsc::channel::<ReaderCmd>();
        let mut st = State::default();
        st.reading = true;
        st.direction = ReadingDirection::VerticalScroll;
        st.reader_tx = Some(tx);
        if let Ok(mut out) = st.out.lock() {
            out.active_path = Some(PathBuf::from("/manga/webtoon.cbz"));
            out.page_count = 207;
            out.current_page = 0;
        }

        let mut rt = Runtime::new(
            st,
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.on_key = Some(on_key);
        for i in 0..10 {
            rt.frame(i as f64 / 60.0);
        }

        // Scroll viewport must fill the reader pane below the toolbar.
        let (rect, _) = rt
            .presented("reader-webtoon-scroll")
            .expect("webtoon scroll viewport presented");
        assert!(
            rect[2] >= 1090.0 && rect[3] >= 700.0,
            "webtoon viewport must fill reader area, got {rect:?}"
        );

        // Exactly ONE prefetch request for page 0 across 10 frames (no runaway loop!).
        let mut cmds = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let ReaderCmd::LoadWindow(idx) = cmd {
                cmds.push(idx);
            }
        }
        assert_eq!(cmds, vec![0], "webtoon must prefetch page 0 exactly once");
        assert_eq!(
            rt.state.out.lock().map(|o| o.current_page).unwrap_or(999),
            0,
            "webtoon must not drift current_page across overscanned rows"
        );

        // Two-finger pinch-out zooms in, pinch-in zooms back out natively in Webtoon mode.
        let initial_zoom = rt.state.webtoon_zoom;
        rt.touch(1, rune::TouchPhase::Started, 400.0, 380.0, 0.20);
        rt.touch(2, rune::TouchPhase::Started, 520.0, 380.0, 0.21);
        rt.touch(2, rune::TouchPhase::Moved, 700.0, 380.0, 0.22);
        rt.touch(2, rune::TouchPhase::Ended, 700.0, 380.0, 0.23);
        rt.touch(1, rune::TouchPhase::Ended, 400.0, 380.0, 0.24);
        rt.frame(11.0 / 60.0);
        let zoomed_in = rt.state.webtoon_zoom;
        assert!(
            zoomed_in > initial_zoom,
            "webtoon pinch-out must zoom in ({zoomed_in} vs {initial_zoom})"
        );

        rt.touch(1, rune::TouchPhase::Started, 400.0, 380.0, 0.30);
        rt.touch(2, rune::TouchPhase::Started, 700.0, 380.0, 0.31);
        rt.touch(2, rune::TouchPhase::Moved, 460.0, 380.0, 0.32);
        rt.touch(2, rune::TouchPhase::Ended, 460.0, 380.0, 0.33);
        rt.touch(1, rune::TouchPhase::Ended, 400.0, 380.0, 0.34);
        rt.frame(12.0 / 60.0);
        assert!(
            rt.state.webtoon_zoom < zoomed_in,
            "webtoon pinch-in must zoom out ({} vs {zoomed_in})",
            rt.state.webtoon_zoom
        );

        // HUD summary must reflect Webtoon mode and Webtoon zoom (not single-page ZoomPan).
        assert_eq!(
            rt.state.effective_zoom_pct(),
            (rt.state.webtoon_zoom * 100.0).round().max(1.0) as u32
        );
        assert!(rt.state.reader_info_summary().contains("Webtoon"));

        // Jumping to page 0 even when already at page 0 must still queue a scroll-to-top.
        rt.state.jump_to_page(0);
        assert_eq!(rt.state.pending_webtoon_scroll_page.get(), Some(0));
    }

    #[test]
    fn native_probe_raster_extracts_upright_dimensions() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        assert_eq!(workers::probe_upright_dims(PNG_1X1), Some((1, 1)));
        const JPEG_640X480: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x01, 0x01, 0x11,
            0x00,
        ];
        assert_eq!(workers::probe_upright_dims(JPEG_640X480), Some((640, 480)));
        assert_eq!(workers::probe_upright_dims(b"not an image"), None);
    }
}
