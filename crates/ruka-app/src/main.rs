#![forbid(unsafe_code)]

//! Ruka application entry point — slim composition root delegating to modular subsystems.

mod desktop;
mod dialogs;
mod keybindings;
mod state;
mod tracker_worker;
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
use ruka_ui::primitives::{
    action_icon_button, add_folder_dialog_options, apply_frost, apply_surface_material,
    frost_new_overlays, ghost_icon_button, import_cbz_dialog_options,
};
use ruka_ui::shell::{NavSection, RukaSidebarSection, build_shell, ruka_sidebar_row};
use ruka_ui::theme::ruka_kit;
use rune::{
    AppSpec, Cx, El, GpuBudget, ImageCache, Tx, Waker, WindowBackdrop, col, el, icon, row, text,
};
use rune_kit::shell::Toolbar;
use rune_kit::{Button, ButtonVariant, Select, SelectOption, Toast};

use crate::desktop::{install_desktop_entry, install_desktop_icon, parse_cli_args};
use crate::dialogs::{
    bookmarks_drawer_modal, confirm_modal, details_modal, help_modal, link_tracker_modal,
    lock_screen_overlay, properties_modal, series_dialog_modal, settings_modal, vim_command_bar,
};
use crate::keybindings::on_key;
use crate::state::{ImportCmd, ReaderCmd, State};
use crate::tracker_worker::{TrackerCmd, spawn_tracker_worker};
use crate::views::anilist::anilist_hub_view;
use crate::views::library::{continue_reading_view, library_view, render_library_overlays};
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
    s.tracker_bindings = persisted.tracker_bindings;
    s.tracker_queue = persisted.tracker_queue;
    if s.app_lock.is_some() {
        s.app_locked = true;
    }
    s.anilist_connected =
        ruka_core::tracker::load_tracker_token(ruka_core::tracker::TrackerProviderKind::AniList)
            .ok()
            .flatten()
            .is_some();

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
    let (tracker_tx, tracker_rx) = mpsc::channel::<TrackerCmd>();
    let out = s.out.clone();
    s.reader_tx = Some(reader_tx);
    s.tracker_tx = Some(tracker_tx);
    if !cover_paths.is_empty() {
        let _ = import_tx.send(ImportCmd::ImportFiles(cover_paths));
    }
    let _ = import_tx.send(ImportCmd::RefreshStats);
    let watcher_import_tx = import_tx.clone();
    s.import_tx = Some(import_tx);

    spawn_import_pool(import_rx, cache.clone(), out.clone(), waker.clone());
    spawn_reader_worker(
        reader_rx,
        cache.clone(),
        out.clone(),
        s.incognito_flag.clone(),
        waker.clone(),
    );
    let initial_meta_cache = s.hydrate_anilist_cache();
    spawn_tracker_worker(
        tracker_rx,
        cache,
        initial_meta_cache.clone(),
        out.clone(),
        waker.clone(),
    );
    if let Some(tx) = &s.tracker_tx {
        let _ = tx.send(TrackerCmd::HydrateCachedCovers);
    }
    if s.anilist_connected {
        let now = ruka_core::persistence::now_epoch_secs();
        let viewer_stale = initial_meta_cache
            .viewer
            .as_ref()
            .is_none_or(|e| e.is_stale(now));
        if viewer_stale {
            s.request_anilist_viewer();
        }
        if !s.tracker_queue.is_empty() {
            s.flush_tracker_queue();
        }
    }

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
    cx.press_cursor(rune::Cursor::Pointer);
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
    let touch_controls = cx.touch_controls();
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
                    && ck.touch_controls == touch_controls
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
                    touch_controls,
                    Some(s.active_builtin_theme()),
                    s.active_custom_theme(),
                );
                let mut dialog = built.clone();
                dialog.c.layer_01 = rune::Color::TRANSPARENT;
                let neutral = rune_kit::Kit::neutral(dark);
                let kits = crate::state::CachedKits {
                    main: Rc::new(built),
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
                    touch_controls,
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
    if s.app_locked {
        return lock_screen_overlay(s, k);
    }
    let mut overlays = Vec::new();
    let out = s.out.lock().ok();
    let title = if s.reading {
        out.as_ref()
            .and_then(|o| o.title.as_deref())
            .unwrap_or("Ruka")
    } else {
        match s.shell.active {
            NavSection::ContinueReading => "Continue Reading",
            NavSection::Library => "Library",
            NavSection::AniList => "AniList",
        }
    };

    let dir_icon = match s.direction {
        ReadingDirection::RightToLeft => &icons::DIR_RTL,
        ReadingDirection::LeftToRight => &icons::DIR_LTR,
        ReadingDirection::VerticalScroll => &icons::VERTICAL_SCROLL,
    };
    let dir_btn = ghost_icon_button(dir_icon)
        .help(s.direction.label())
        .on_press(|s: &mut State| s.set_direction(s.direction.next()))
        .build(k);

    let back_btn = action_icon_button(&icons::CHEVRON_LEFT, Action::ExitOrClose, s.input_mode)
        .help("Back to Library")
        .on_press(|st: &mut State| st.close_reader())
        .build(k);

    let is_full_screen = cx.is_full_screen();
    let mut toolbar = Toolbar::new().title(title);
    if s.reading {
        let has_pages = out
            .as_ref()
            .is_some_and(|o| o.error.is_none() && o.page_count > 0);
        let is_webtoon = s.direction == ReadingDirection::VerticalScroll;

        let fs_icon = if is_full_screen {
            &icons::FULLSCREEN_EXIT
        } else {
            &icons::FULLSCREEN
        };
        let fs_btn = action_icon_button(fs_icon, Action::ToggleFullscreen, s.input_mode)
            .pressed(is_full_screen)
            .on_press(|_: &mut State, tx: &mut Tx| tx.toggle_full_screen())
            .build(k);

        toolbar = toolbar.leading(back_btn);
        if has_pages
            && let Some(o) = out.as_ref()
        {
            toolbar = toolbar.leading(
                text(format!("{} / {}", o.current_page + 1, o.page_count))
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            );
        }
        // Keep the reader toolbar minimal and uniform across all window widths.
        // Secondary actions (Bookmarks Drawer, Incognito, Reader Info) remain available via
        // keyboard shortcuts and the reader context menu.
        if s.incognito {
            toolbar = toolbar.trailing(
                row()
                    .px(8.0)
                    .py(3.0)
                    .gap(5.0)
                    .center_y()
                    .radius(999.0)
                    .fill(k.c.layer_02)
                    .border(1.0, k.c.border_base)
                    .child(icon(&icons::EYE_OFF, 12.0).color(k.c.text_muted))
                    .child(text("Incognito").font(k.ty.caption()).color(k.c.text_muted)),
            );
        }
        if has_pages {
            let zoom_pct = s.effective_zoom_pct();
            let mode_select = if is_webtoon {
                let mut pad_options = vec![
                    SelectOption::new("pad-0", "0 px"),
                    SelectOption::new("pad-40", "40 px"),
                    SelectOption::new("pad-80", "80 px"),
                    SelectOption::new("pad-140", "140 px"),
                ];
                let current_pad_id = if (s.webtoon_zoom - 1.0).abs() > 0.01 {
                    pad_options.insert(0, SelectOption::new("reset-zoom", format!("{zoom_pct}%")));
                    "reset-zoom"
                } else {
                    match s.webtoon_padding.round() as i32 {
                        40 => "pad-40",
                        80 => "pad-80",
                        140 => "pad-140",
                        _ => "pad-0",
                    }
                };
                Select::options("reader-webtoon-pad-select", pad_options)
                    .icon(&icons::PADDING_X)
                    .label("Side Padding")
                    .current(Some(current_pad_id))
                    .open_state(&s.fit_select, |st: &mut State| &mut st.fit_select)
                    .on_choose(|st: &mut State, id, _| match id {
                        "reset-zoom" => {
                            st.webtoon_zoom = 1.0;
                            st.show_toast("Zoom: 100%");
                            st.schedule_save();
                        }
                        "pad-40" | "pad-80" | "pad-140" | "pad-0" => {
                            let val = match id {
                                "pad-40" => 40.0,
                                "pad-80" => 80.0,
                                "pad-140" => 140.0,
                                _ => 0.0,
                            };
                            st.webtoon_padding = val;
                            st.show_toast(format!("Side Padding: {} px", val as i32));
                            st.schedule_save();
                        }
                        _ => {}
                    })
                    .build(k, &mut overlays)
            } else {
                let mut fit_options: Vec<SelectOption> = FitMode::ALL
                    .into_iter()
                    .map(|m| SelectOption::new(m.id(), m.label()))
                    .collect();
                let current_fit_id = if !s.zoom_pan.fitted() {
                    fit_options.insert(0, SelectOption::new("custom-zoom", format!("{zoom_pct}%")));
                    "custom-zoom"
                } else {
                    s.fit.id()
                };
                Select::options("reader-fit-select", fit_options)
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
                    .build(k, &mut overlays)
            };

            let layout_btn = if is_webtoon {
                let gapless_icon = if s.webtoon_gapless {
                    &icons::STRIP_GAPLESS
                } else {
                    &icons::STRIP_SPACED
                };
                ghost_icon_button(gapless_icon)
                    .help(if s.webtoon_gapless {
                        "Gapless Strip: On"
                    } else {
                        "Gapless Strip: Off"
                    })
                    .pressed(s.webtoon_gapless)
                    .on_press(|st: &mut State| st.toggle_webtoon_gapless())
                    .build(k)
            } else {
                let spread_icon = if s.double_spread {
                    &icons::SPREAD
                } else {
                    &icons::SINGLE_PAGE
                };
                action_icon_button(spread_icon, Action::ToggleDoubleSpread, s.input_mode)
                    .pressed(s.double_spread)
                    .on_press(|st: &mut State| st.toggle_double_spread())
                    .build(k)
            };

            let bookmarked = out
                .as_ref()
                .is_some_and(|o| s.bookmarks.contains(&o.current_page));
            let bm_icon = if bookmarked {
                &icons::BOOKMARK_FILLED
            } else {
                &icons::BOOKMARK
            };
            let bm_btn = action_icon_button(bm_icon, Action::ToggleBookmark, s.input_mode)
                .pressed(bookmarked)
                .on_press(|st: &mut State| st.toggle_bookmark())
                .build(k);

            toolbar = toolbar
                .trailing(mode_select)
                .trailing(dir_btn)
                .trailing(layout_btn)
                .trailing(bm_btn);
        }
        toolbar = toolbar.trailing(fs_btn);
    }
    let chrome = cx.chrome_insets();
    let mut toolbar = toolbar;
    if !s.reading && chrome.trailing > 0.0 {
        toolbar = toolbar.trailing(el().w(chrome.trailing).h(1.0));
    }

    let pane_w = if s.reading || !s.shell.sidebar.is_open() || s.shell.is_compact() {
        vw.max(320.0)
    } else {
        (vw - s.shell.sidebar.width()).max(320.0)
    };
    let pane_size = [pane_w, (vh - 48.0).max(240.0)];

    let main = if s.reading {
        reader_view(s, out.as_deref(), pane_size, k, &mut overlays)
    } else {
        match s.shell.active {
            NavSection::ContinueReading => continue_reading_view(s, out.as_deref(), pane_w, &kits.main),
            NavSection::Library => library_view(s, out.as_deref(), pane_w, &kits.main),
            NavSection::AniList => anilist_hub_view(s, out.as_deref(), pane_w, &kits.main),
        }
    };

    // Settings uses its own opaque, clipped SplitView dialog surface; skip full-screen
    // wrapper backdrop blur on dialogs so Light Mode never clips or bleeds through.
    settings_modal(s, out.as_deref(), [vw, vh], reduced_motion, &kits, &mut overlays);
    help_modal(s, k, &mut overlays);
    bookmarks_drawer_modal(s, k, cx, &mut overlays);
    series_dialog_modal(s, k, &mut overlays);
    details_modal(s, out.as_deref(), k, &mut overlays);
    properties_modal(s, out.as_deref(), k, &mut overlays);
    link_tracker_modal(s, out.as_deref(), [vw, vh], &kits, &mut overlays);
    confirm_modal(s, k, &mut overlays);
    render_library_overlays(s, out.as_deref(), k, &mut overlays);
    let modal_start = overlays.len();
    vim_command_bar(s, k, &mut overlays);
    frost_new_overlays(&mut overlays, modal_start, k);

    // Floating bottom-right notification stack: each rounded card owns its own frosted glass
    // surface so backdrop blur never bleeds across an invisible full-screen wrapper.
    if s.active_sync_prompt.is_some() || s.toast_msg.is_some() {
        let mut stack = col().gap(10.0).items_end();
        if let Some(prompt) = s.active_sync_prompt.as_ref() {
            let unit_short = match prompt.update.sync_unit {
                ruka_core::tracker::SyncUnit::Volume => "Vol.",
                ruka_core::tracker::SyncUnit::Chapter => "Ch.",
            };
            let completed_suffix = if prompt.update.status
                == ruka_core::tracker::TrackerMediaStatus::Completed
            {
                " · Completed"
            } else {
                ""
            };
            let subtitle = format!("{unit_short} {}{completed_suffix}", prompt.update.progress);
            let sync_prompt = prompt.clone();
            let progress = if s.sync_prompt_paused {
                (s.sync_prompt_remaining.as_secs_f32() / 12.0).clamp(0.0, 1.0)
            } else {
                s.sync_prompt_until
                    .map(|u| {
                        (u.saturating_duration_since(Instant::now()).as_secs_f32() / 12.0)
                            .clamp(0.0, 1.0)
                    })
                    .unwrap_or(1.0)
            };

            let avatar_img = out.as_deref().and_then(|o| o.anilist_avatar.as_ref());
            let avatar_circle = el()
                .size(38.0, 38.0)
                .radius(19.0)
                .continuous_corners()
                .clip_rounded(19.0)
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_muted)
                .child(match avatar_img {
                    Some(img) => ruka_ui::image_pipeline::cover_el(img),
                    None => el()
                        .w_full()
                        .h_full()
                        .center()
                        .child(icon(&icons::ANILIST_BADGE, 22.0)),
                });
            // Tiny AniList badge tucked onto the avatar corner when a profile photo is present.
            let avatar_stack = el()
                .size(38.0, 38.0)
                .shrink()
                .child(avatar_circle)
                .child(
                    el()
                        .pin(None, Some(-2.0), Some(-2.0), None)
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .border(1.0, k.c.surface_float)
                        .center()
                        .child(icon(&icons::ANILIST_BADGE, 16.0)),
                );

            let close_btn = ghost_icon_button(&icons::CLOSE)
                .control_size(rune_kit::ControlSize::Regular)
                .help("Dismiss")
                .on_press(|st: &mut State| st.dismiss_sync_prompt())
                .build(k);

            let skip_btn = Button::new("Skip")
                .variant(ButtonVariant::Ghost)
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(|st: &mut State| st.dismiss_sync_prompt())
                .build(k);

            let sync_btn = Button::new("Sync")
                .icon(&icons::CHECK)
                .variant(ButtonVariant::Submit)
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(move |st: &mut State| {
                    st.dismiss_sync_prompt();
                    st.queue_and_flush_tracker_update(sync_prompt.update.clone());
                    st.show_toast(format!(
                        "Syncing \"{}\" to AniList…",
                        sync_prompt.series_name
                    ));
                })
                .build(k);

            let header_row = row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(avatar_stack)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(&prompt.series_name)
                                .font(k.ty.body_medium)
                                .color(k.c.text_base),
                        )
                        .child(
                            row()
                                .gap(5.0)
                                .center_y()
                                .child(
                                    text("AniList")
                                        .font(k.ty.caption())
                                        .color(k.c.text_muted),
                                )
                                .child(
                                    text("·")
                                        .font(k.ty.caption())
                                        .color(k.c.text_muted),
                                )
                                .child(
                                    text(subtitle)
                                        .font(k.ty.caption())
                                        .color(k.c.text_muted),
                                ),
                        ),
                )
                .child(close_btn);

            let actions_row = row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .center_y()
                .child(skip_btn)
                .child(sync_btn);

            let card_body = col()
                .w_full()
                .px(14.0)
                .pt(14.0)
                .pb(12.0)
                .gap(12.0)
                .child(header_row)
                .child(actions_row);

            let card_w = (vw - 32.0).clamp(240.0, 320.0);
            let countdown_bar = el()
                .w_full()
                .h(2.0)
                .fill(k.c.border_muted)
                .child(
                    el()
                        .w(card_w * progress)
                        .h_full()
                        .fill(k.c.bg_accent),
                );

            let card = col()
                .key("ruka-sync-toast")
                .w(card_w)
                .radius(k.radius.lg)
                .continuous_corners()
                .clip_rounded(k.radius.lg)
                .fill(k.c.surface_float)
                .border(1.0, k.c.border_base)
                .on_hover_change(|st: &mut State, hovered, _tx| {
                    st.set_sync_prompt_paused(hovered);
                })
                .on_focus_within_change(|st: &mut State, focused, _tx| {
                    st.set_sync_prompt_paused(focused);
                })
                .child(card_body)
                .child(countdown_bar);
            let card = k.elevate(apply_frost(card, k), &k.elevation.overlay);
            stack = stack.child(card);
        }
        if let Some(msg) = s.toast_msg.as_deref() {
            let toast = Toast::new("ruka-toast", msg)
                .on_close(|st: &mut State| st.toast_msg = None)
                .build(k);
            stack = stack.child(apply_frost(toast, k));
        }
        overlays.push(
            el()
                .pin(None, Some(20.0), Some(20.0), None)
                .child(stack),
        );
    }

    let root_view = if s.reading {
        let toolbar_el = if k.metrics.popup_backdrop.is_some() {
            toolbar.material(rune::SystemMaterial::Popover).build(k)
        } else {
            toolbar.build(k)
        };
        let mut header = el().w_full().window_drag().child(toolbar_el);
        if chrome.leading > 0.0 {
            header = header.pl(chrome.leading);
        }
        if chrome.trailing > 0.0 {
            header = header.pr(chrome.trailing);
        }
        // Opt-in top bar auto-hide (OFF by default). Keep visible while hovered or when
        // the Zoom & Fit popover (`fit_select`) is open; mark `.inert()` when hidden so
        // clicks near the top edge pass straight through to the reader canvas.
        let reader_root = if s.auto_hide_toolbar {
            let show_bar = s.toolbar_hovered || s.fit_select.is_open();
            let bar_shell = row()
                .key("reader-toolbar-header")
                .w_full()
                .fill(k.c.surface_float)
                .child(header)
                .group_opacity(if show_bar { 1.0 } else { 0.0 }, 1.0)
                .token_motion(k.motion.overlay);
            let bar_shell = if show_bar {
                bar_shell
            } else {
                bar_shell.inert()
            };
            let zone = col()
                .key("reader-toolbar-zone")
                .hover_group()
                .on_hover_change(|st: &mut State, hovered, _tx| st.toolbar_hovered = hovered)
                .w_full()
                .h(52.0)
                .justify_start()
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .child(bar_shell);
            overlays.insert(0, zone);
            el().w_full().h_full().child(main)
        } else {
            col()
                .w_full()
                .h_full()
                .child(header)
                .child(el().w_full().grow(1.0).min_h(0.0).child(main))
        };
        apply_surface_material(reader_root, k, rune::SystemMaterial::Sidebar)
    } else {
        let sidebar_footer = if s.anilist_connected {
            out.as_deref()
                .and_then(|o| o.anilist_viewer.as_ref().map(|v| (v, o.anilist_avatar.as_ref())))
                .map(|(viewer, avatar)| {
                    let avatar_el = el()
                        .size(28.0, 28.0)
                        .shrink()
                        .radius(14.0)
                        .continuous_corners()
                        .clip_rounded(14.0)
                        .fill(k.c.layer_02)
                        .border(1.0, k.c.border_muted)
                        .child(match avatar {
                            Some(img) => ruka_ui::image_pipeline::cover_el(img),
                            None => el()
                                .w_full()
                                .h_full()
                                .center()
                                .child(icon(&icons::ANILIST_BADGE, 18.0)),
                        });
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .cursor(rune::Cursor::Pointer)
                        .on_press(|app: &mut State| {
                            app.settings_open = true;
                            app.settings_tab = crate::state::SettingsTab::Trackers;
                        })
                        .child(avatar_el)
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(&viewer.name)
                                        .font(k.ty.small_medium)
                                        .color(k.c.text_base),
                                )
                                .child(
                                    text(format!("AniList #{}", viewer.id))
                                        .font(k.ty.caption())
                                        .color(k.c.text_muted),
                                ),
                        )
                })
        } else {
            None
        };
        // Cached O(1) sidebar counts keyed by `(lib_version, progress_version)` so idle frames
        // and animations never scan `library.entries()`.
        let (total_books, reading_books, unread_books, completed_books) =
            out.as_deref().map_or((0usize, 0usize, 0usize, 0usize), |o| {
                let lv = o.library.version();
                let pv = s.progress_version;
                let mut cache = s.query_cache.borrow_mut();
                if cache.counts_lib_version == lv && cache.counts_progress_version == pv {
                    return cache.counts;
                }
                let mut total = 0usize;
                let mut reading = 0usize;
                let mut unread = 0usize;
                let mut completed = 0usize;
                for e in o.library.entries() {
                    total += 1;
                    if e.page_count > 0 && e.last_page + 1 >= e.page_count {
                        completed += 1;
                    } else if e.last_page > 0 {
                        reading += 1;
                    } else {
                        unread += 1;
                    }
                }
                let next = (total, reading, unread, completed);
                cache.counts_lib_version = lv;
                cache.counts_progress_version = pv;
                cache.counts = next;
                next
            });

        let library_active = s.shell.active == NavSection::Library;
        let filter_row = |label: &str,
                          glyph: &'static rune::Icon,
                          count: usize,
                          target_filter: ruka_core::library::LibraryFilter| {
            let mut r = ruka_sidebar_row(label, k)
                .icon(glyph)
                .selected(library_active && s.selected_series.is_none() && s.library_filter == target_filter)
                .on_select(move |app: &mut State, _tx| {
                    app.selected_series = None;
                    app.clear_selection();
                    app.library_filter = target_filter;
                    app.shell.select(NavSection::Library);
                    app.query_cache.borrow_mut().series_lib_version = u64::MAX;
                    app.schedule_save();
                });
            if count > 0 {
                r = r.detail(count.to_string());
            }
            r.build(k)
        };

        let mut continue_row = ruka_sidebar_row("Continue Reading", k)
            .icon(&icons::CLOCK)
            .selected(s.shell.active == NavSection::ContinueReading)
            .on_select(|app: &mut State, _tx| {
                app.clear_selection();
                app.shell.select(NavSection::ContinueReading);
            });
        if reading_books > 0 {
            continue_row = continue_row.detail(reading_books.to_string());
        }

        let library_section = RukaSidebarSection::new("Library")
            .row(continue_row.build(k))
            .row(filter_row(
                "All Manga",
                &icons::LIBRARY,
                total_books,
                ruka_core::library::LibraryFilter::All,
            ))
            .row(filter_row(
                "Reading",
                &icons::READER,
                reading_books,
                ruka_core::library::LibraryFilter::Reading,
            ))
            .row(filter_row(
                "Unread",
                &icons::CIRCLE,
                unread_books,
                ruka_core::library::LibraryFilter::Unread,
            ))
            .row(filter_row(
                "Completed",
                &icons::CIRCLE_CHECK,
                completed_books,
                ruka_core::library::LibraryFilter::Completed,
            ));

        let tracked_count = s.tracker_bindings.len();
        let queued_count = s.tracker_queue.len();
        let anilist_active = s.shell.active == NavSection::AniList;
        let mut anilist_section = RukaSidebarSection::new("AniList");
        if s.anilist_connected {
            let (manga_reading, manga_planning, manga_completed) = out.as_deref().map_or((0usize, 0usize, 0usize), |o| {
                o.anilist_manga_list.iter().fold((0, 0, 0), |(r, p, c), it| match it.list_status {
                    Some(ruka_core::tracker::AniListListStatus::Current) => (r + 1, p, c),
                    Some(ruka_core::tracker::AniListListStatus::Planning) => (r, p + 1, c),
                    Some(ruka_core::tracker::AniListListStatus::Completed) => (r, p, c + 1),
                    _ => (r, p, c),
                })
            });
            let manga_status_row = |label: &str,
                                    glyph: &'static rune::Icon,
                                    count: usize,
                                    status: ruka_core::tracker::AniListListStatus| {
                let mut r = ruka_sidebar_row(label, k)
                    .icon(glyph)
                    .selected(
                        anilist_active
                            && s.anilist_tab == crate::state::AniListHubTab::MyList
                            && s.anilist_media_kind == ruka_core::tracker::AniListMediaKind::Manga
                            && s.anilist_status_filter == Some(status),
                    )
                    .on_select(move |app: &mut State, _tx| {
                        app.clear_selection();
                        app.anilist_tab = crate::state::AniListHubTab::MyList;
                        app.anilist_media_kind = ruka_core::tracker::AniListMediaKind::Manga;
                        app.anilist_status_filter = Some(status);
                        app.anilist_selected_item = None;
                        app.shell.select(NavSection::AniList);
                        app.request_anilist_hub();
                    });
                if count > 0 {
                    r = r.detail(count.to_string());
                }
                r.build(k)
            };
            anilist_section = anilist_section
                .row(
                    ruka_sidebar_row("My Lists", k)
                        .icon(&icons::ANILIST)
                        .selected(
                            anilist_active
                                && s.anilist_tab == crate::state::AniListHubTab::MyList
                                && s.anilist_status_filter.is_none(),
                        )
                        .on_select(|app: &mut State, _tx| {
                            app.clear_selection();
                            app.anilist_tab = crate::state::AniListHubTab::MyList;
                            app.anilist_status_filter = None;
                            app.anilist_selected_item = None;
                            app.shell.select(NavSection::AniList);
                            app.request_anilist_hub();
                        })
                        .build(k),
                )
                .row(manga_status_row(
                    "Currently Reading",
                    &icons::READER,
                    manga_reading,
                    ruka_core::tracker::AniListListStatus::Current,
                ))
                .row(manga_status_row(
                    "Planning",
                    &icons::CLOCK,
                    manga_planning,
                    ruka_core::tracker::AniListListStatus::Planning,
                ))
                .row(manga_status_row(
                    "Completed",
                    &icons::CIRCLE_CHECK,
                    manga_completed,
                    ruka_core::tracker::AniListListStatus::Completed,
                ))
                .row(
                    ruka_sidebar_row("Discover", k)
                        .icon(&icons::SEARCH)
                        .selected(anilist_active && s.anilist_tab == crate::state::AniListHubTab::Discover)
                        .on_select(|app: &mut State, _tx| {
                            app.clear_selection();
                            app.anilist_tab = crate::state::AniListHubTab::Discover;
                            app.anilist_selected_item = None;
                            app.shell.select(NavSection::AniList);
                            if !app.anilist_browse_requested_kinds.contains(&app.anilist_media_kind) {
                                app.request_anilist_browse();
                            }
                        })
                        .build(k),
                );
            let mut tracked_row = ruka_sidebar_row("Tracked Series", k)
                .icon(&icons::LINK)
                .selected(
                    s.settings_open && s.settings_tab == crate::state::SettingsTab::Trackers,
                )
                .on_select(|app: &mut State, _tx| {
                    if app.shell.is_compact() {
                        app.shell.sidebar.set_open(false);
                    }
                    app.settings_open = true;
                    app.settings_tab = crate::state::SettingsTab::Trackers;
                });
            if tracked_count > 0 {
                tracked_row = tracked_row.detail(tracked_count.to_string());
            }
            anilist_section = anilist_section.row(tracked_row.build(k));

            let auth_expired = out.as_deref().is_some_and(|o| o.tracker_auth_expired);
            let sync_icon = if auth_expired {
                &icons::WARNING
            } else if queued_count > 0 {
                &icons::CLOUD_UPLOAD
            } else {
                &icons::CIRCLE_CHECK
            };
            let mut sync_row = ruka_sidebar_row("Sync Queue", k)
                .icon(sync_icon)
                .on_select(|app: &mut State, _tx| {
                    if app.tracker_queue.is_empty() {
                        app.show_toast("AniList is up to date");
                    } else {
                        app.flush_tracker_queue();
                        app.show_toast("Syncing queued updates to AniList…");
                    }
                });
            if auth_expired {
                sync_row = sync_row.detail("Reconnect");
            } else if queued_count > 0 {
                sync_row = sync_row.badge(queued_count.to_string());
            } else {
                sync_row = sync_row.detail("Up to date");
            }
            anilist_section = anilist_section.row(sync_row.build(k));
        } else {
            anilist_section = anilist_section.row(
                ruka_sidebar_row("Connect AniList", k)
                    .icon(&icons::ANILIST)
                    .on_select(|app: &mut State, _tx| {
                        if app.shell.is_compact() {
                            app.shell.sidebar.set_open(false);
                        }
                        app.settings_open = true;
                        app.settings_tab = crate::state::SettingsTab::Trackers;
                    })
                    .build(k),
            );
        }

        // Scrollable top sections: Library -> Series (quick jump from query_cache) -> AniList.
        let mut sections = vec![library_section];
        {
            let qc = s.query_cache.borrow();
            let mut series_items: Vec<(String, u32, usize, bool)> = qc
                .series_groups
                .iter()
                .map(|g| {
                    let tracked = s.lookup_tracker_binding(&g.name).is_some();
                    let pct = if g.total_pages > 0 {
                        ((g.read_pages as f32 / g.total_pages as f32) * 100.0)
                            .round()
                            .min(100.0) as u32
                    } else {
                        0
                    };
                    (g.name.clone(), pct, g.entry_indices.len(), tracked)
                })
                .collect();
            series_items.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
            series_items.truncate(6);
            if !series_items.is_empty() {
                let mut series_section = RukaSidebarSection::new("Series");
                for (name, pct, vol_count, tracked) in series_items {
                    let target = name.clone();
                    let selected = library_active
                        && s.selected_series
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&name));
                    let row_icon = if tracked {
                        &icons::ANILIST
                    } else {
                        &icons::LIBRARY
                    };
                    let detail = if pct > 0 {
                        format!("{pct}%")
                    } else {
                        format!("{vol_count}v")
                    };
                    let r = ruka_sidebar_row(name, k)
                        .icon(row_icon)
                        .selected(selected)
                        .detail(detail)
                        .on_select(move |app: &mut State, _tx| {
                            app.open_series(target.clone());
                        });
                    series_section = series_section.row(r.build(k));
                }
                sections.push(series_section);
            }
        }
        sections.push(anilist_section);

        // Pinned bottom sections: Actions and Settings always sit cleanly at the bottom
        // above the account chip so nothing ever appears confusingly below Settings.
        let actions_section = RukaSidebarSection::new("Actions")
            .row(
                ruka_sidebar_row("Incognito", k)
                    .icon(if s.incognito {
                        &icons::EYE_OFF
                    } else {
                        &icons::EYE
                    })
                    .selected(s.incognito)
                    .detail(if s.incognito { "On" } else { "Off" })
                    .on_select(|app: &mut State, _tx| {
                        app.toggle_incognito();
                    })
                    .build(k),
            )
            .row(
                ruka_sidebar_row("Import CBZ…", k)
                    .icon(&icons::PLUS)
                    .on_select(|_app: &mut State, tx: &mut Tx| {
                        tx.open_files(import_cbz_dialog_options(), |st: &mut State, res, _| {
                            if let Ok(Some(paths)) = res {
                                st.import_files(paths);
                            }
                        });
                    })
                    .build(k),
            )
            .row(
                ruka_sidebar_row("Add Folder…", k)
                    .icon(&icons::FOLDER_OPEN)
                    .on_select(|_app: &mut State, tx: &mut Tx| {
                        tx.open_folder(add_folder_dialog_options(), |st: &mut State, res, _| {
                            if let Ok(Some(path)) = res {
                                st.scan_folder(path);
                            }
                        });
                    })
                    .build(k),
            )
            .row(
                ruka_sidebar_row("Shortcuts", k)
                    .icon(&icons::KEYBOARD)
                    .selected(s.help_open)
                    .on_select(|app: &mut State, _tx| {
                        if app.shell.is_compact() {
                            app.shell.sidebar.set_open(false);
                        }
                        app.help_open = true;
                    })
                    .build(k),
            )
            .row(
                ruka_sidebar_row("Settings", k)
                    .icon(&icons::SETTINGS)
                    .selected(s.settings_open)
                    .on_select(|app: &mut State, _tx| {
                        if app.shell.is_compact() {
                            app.shell.sidebar.set_open(false);
                        }
                        app.settings_open = true;
                    })
                    .build(k),
            );
        sections.push(actions_section);

        build_shell(
            &s.shell,
            |app: &mut State| &mut app.shell,
            sections,
            vec![],
            reduced_motion,
            toolbar,
            chrome.leading,
            sidebar_footer,
            main,
            k,
        )
    };

    let is_busy = out
        .as_deref()
        .is_some_and(|o| o.import_in_flight > 0 || o.tracker_search_busy);
    let mut app_root = el()
        .w_full()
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
        .children(overlays);
    if is_busy {
        app_root = app_root.cursor(rune::Cursor::Progress);
    }
    app_root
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

    let (synced_queue, sync_toast, auth_expired, oauth_url, oauth_connected) = s
        .out
        .lock()
        .ok()
        .map(|mut g| {
            let expired = std::mem::take(&mut g.tracker_auth_expired);
            (
                g.tracker_synced_queue.take(),
                g.tracker_sync_toast.take(),
                expired,
                g.tracker_oauth_url.take(),
                g.tracker_oauth_connected.take(),
            )
        })
        .unwrap_or((None, None, false, None, None));
    if let Some(remaining) = synced_queue {
        if remaining != s.tracker_queue {
            s.tracker_queue = remaining;
            s.schedule_save();
        }
        changed = true;
    }
    if auth_expired {
        s.anilist_connected = false;
        s.show_toast("AniList login expired — reconnect in Settings");
        changed = true;
    } else if let Some(msg) = sync_toast {
        s.show_toast(msg);
        changed = true;
    }
    if let Some(url) = oauth_url {
        let _ = tx.open_url_redacted(&url);
        s.show_toast("Opening browser to authorize AniList…");
        changed = true;
    }
    if let Some(provider) = oauth_connected {
        match provider {
            ruka_core::tracker::TrackerProviderKind::AniList => s.anilist_connected = true,
        }
        s.show_toast(format!("Connected to {}!", provider.label()));
        s.request_anilist_viewer();
        s.flush_tracker_queue();
        changed = true;
    }

    let vw = f32::from_bits(s.last_viewport_width.load(Ordering::Relaxed));
    if vw > 0.0 && (vw < ruka_ui::shell::COMPACT_BREAKPOINT) != s.shell.is_compact() {
        s.shell.sync_viewport(vw);
        changed = true;
    }

    // Schedule exact native wakeups for toast dismissal and debounced persistence saves
    // so timers fire on time with zero idle polling frames.
    if !s.sync_prompt_paused
        && let Some(until) = s.sync_prompt_until
    {
        let now = Instant::now();
        if now >= until {
            s.dismiss_sync_prompt();
            changed = true;
        } else {
            tx.wake_after(until.duration_since(now));
        }
    }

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
    .titlebar(rune::Titlebar::new(48.0))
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
        // Verify clicking the scrubber area while hidden at rest does not accidentally scrub page.
        let page_before = rt.state.out.lock().map(|o| o.current_page).unwrap_or(99);
        let (sx, sy) = (
            scrubber_rect[0] + scrubber_rect[2] * 0.25,
            scrubber_rect[1] + scrubber_rect[3] * 0.5,
        );
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.5 / 60.0);
        let page_after = rt.state.out.lock().map(|o| o.current_page).unwrap_or(99);
        assert_eq!(
            page_after, page_before,
            "clicking hidden scrubber must not change page"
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
    fn reader_toolbar_adapts_for_webtoon_and_empty_archive() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut s = State::default();
        s.reading = true;
        s.direction = ReadingDirection::VerticalScroll;
        s.double_spread = true;
        {
            let mut out = s.out.lock().expect("out");
            out.page_count = 5;
            out.archive_loaded = true;
            out.current_page = 0;
        }
        let mut rt = Runtime::new(s, view, (1200.0, 800.0), env);
        rt.frame(0.0);
        let keys: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .collect();
        assert!(
            !keys.iter().any(|k| k == "reader-fit-select-trigger"),
            "fit select must be hidden in Webtoon mode"
        );
        assert!(
            keys.iter().any(|k| k == "reader-webtoon-pad-select-trigger"),
            "side padding select must appear in Webtoon mode"
        );
        rt.state.toggle_double_spread();
        assert!(
            rt.state.double_spread,
            "toggle_double_spread must be a no-op in Webtoon mode"
        );
        assert_eq!(
            rt.state.toast_msg.as_deref(),
            Some("Not available in Webtoon mode")
        );

        let mut empty = State::default();
        empty.reading = true;
        empty.direction = ReadingDirection::RightToLeft;
        {
            let mut out = empty.out.lock().expect("out");
            out.page_count = 0;
            out.archive_loaded = true;
        }
        let mut rt_empty = Runtime::new(empty, view, (1200.0, 800.0), env);
        rt_empty.frame(0.0);
        let empty_keys: Vec<String> = rt_empty
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .collect();
        assert!(
            !empty_keys.iter().any(|k| k == "reader-fit-select-trigger"),
            "fit select must be hidden on empty archive"
        );
        assert!(
            !empty_keys
                .iter()
                .any(|k| k == "reader-webtoon-pad-select-trigger"),
            "webtoon padding select must be hidden on empty archive"
        );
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
        rt.state.set_bookmarks_drawer_open(true);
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
        assert!(rt.presented("series-card-0").is_some());

        rt.state.sort_asc = false;
        rt.frame(1.0 / 60.0);

        for (idx, tier) in CardRounding::ALL.into_iter().enumerate() {
            rt.state.card_rounding = tier;
            rt.frame((idx + 2) as f64 / 60.0);
            assert!(rt.presented("series-card-0").is_some());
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
        rt.state.set_bookmarks_drawer_open(true);
        rt.state.open_cbz(PathBuf::from("/comics/zoom_test.cbz"));
        assert_eq!(rt.state.pending_zoom_restore, Some(1.75));
        rt.state.set_bookmarks_drawer_open(true);
        rt.state.close_reader();
        assert!(!rt.state.bookmarks_drawer.is_open());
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
        assert!(rt_grid.presented("series-card-0").is_some());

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

    #[test]
    fn audit_fixes_nan_settings_incognito_bookmarks_and_vim_z_chords() {
        let mut st = State::default();
        let bad = ruka_core::persistence::PersistedSettings {
            zoom_level: f32::NAN,
            webtoon_padding: f32::INFINITY,
            spread_ratio_threshold: f32::NEG_INFINITY,
            ..Default::default()
        };
        st.apply_settings(bad);
        assert_eq!(st.zoom_level, 1.0);
        assert_eq!(st.webtoon_padding, 0.0);
        assert_eq!(
            st.spread_ratio_threshold,
            ruka_core::reader::DEFAULT_SPREAD_RATIO_THRESHOLD
        );

        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(st, view, (1100.0, 760.0), env);
        rt.on_key = Some(on_key);
        rt.state.reading = true;
        rt.state.input_mode = InputMode::Vim;
        if let Ok(mut out) = rt.state.out.lock() {
            out.active_path = Some(PathBuf::from("/comics/priv.cbz"));
            out.page_count = 10;
            out.current_page = 3;
        }

        // Incognito must never write marks or bookmarks into persisted maps.
        rt.state.toggle_incognito();
        rt.state.set_mark('a');
        rt.state.toggle_bookmark();
        assert!(rt.state.marks_by_path.is_empty());
        assert!(rt.state.bookmarks_by_path.is_empty());

        // `z` + `Esc` must cancel the chord without closing the reader.
        rt.frame(0.0);
        rt.key(KeyEvent { key: Key::Text("z".into()), mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.vim.pending_z, "z must set pending_z");
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rt.frame(2.0 / 60.0);
        assert!(rt.state.reading);
        assert!(!rt.state.vim.has_pending());

        // `z2` must switch fit mode to FitWidth in Vim mode.
        rt.key(KeyEvent { key: Key::Text("z".into()), mods: Mods::default() });
        rt.frame(3.0 / 60.0);
        assert!(rt.state.vim.pending_z, "second z must set pending_z");
        rt.key(KeyEvent { key: Key::Text("2".into()), mods: Mods::default() });
        rt.frame(4.0 / 60.0);
        assert_eq!(rt.state.fit, FitMode::FitWidth);
    }

    #[test]
    fn phase5_app_lock_blocks_shortcuts_and_tracker_queue_respects_incognito() {
        use ruka_core::tracker::{SyncUnit, TrackerMedia, TrackerProviderKind};

        let mut st = State::default();
        st.lock_setup_input = rune::TextEdit::new("1234");
        st.enable_app_lock();
        assert!(st.app_lock.is_some());
        st.lock_app();
        assert!(st.app_locked);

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
        rt.frame(0.0);
        assert!(rt.presented("app-lock-screen").is_some());

        // Shortcuts like Cmd+, and Esc must be blocked while locked.
        rt.key(KeyEvent {
            key: Key::Command(','),
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.app_locked);
        assert!(!rt.state.settings_open);

        // Wrong passcode fails; correct passcode unlocks.
        rt.state.lock_input = rune::TextEdit::new("0000");
        assert!(!rt.state.attempt_unlock());
        assert!(rt.state.app_locked);
        assert!(rt.state.lock_error.is_some());

        rt.state.lock_input = rune::TextEdit::new("1234");
        assert!(rt.state.attempt_unlock());
        assert!(!rt.state.app_locked);

        // Binding a series & finishing a volume enqueues tracker update (suppressed in Incognito).
        if let Ok(mut out) = rt.state.out.lock() {
            out.library.upsert(LibraryEntry {
                path: PathBuf::from("/comics/berserk_v03.cbz"),
                title: "Berserk Vol. 03".into(),
                series: Some("Berserk".into()),
                page_count: 10,
                last_page: 8,
                ..Default::default()
            });
            out.active_path = Some(PathBuf::from("/comics/berserk_v03.cbz"));
            out.page_count = 10;
            out.current_page = 8;
        }
        rt.state.open_link_dialog("Berserk".into());
        rt.frame(2.0 / 60.0);
        assert!(rt.state.link_dialog_series.is_some());
        rt.state.bind_series_tracker(
            "Berserk",
            TrackerMedia {
                provider: TrackerProviderKind::AniList,
                media_id: 30002,
                title: "Berserk".into(),
                total_chapters: None,
                total_volumes: Some(42),
                year: Some(1989),
                ..Default::default()
            },
            SyncUnit::Volume,
        );
        rt.state.reading = true;
        rt.state.anilist_connected = true;
        rt.state.toggle_incognito();
        rt.state
            .on_book_completed(std::path::Path::new("/comics/berserk_v03.cbz"));
        assert!(
            rt.state.pending_sync_prompt.is_none()
                && rt.state.active_sync_prompt.is_none()
                && rt.state.tracker_queue.is_empty(),
            "incognito must suppress tracker prompt and queue"
        );
        rt.state.toggle_incognito();
        rt.state
            .on_book_completed(std::path::Path::new("/comics/berserk_v03.cbz"));
        assert!(
            rt.state.confirm_action.is_none() && rt.state.active_sync_prompt.is_none(),
            "completion inside the reader must NOT interrupt the last page with a modal or toast"
        );
        assert!(rt.state.pending_sync_prompt.is_some());
        // Closing the reader promotes the queued completion into a non-blocking corner toast.
        rt.state.close_reader();
        let prompt = rt
            .state
            .active_sync_prompt
            .clone()
            .expect("expected non-blocking sync toast on close_reader");
        assert_eq!(prompt.update.progress, 3);
        assert_eq!(prompt.update.sync_unit, SyncUnit::Volume);
        assert!(prompt.update.started_at.is_some());
        rt.frame(3.0 / 60.0);
        // Re-triggering completion on the same volume in this session must not spam a second prompt.
        rt.state.dismiss_sync_prompt();
        rt.state
            .on_book_completed(std::path::Path::new("/comics/berserk_v03.cbz"));
        assert!(rt.state.active_sync_prompt.is_none() && rt.state.pending_sync_prompt.is_none());
        // Confirming enqueues the update.
        rt.state.queue_and_flush_tracker_update(prompt.update);
        assert_eq!(rt.state.tracker_queue.len(), 1);
        assert_eq!(rt.state.tracker_queue[0].progress, 3);
    }

    #[test]
    fn auto_hide_toolbar_defaults_off_and_reveals_on_hover() {
        // Default OFF: toolbar sits in normal flow above the reader, no auto-hide zone.
        let mut rt_off = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        assert!(!rt_off.state.auto_hide_toolbar, "auto-hide must default OFF");
        rt_off.state.reading = true;
        if let Ok(mut out) = rt_off.state.out.lock() {
            out.archive_loaded = true;
            out.page_count = 6;
            out.current_page = 0;
        }
        rt_off.frame(0.0);
        assert!(
            rt_off.presented("reader-toolbar-zone").is_none(),
            "auto-hide toolbar zone should not mount when auto-hide is off"
        );

        // Opt-in ON, hidden at rest: zone mounts at top edge, header sits at alpha 0.0 & inert.
        let mut rt_hidden = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt_hidden.state.reading = true;
        rt_hidden.state.auto_hide_toolbar = true;
        rt_hidden.state.toolbar_hovered = false;
        if let Ok(mut out) = rt_hidden.state.out.lock() {
            out.archive_loaded = true;
            out.page_count = 6;
            out.current_page = 0;
        }
        rt_hidden.frame(0.0);
        let (zone_rect, _) = rt_hidden
            .presented("reader-toolbar-zone")
            .expect("reader-toolbar-zone must mount when auto-hide is enabled");
        assert!(zone_rect[1] < 1.0 && zone_rect[3] <= 56.0, "zone at top edge: {zone_rect:?}");
        let (_, hidden_alpha) = rt_hidden
            .presented("reader-toolbar-header")
            .expect("reader-toolbar-header must mount inside auto-hide zone");
        assert!(hidden_alpha < 0.01, "expected hidden alpha ~0.0, got {hidden_alpha}");

        // Opt-in ON, hovered: header reveals smoothly at top edge with opacity 1.0.
        let mut rt_hover = Runtime::new(
            State::default(),
            view,
            (1100.0, 760.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt_hover.state.reading = true;
        rt_hover.state.auto_hide_toolbar = true;
        rt_hover.state.toolbar_hovered = true;
        if let Ok(mut out) = rt_hover.state.out.lock() {
            out.archive_loaded = true;
            out.page_count = 6;
            out.current_page = 0;
        }
        rt_hover.frame(0.0);
        let (rect, hover_alpha) = rt_hover
            .presented("reader-toolbar-header")
            .expect("reader-toolbar-header must be presented when hovered");
        assert!(rect[1] < 1.0, "revealed toolbar must sit at top edge, got {rect:?}");
        assert!(hover_alpha > 0.99, "expected revealed alpha ~1.0, got {hover_alpha}");
    }

    #[test]
    fn unified_series_hero_renders_narrow_and_wide_with_cached_anilist() {
        use ruka_core::tracker::{SyncUnit, TrackerMedia, TrackerProviderKind};
        let mut rt = Runtime::new(
            State::default(),
            view,
            (390.0, 844.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        if let Ok(mut out) = rt.state.out.lock() {
            out.library.upsert(LibraryEntry {
                path: PathBuf::from("/comics/dune_v01.cbz"),
                title: "Dune Vol. 01".into(),
                series: Some("Dune".into()),
                page_count: 120,
                last_page: 25,
                ..Default::default()
            });
            out.tracker_details.insert(
                99901,
                ruka_core::tracker::AniListSeriesDetails {
                    media_id: 99901,
                    title: "Dune".into(),
                    status: Some("Finished".into()),
                    format: Some("Manga".into()),
                    start_date: Some("2020".into()),
                    end_date: Some("2022".into()),
                    chapters: Some(32),
                    volumes: Some(4),
                    average_score: Some(84),
                    authors: vec!["Frank Herbert".into()],
                    genres: vec!["Sci-Fi".into(), "Adventure".into()],
                    description: Some("A desert planet saga.".repeat(30)),
                    banner_url: None,
                },
            );
            out.tracker_details_fetched_at
                .insert(99901, ruka_core::persistence::now_epoch_secs());
        }
        rt.state.bind_series_tracker(
            "Dune",
            TrackerMedia {
                provider: TrackerProviderKind::AniList,
                media_id: 99901,
                title: "Dune".into(),
                total_chapters: Some(32),
                total_volumes: Some(4),
                year: Some(2020),
                ..Default::default()
            },
            SyncUnit::Volume,
        );
        rt.state.open_series("Dune".into());
        rt.frame(1.0 / 60.0);
        assert!(rt.state.selected_series.as_deref() == Some("Dune"));

        let mut rt_wide = Runtime::new(
            State::default(),
            view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        if let Ok(mut out) = rt_wide.state.out.lock() {
            out.library.upsert(LibraryEntry {
                path: PathBuf::from("/comics/dune_v01.cbz"),
                title: "Dune Vol. 01".into(),
                series: Some("Dune".into()),
                page_count: 120,
                last_page: 25,
                ..Default::default()
            });
            out.tracker_details.insert(
                99901,
                ruka_core::tracker::AniListSeriesDetails {
                    media_id: 99901,
                    title: "Dune".into(),
                    status: Some("Finished".into()),
                    format: Some("Manga".into()),
                    start_date: Some("2020".into()),
                    end_date: Some("2022".into()),
                    chapters: Some(32),
                    volumes: Some(4),
                    average_score: Some(84),
                    authors: vec!["Frank Herbert".into()],
                    genres: vec!["Sci-Fi".into(), "Adventure".into()],
                    description: Some("A desert planet saga.".repeat(30)),
                    banner_url: None,
                },
            );
        }
        rt_wide.state.bind_series_tracker(
            "Dune",
            TrackerMedia {
                provider: TrackerProviderKind::AniList,
                media_id: 99901,
                title: "Dune".into(),
                total_chapters: Some(32),
                total_volumes: Some(4),
                year: Some(2020),
                ..Default::default()
            },
            SyncUnit::Volume,
        );
        rt_wide.state.open_series("Dune".into());
        rt_wide.state.synopsis_expanded = true;
        rt_wide.frame(2.0 / 60.0);
        assert!(rt_wide.state.synopsis_expanded);
    }
}
