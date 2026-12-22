//! Single keyboard dispatch module mapping Rune `KeyEvent`s onto `ruka-core::input`
//! with full opt-in Vim modal support (counts, marks, `z` chords, and ex-commands).

use ruka_core::input::{Action, InputMode, KeyPress, resolve_key};
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_ui::primitives::open_cbz_dialog_options;
use ruka_ui::shell::NavSection;
use rune::{Key, KeyEvent, Tx};

use crate::state::State;

pub fn on_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    // App Lock strictly blocks every keyboard shortcut (including Esc/Settings/Open) while locked.
    if s.app_locked {
        if matches!(e.key, Key::Enter) {
            s.attempt_unlock();
            return true;
        }
        return false;
    }

    // Vim ex-command bar captures typing until Enter or Escape.
    if s.vim.command_open {
        match &e.key {
            Key::Escape => s.vim.clear_pending(),
            Key::Enter => {
                let cmd = std::mem::take(&mut s.vim.command_buf);
                s.vim.command_open = false;
                s.execute_ex_command(&cmd);
            }
            Key::Backspace => {
                s.vim.command_buf.pop();
            }
            Key::Text(t) => s.vim.command_buf.push_str(t.as_str()),
            _ => {}
        }
        return true;
    }

    // Opt-in Vim modal prefix chords (`m<a>`, `'<a>`/`''`, `z<d|s|b|t|z|0-4>`, counts, `:`).
    if s.input_mode == InputMode::Vim && s.reading {
        let modal_open = s.series_dialog_paths.is_some()
            || s.link_dialog_series.is_some()
            || s.settings_open
            || s.confirm_action.is_some()
            || s.properties_path.is_some()
            || s.details_path.is_some()
            || s.help_open
            || s.bookmarks_drawer.is_open();
        if !modal_open {
            if s.vim.pending_mark {
                s.vim.pending_mark = false;
                if matches!(e.key, Key::Escape) {
                    s.vim.clear_pending();
                    return true;
                }
                if let Key::Text(t) = &e.key
                    && let Some(ch) = t.chars().next()
                    && ch.is_ascii_alphabetic()
                {
                    s.vim.take_count();
                    s.set_mark(ch);
                }
                return true;
            }
            if s.vim.pending_quote {
                s.vim.pending_quote = false;
                if matches!(e.key, Key::Escape) {
                    s.vim.clear_pending();
                    return true;
                }
                if let Key::Text(t) = &e.key
                    && let Some(ch) = t.chars().next()
                    && (ch.is_ascii_alphabetic() || ch == '\'')
                {
                    s.vim.take_count();
                    s.jump_to_mark(ch);
                }
                return true;
            }
            if s.vim.pending_z {
                s.vim.pending_z = false;
                if matches!(e.key, Key::Escape) {
                    s.vim.clear_pending();
                    return true;
                }
                if let Key::Text(t) = &e.key {
                    s.vim.take_count();
                    match t.as_str() {
                        "d" => {
                            s.double_spread = !s.double_spread;
                            s.show_toast(if s.double_spread {
                                "Double-Page Spread: On"
                            } else {
                                "Double-Page Spread: Off"
                            });
                            s.schedule_save();
                        }
                        "s" => s.cycle_spread_override(),
                        "b" => s.toggle_bookmarks_drawer(),
                        "t" | "z" | "0" => {
                            s.zoom_pan.fit(tx);
                            s.sync_zoom_level();
                        }
                        "1" => {
                            s.apply_fit_mode(FitMode::FitPage, tx);
                            s.show_toast(s.fit.label());
                            s.schedule_save();
                        }
                        "2" => {
                            s.apply_fit_mode(FitMode::FitWidth, tx);
                            s.show_toast(s.fit.label());
                            s.schedule_save();
                        }
                        "3" => {
                            s.apply_fit_mode(FitMode::Original, tx);
                            s.show_toast(s.fit.label());
                            s.schedule_save();
                        }
                        "4" => {
                            s.apply_fit_mode(FitMode::FitHeight, tx);
                            s.show_toast(s.fit.label());
                            s.schedule_save();
                        }
                        _ => {}
                    }
                }
                return true;
            }
            if let Key::Text(t) = &e.key
                && !e.mods.ctrl
                && !e.mods.cmd
                && !e.mods.logo
                && !e.mods.alt
            {
                match t.as_str() {
                    ":" => {
                        s.vim.command_open = true;
                        s.vim.command_buf.clear();
                        return true;
                    }
                    "z" => {
                        s.vim.pending_z = true;
                        return true;
                    }
                    "m" => {
                        s.vim.pending_mark = true;
                        return true;
                    }
                    "'" => {
                        s.vim.pending_quote = true;
                        return true;
                    }
                    d if d.len() == 1 => {
                        if let Some(digit) = d.chars().next().and_then(|c| c.to_digit(10))
                            && (digit > 0 || s.vim.count.is_some())
                        {
                            s.vim.push_digit(digit);
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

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

    // Escape cancels any pending Vim count/chord before closing overlays/reader.
    if key == KeyPress::Escape && s.vim.has_pending() {
        s.vim.clear_pending();
        return true;
    }

    let Some(action) = resolve_key(s.input_mode, &mut s.vim.pending_g, key, e.mods.shift) else {
        return false;
    };

    // Guard single-key shortcuts when any modal, drawer, or text-input dialog is active.
    let modal_active = s.series_dialog_paths.is_some()
        || s.link_dialog_series.is_some()
        || s.settings_open
        || s.confirm_action.is_some()
        || s.properties_path.is_some()
        || s.details_path.is_some()
        || s.help_open
        || s.bookmarks_drawer.is_open();
    if modal_active
        && !matches!(
            action,
            Action::ExitOrClose | Action::OpenSettings | Action::ToggleSidebar | Action::OpenArchive
        )
    {
        return false;
    }

    let count = s.vim.take_count();
    let rtl = s.direction == ReadingDirection::RightToLeft;
    match action {
        Action::NextPage => {
            if s.direction == ReadingDirection::VerticalScroll {
                tx.scroll_page("reader-webtoon-scroll", count.unwrap_or(1) as i32);
            } else {
                s.turn_pages(true, count.unwrap_or(1) as usize);
            }
        }
        Action::PrevPage => {
            if s.direction == ReadingDirection::VerticalScroll {
                tx.scroll_page("reader-webtoon-scroll", -(count.unwrap_or(1) as i32));
            } else {
                s.turn_pages(false, count.unwrap_or(1) as usize);
            }
        }
        Action::TurnLeft => s.turn_page(rtl),
        Action::TurnRight => s.turn_page(!rtl),
        Action::ScrollDown => {
            let steps = count.unwrap_or(1) as f64;
            if s.direction == ReadingDirection::VerticalScroll {
                tx.scroll_by_f64("reader-webtoon-scroll", None, Some(180.0 * steps));
            } else if !s.zoom_pan.pan_by([0.0, -120.0 * steps as f32], tx) {
                s.turn_page(true);
            }
        }
        Action::ScrollUp => {
            let steps = count.unwrap_or(1) as f64;
            if s.direction == ReadingDirection::VerticalScroll {
                tx.scroll_by_f64("reader-webtoon-scroll", None, Some(-180.0 * steps));
            } else if !s.zoom_pan.pan_by([0.0, 120.0 * steps as f32], tx) {
                s.turn_page(false);
            }
        }
        Action::FirstPage => s.jump_to_page(0),
        Action::LastPage => {
            if let Some(n) = count {
                s.jump_to_page(n.saturating_sub(1) as usize);
            } else {
                let last = s.out.lock().map_or(0, |o| o.page_count.saturating_sub(1));
                s.jump_to_page(last);
            }
        }
        Action::ToggleDoubleSpread => {
            s.double_spread = !s.double_spread;
            s.show_toast(if s.double_spread {
                "Double-Page Spread: On"
            } else {
                "Double-Page Spread: Off"
            });
            s.schedule_save();
        }
        Action::ToggleWebtoon => s.toggle_webtoon(),
        Action::CycleSpreadOverride => s.cycle_spread_override(),
        Action::ToggleIncognito => s.toggle_incognito(),
        Action::ToggleBookmarksDrawer => {
            if s.reading {
                s.toggle_bookmarks_drawer();
            }
        }
        Action::FitPage => {
            s.apply_fit_mode(FitMode::FitPage, tx);
            s.show_toast(s.fit.label());
            s.schedule_save();
        }
        Action::FitWidth => {
            s.apply_fit_mode(FitMode::FitWidth, tx);
            s.show_toast(s.fit.label());
            s.schedule_save();
        }
        Action::FitOriginal => {
            s.apply_fit_mode(FitMode::Original, tx);
            s.show_toast(s.fit.label());
            s.schedule_save();
        }
        Action::FitHeight => {
            s.apply_fit_mode(FitMode::FitHeight, tx);
            s.show_toast(s.fit.label());
            s.schedule_save();
        }
        Action::CycleFit => {
            let next = s.fit.next();
            s.apply_fit_mode(next, tx);
            s.show_toast(next.label());
            s.schedule_save();
        }
        Action::ZoomIn => {
            if s.direction == ReadingDirection::VerticalScroll {
                s.set_webtoon_zoom(s.webtoon_zoom * 1.25);
            } else {
                s.zoom_pan.zoom_by(1.25, tx);
                s.sync_zoom_level();
            }
        }
        Action::ZoomOut => {
            if s.direction == ReadingDirection::VerticalScroll {
                s.set_webtoon_zoom(s.webtoon_zoom / 1.25);
            } else {
                s.zoom_pan.zoom_by(1.0 / 1.25, tx);
                s.sync_zoom_level();
            }
        }
        Action::ZoomReset => {
            if s.direction == ReadingDirection::VerticalScroll {
                s.set_webtoon_zoom(1.0);
            } else {
                s.zoom_pan.fit(tx);
                s.sync_zoom_level();
            }
        }
        Action::ToggleFullscreen => tx.toggle_full_screen(),
        Action::ToggleBookmark => s.toggle_bookmark(),
        Action::ShowReaderInfo => {
            if s.reading {
                s.show_reader_info();
            }
        }
        Action::ToggleHelp => {
            s.help_open = !s.help_open;
        }
        Action::PrevVolume => s.step_volume(false),
        Action::NextVolume => s.step_volume(true),
        Action::OpenSettings => s.settings_open = true,
        Action::ToggleSidebar => {
            if s.settings_open {
                let open = !s.settings_sidebar.is_open();
                s.settings_sidebar.set_open(open);
            } else if !s.reading {
                let open = !s.shell.sidebar.is_open();
                s.shell.sidebar.set_open(open);
            }
        }
        Action::OpenArchive => {
            tx.open_file(open_cbz_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.open_cbz(path);
                }
            });
        }
        Action::ExitOrClose => {
            if s.confirm_action.take().is_some()
                || s.series_dialog_paths.take().is_some()
                || s.link_dialog_series.take().is_some()
                || s.details_path.take().is_some()
                || s.properties_path.take().is_some()
                || s.series_menu.take().is_some()
                || s.library_menu.take().is_some()
            {
            } else if s.bookmarks_drawer.is_open() {
                s.set_bookmarks_drawer_open(false);
            } else if s.help_open {
                s.help_open = false;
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
