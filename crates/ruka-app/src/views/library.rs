//! Library card grid, context menus, series details, and continue reading views.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ruka_core::archive::natural_cmp;
use ruka_core::cache_store::format_cache_age;
use ruka_core::library::{LibraryFilter, SeriesGroup, SortBy, canonical_series_key};
use ruka_core::persistence::now_epoch_secs;
use ruka_ui::icons;
use ruka_ui::primitives::{
    HeroFact, MediaCardProps, SeriesHeroData, StackKey, add_folder_dialog_options,
    frosted_button_skin, ghost_icon_button, hero_button_size, import_cbz_dialog_options,
    media_card, scroll_view, series_hero_card,
};
use rune::{Drag, El, GrowthSpec, Phase, PointerPress, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{
    Badge, Button, ButtonSkin, ButtonVariant, MenuItem, Spinner, TextInput, context_menu,
};

use crate::state::{ConfirmAction, MarqueeScope, MarqueeState, State, WorkerOut};

const GRID_GAP: f32 = 18.0;
const GRID_PAD_X: f32 = 20.0;
const GRID_PAD_Y: f32 = 16.0;

fn grid_metrics(pane_w: f32, card_w: f32) -> (usize, f32) {
    let avail_w = (pane_w - GRID_PAD_X * 2.0).max(card_w);
    let cols = (((avail_w + GRID_GAP) / (card_w + GRID_GAP)).floor() as usize).max(1);
    let grid_w = cols as f32 * card_w + (cols.saturating_sub(1)) as f32 * GRID_GAP;
    (cols, grid_w)
}

/// Compute all virtual-grid item indices intersecting a marquee rectangle in container-local coordinates.
fn intersecting_grid_indices(
    rect: (f32, f32, f32, f32),
    container_w: f32,
    item_count: usize,
    cols: usize,
    grid_w: f32,
    card_cell: (f32, f32),
) -> Vec<usize> {
    if item_count == 0 || cols == 0 {
        return Vec::new();
    }
    let (mx, my, mw, mh) = rect;
    let mx2 = mx + mw;
    let my2 = my + mh;
    let (cw, ch) = card_cell;
    let origin_x = ((container_w - grid_w) * 0.5).max(GRID_PAD_X);
    let origin_y = GRID_PAD_Y;
    let stride_x = cw + GRID_GAP;
    let stride_y = ch + GRID_GAP;

    let col_start = (((mx - origin_x) / stride_x).floor() as isize).max(0) as usize;
    let col_end = (((mx2 - origin_x) / stride_x).floor() as isize).max(0) as usize;
    let row_start = (((my - origin_y) / stride_y).floor() as isize).max(0) as usize;
    let row_end = (((my2 - origin_y) / stride_y).floor() as isize).max(0) as usize;

    let mut out = Vec::new();
    for r in row_start..=row_end {
        let cy = origin_y + r as f32 * stride_y;
        if cy + ch < my || cy > my2 {
            continue;
        }
        for c in col_start..=col_end.min(cols.saturating_sub(1)) {
            let idx = r * cols + c;
            if idx >= item_count {
                break;
            }
            let cx = origin_x + c as f32 * stride_x;
            if cx + cw >= mx && cx <= mx2 {
                out.push(idx);
            }
        }
    }
    out
}

/// Overlay element drawing the translucent rubber-band marquee rectangle.
fn marquee_overlay(m: MarqueeState, scope: MarqueeScope, k: &rune_kit::Kit) -> Option<El> {
    if m.scope != scope || !m.active {
        return None;
    }
    let (x, y, w, h) = m.rect();
    if w < 2.0 && h < 2.0 {
        return None;
    }
    Some(
        el().key("library-marquee-rect")
            .pin(Some(x), Some(y), None, None)
            .w(w)
            .h(h)
            .radius(k.radius.xs)
            .fill(k.c.bg_accent.alpha(0.18))
            .border(1.5, k.c.border_focus)
            .inert(),
    )
}

/// Shared native `El::virtual_grid` builder used across Library, Series, Continue Reading,
/// and Series Details so every card grid virtualizes off-screen items identically.
#[allow(clippy::too_many_arguments)]
fn virtual_card_grid(
    key: &'static str,
    item_count: usize,
    card_cell: (f32, f32),
    pane_w: f32,
    version: impl std::hash::Hash,
    tile_key: impl for<'a> Fn(&'a State, usize) -> Cow<'a, str> + 'static,
    build: impl Fn(&State, usize) -> El + 'static,
) -> El {
    let (cols, grid_w) = grid_metrics(pane_w, card_cell.0);
    col()
        .key(key)
        .w(grid_w)
        .gap(GRID_GAP)
        .growth(GrowthSpec::default())
        .virtual_fill(rune::VirtualFill::Eager)
        .virtual_keep_mounted_up_to(24)
        .virtual_rows_version(version)
        .virtual_grid_cols(cols)
        .virtual_grid::<State>(item_count, card_cell, tile_key, build)
}

#[allow(clippy::too_many_arguments)]
fn library_item_menu(
    menu_key: String,
    trigger: El,
    path: &Path,
    exists: bool,
    last_page: usize,
    page_count: usize,
    selected: bool,
    selected_count: usize,
    anchor: Option<PointerPress>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    if anchor.is_none() {
        return el().child(trigger);
    }
    if selected && selected_count > 1 {
        return context_menu(menu_key, trigger, anchor)
            .item(
                MenuItem::new(format!("Mark {selected_count} Read"))
                    .icon(&icons::CHECK)
                    .on_select(|st: &mut State| {
                        st.library_menu = None;
                        st.batch_mark_read(true);
                    }),
            )
            .item(
                MenuItem::new(format!("Mark {selected_count} Unread"))
                    .icon(&icons::CIRCLE)
                    .on_select(|st: &mut State| {
                        st.library_menu = None;
                        st.batch_mark_read(false);
                    }),
            )
            .item(
                MenuItem::new("Set Series…")
                    .icon(&icons::LIBRARY)
                    .on_select(|st: &mut State| {
                        st.library_menu = None;
                        let paths: Vec<PathBuf> = st.selected_paths.iter().cloned().collect();
                        if !paths.is_empty() {
                            st.open_series_dialog(paths);
                        }
                    }),
            )
            .item(
                MenuItem::new("Clear Selection")
                    .icon(&icons::CLOSE)
                    .on_select(|st: &mut State| {
                        st.library_menu = None;
                        st.selected_paths.clear();
                    }),
            )
            .separator()
            .item(
                MenuItem::new(format!("Remove {selected_count} Books…"))
                    .icon(&icons::TRASH)
                    .danger(true)
                    .on_select(|st: &mut State| {
                        st.library_menu = None;
                        let paths: Vec<PathBuf> = st.selected_paths.iter().cloned().collect();
                        if !paths.is_empty() {
                            st.confirm_action = Some(ConfirmAction::RemoveBooks(paths));
                        }
                    }),
            )
            .on_close(|st: &mut State| st.library_menu = None)
            .build(k, overlays);
    }

    let is_completed = page_count > 0 && last_page + 1 >= page_count;
    let has_progress = last_page > 0;
    let open_path = path.to_path_buf();
    let restart_path = path.to_path_buf();
    let reveal_path = path.to_path_buf();
    let series_path = path.to_path_buf();
    let read_path = path.to_path_buf();
    let unread_path = path.to_path_buf();
    let reset_path = path.to_path_buf();
    let sel_path = path.to_path_buf();
    let details_path = path.to_path_buf();
    let prop_path = path.to_path_buf();
    let rem_path = path.to_path_buf();

    let mut menu = context_menu(menu_key, trigger, anchor).item(
        MenuItem::new("Open Volume")
            .icon(&icons::READER)
            .disabled(!exists)
            .on_select(move |st: &mut State| {
                st.library_menu = None;
                st.open_cbz(open_path.clone());
            }),
    );
    if has_progress {
        menu = menu.item(
            MenuItem::new("Start from Beginning")
                .icon(&icons::REFRESH)
                .disabled(!exists)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.reset_book_progress(&restart_path);
                    st.open_cbz(restart_path.clone());
                }),
        );
    }
    menu = menu
        .item(
            MenuItem::new("Details…")
                .icon(&icons::FILE_TEXT)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.details_path = Some(details_path.clone());
                }),
        )
        .item(
            MenuItem::new("Set Series…")
                .icon(&icons::LIBRARY)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.open_series_dialog(vec![series_path.clone()]);
                }),
        )
        .item(
            MenuItem::new("Reveal in File Manager")
                .icon(&icons::FOLDER_OPEN)
                .disabled(!exists)
                .on_select_tx(move |st: &mut State, tx: &mut Tx| {
                    st.library_menu = None;
                    let _ = tx.reveal_path(&reveal_path);
                }),
        )
        .separator();
    if !is_completed {
        menu = menu.item(
            MenuItem::new("Mark as Read")
                .icon(&icons::CHECK)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.mark_read(&read_path, true);
                }),
        );
    }
    if has_progress {
        menu = menu
            .item(
                MenuItem::new("Mark as Unread")
                    .icon(&icons::CIRCLE)
                    .on_select(move |st: &mut State| {
                        st.library_menu = None;
                        st.mark_read(&unread_path, false);
                    }),
            )
            .item(
                MenuItem::new("Reset Progress")
                    .icon(&icons::REFRESH)
                    .on_select(move |st: &mut State| {
                        st.library_menu = None;
                        st.reset_book_progress(&reset_path);
                    }),
            );
    }
    menu.item(
        MenuItem::new("Selected")
            .checked(selected)
            .on_select(move |st: &mut State| {
                st.library_menu = None;
                if !st.selected_paths.remove(&sel_path) {
                    st.selected_paths.insert(sel_path.clone());
                }
            }),
    )
    .separator()
    .item(
        MenuItem::new("Properties…")
            .icon(&icons::INFO)
            .on_select(move |st: &mut State| {
                st.library_menu = None;
                st.properties_path = Some(prop_path.clone());
            }),
    )
    .item(
        MenuItem::new("Remove from Library…")
            .icon(&icons::TRASH)
            .danger(true)
            .on_select(move |st: &mut State| {
                st.library_menu = None;
                st.confirm_action = Some(ConfirmAction::RemoveBooks(vec![rem_path.clone()]));
            }),
    )
    .on_close(|st: &mut State| st.library_menu = None)
    .build(k, overlays)
}

#[allow(clippy::too_many_arguments)]
fn series_group_menu(
    menu_key: String,
    trigger: El,
    group_name: String,
    paths: Vec<PathBuf>,
    any_unread: bool,
    any_read: bool,
    selected: bool,
    selected_series_count: usize,
    all_selected_paths: Vec<PathBuf>,
    anchor: Option<PointerPress>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    if anchor.is_none() {
        return el().child(trigger);
    }
    if selected && selected_series_count > 1 {
        let group_paths = all_selected_paths.clone();
        let read_paths = all_selected_paths.clone();
        let unread_paths = all_selected_paths.clone();
        let remove_paths = all_selected_paths;
        return context_menu(menu_key, trigger, anchor)
            .item(
                MenuItem::new(format!("Group {selected_series_count} Series…"))
                    .icon(&icons::GROUP_STACK)
                    .on_select(move |st: &mut State| {
                        st.series_menu = None;
                        if !group_paths.is_empty() {
                            st.open_series_dialog(group_paths.clone());
                        }
                    }),
            )
            .item(
                MenuItem::new("Mark Selected Read")
                    .icon(&icons::CHECK)
                    .on_select(move |st: &mut State| {
                        st.series_menu = None;
                        for p in &read_paths {
                            st.mark_read(p, true);
                        }
                        st.selected_series_keys.clear();
                    }),
            )
            .item(
                MenuItem::new("Mark Selected Unread")
                    .icon(&icons::CIRCLE)
                    .on_select(move |st: &mut State| {
                        st.series_menu = None;
                        for p in &unread_paths {
                            st.mark_read(p, false);
                        }
                        st.selected_series_keys.clear();
                    }),
            )
            .item(
                MenuItem::new("Clear Selection")
                    .icon(&icons::CLOSE)
                    .on_select(|st: &mut State| {
                        st.series_menu = None;
                        st.selected_series_keys.clear();
                    }),
            )
            .separator()
            .item(
                MenuItem::new(format!("Remove {selected_series_count} Series…"))
                    .icon(&icons::TRASH)
                    .danger(true)
                    .on_select(move |st: &mut State| {
                        st.series_menu = None;
                        if !remove_paths.is_empty() {
                            st.confirm_action = Some(ConfirmAction::RemoveBooks(remove_paths.clone()));
                        }
                    }),
            )
            .on_close(|st: &mut State| st.series_menu = None)
            .build(k, overlays);
    }

    let open_name = group_name.clone();
    let track_name = group_name.clone();
    let sel_key = canonical_series_key(&group_name);
    let read_paths = paths.clone();
    let unread_paths = paths.clone();
    let series_paths = paths.clone();
    let remove_paths = paths;
    let mut menu = context_menu(menu_key, trigger, anchor).item(
        MenuItem::new("Open Series")
            .icon(&icons::LIBRARY)
            .on_select(move |st: &mut State| {
                st.series_menu = None;
                st.open_series(open_name.clone());
            }),
    );
    if any_unread {
        menu = menu.item(
            MenuItem::new(format!("Mark {} Read", read_paths.len()))
                .icon(&icons::CHECK)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    for p in &read_paths {
                        st.mark_read(p, true);
                    }
                }),
        );
    }
    if any_read {
        menu = menu.item(
            MenuItem::new(format!("Mark {} Unread", unread_paths.len()))
                .icon(&icons::CIRCLE)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    for p in &unread_paths {
                        st.mark_read(p, false);
                    }
                }),
        );
    }
    menu.item(
        MenuItem::new("Set Series…")
            .icon(&icons::LIBRARY)
            .on_select(move |st: &mut State| {
                st.series_menu = None;
                st.open_series_dialog(series_paths.clone());
            }),
    )
    .item(
        MenuItem::new("Track on AniList…")
            .icon(&icons::ANILIST)
            .on_select(move |st: &mut State| {
                st.series_menu = None;
                st.open_link_dialog(track_name.clone());
            }),
    )
    .item(
        MenuItem::new("Selected")
            .checked(selected)
            .on_select(move |st: &mut State| {
                st.series_menu = None;
                if !st.selected_series_keys.remove(&sel_key) {
                    st.selected_series_keys.insert(sel_key.clone());
                }
            }),
    )
    .separator()
    .item(
        MenuItem::new("Remove Series…")
            .icon(&icons::TRASH)
            .danger(true)
            .on_select(move |st: &mut State| {
                st.series_menu = None;
                st.confirm_action = Some(ConfirmAction::RemoveBooks(remove_paths.clone()));
            }),
    )
    .on_close(|st: &mut State| st.series_menu = None)
    .build(k, overlays)
}

fn selection_pill(label: String, k: &rune_kit::Kit) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(
            ghost_icon_button(&icons::CLOSE)
                .help("Clear Selection")
                .on_press(|st: &mut State| st.clear_selection())
                .build(k),
        )
        .child(Badge::new(label).build(k))
}

fn volume_batch_actions(
    all_selected: bool,
    visible_paths: Rc<[PathBuf]>,
    k: &rune_kit::Kit,
) -> El {
    let toggle_label = if all_selected {
        "Deselect All"
    } else {
        "Select All"
    };
    row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(
            Button::new(toggle_label)
                .icon(if all_selected {
                    &icons::CLOSE
                } else {
                    &icons::CIRCLE_CHECK
                })
                .control_size(rune_kit::ControlSize::Small)
                .skin(frosted_button_skin(k))
                .on_press(move |st: &mut State| {
                    if all_selected {
                        st.clear_selection();
                    } else {
                        for p in visible_paths.iter() {
                            st.selected_paths.insert(p.clone());
                        }
                    }
                })
                .build(k),
        )
        .child(
            Button::new("Set Series")
                .icon(&icons::GROUP_STACK)
                .control_size(rune_kit::ControlSize::Small)
                .skin(frosted_button_skin(k))
                .on_press(|st: &mut State| {
                    let paths: Vec<PathBuf> = st.selected_paths.iter().cloned().collect();
                    if !paths.is_empty() {
                        st.open_series_dialog(paths);
                    }
                })
                .build(k),
        )
        .child(
            ghost_icon_button(&icons::CHECK)
                .help("Mark Selected Read")
                .on_press(|st: &mut State| st.batch_mark_read(true))
                .build(k),
        )
        .child(
            ghost_icon_button(&icons::CIRCLE)
                .help("Mark Selected Unread")
                .on_press(|st: &mut State| st.batch_mark_read(false))
                .build(k),
        )
        .child(
            ghost_icon_button(&icons::TRASH)
                .variant(rune_kit::IconButtonVariant::GhostDanger)
                .help("Remove Selected…")
                .on_press(|st: &mut State| {
                    let paths: Vec<PathBuf> = st.selected_paths.iter().cloned().collect();
                    if !paths.is_empty() {
                        st.confirm_action = Some(ConfirmAction::RemoveBooks(paths));
                    }
                })
                .build(k),
        )
}

pub fn library_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_w: f32,
    k_rc: &Rc<rune_kit::Kit>,
) -> El {
    let k: &rune_kit::Kit = k_rc;
    let wide_header = pane_w >= 760.0;
    let mut search_bar = row()
        .key("library-search-scope")
        .gap(6.0)
        .center_y()
        .min_w(0.0)
        .child(
            TextInput::new(&s.search_edit)
                .leading_icon(&icons::SEARCH)
                .placeholder("Search manga & comics...")
                .width(if wide_header { Some(240.0) } else { None })
                .on_edit(|st: &mut State| &mut st.search_edit)
                .build(k),
        );
    if !wide_header {
        search_bar = search_bar.w_full();
    }
    if !s.search_edit.text.is_empty() {
        search_bar = search_bar.child(
            ghost_icon_button(&icons::CLOSE)
                .help("Clear Search")
                .on_press(|st: &mut State| st.search_edit = rune::TextEdit::default())
                .build(k),
        );
    }

    let filter_active = s.library_filter != LibraryFilter::All;
    let filter_icon = if filter_active {
        &icons::FILTER_ACTIVE
    } else {
        &icons::FILTER
    };
    let filter_btn = ghost_icon_button(filter_icon)
        .pressed(filter_active)
        .help(format!("Filter: {}", s.library_filter.label()))
        .on_press(|st: &mut State| {
            st.clear_selection();
            st.library_filter = st.library_filter.next();
            st.show_toast(format!("Filter: {}", st.library_filter.label()));
            st.schedule_save();
        })
        .build(k);

    let sort_mode_icon = match s.sort_by {
        SortBy::Title => &icons::SORT_ALPHA,
        SortBy::LastRead => &icons::CLOCK,
        SortBy::Progress => &icons::BAR_CHART,
        SortBy::DateAdded => &icons::CALENDAR,
    };
    let sort_mode_btn = ghost_icon_button(sort_mode_icon)
        .help(s.sort_by.label())
        .on_press(|st: &mut State| {
            st.sort_by = st.sort_by.next();
            st.schedule_save();
        })
        .build(k);

    let sort_dir_icon = if s.sort_asc {
        &icons::SORT_ASC
    } else {
        &icons::SORT_DESC
    };
    let sort_btn = ghost_icon_button(sort_dir_icon)
        .help(if s.sort_asc { "Ascending" } else { "Descending" })
        .on_press(|st: &mut State| {
            st.sort_asc = !st.sort_asc;
            st.schedule_save();
        })
        .build(k);

    let card_size_icon = match s.card_size {
        ruka_core::library::CardSize::Compact => &icons::GRID_COMPACT,
        ruka_core::library::CardSize::Medium => &icons::GRID,
        ruka_core::library::CardSize::Large | ruka_core::library::CardSize::ExtraLarge => {
            &icons::GRID_LARGE
        }
    };
    let card_size_btn = ghost_icon_button(card_size_icon)
        .help(format!("Card Size: {}", s.card_size.label()))
        .on_press(|st: &mut State| {
            st.card_size = st.card_size.next();
            st.show_toast(format!("Card Size: {}", st.card_size.label()));
            st.schedule_save();
        })
        .build(k);

    let import_files_btn = ghost_icon_button(&icons::PLUS)
        .help("Import CBZ Files")
        .on_press(|_: &mut State, tx: &mut Tx| {
            tx.open_files(import_cbz_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(paths)) = res {
                    st.import_files(paths);
                }
            });
        })
        .build(k);

    let add_folder_btn = ghost_icon_button(&icons::FOLDER_OPEN)
        .help("Add Library Folder")
        .on_press(|_: &mut State, tx: &mut Tx| {
            tx.open_folder(add_folder_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.scan_folder(path);
                }
            });
        })
        .build(k);

    let selecting_series = s.selected_series.is_none() && !s.selected_series_keys.is_empty();
    let total_count = out.map_or(0, |o| o.library.len());
    let lib_empty = total_count == 0;
    let importing = out.map_or(0, |o| o.import_in_flight);
    let mut left_slot = if selecting_series {
        let count = s.selected_series_keys.len();
        selection_pill(format!("{count} selected"), k)
    } else {
        row()
            .gap(8.0)
            .center_y()
            .min_w(0.0)
            .child(Badge::new(format!("{total_count} items")).build(k))
    };
    if !selecting_series && importing > 0 {
        left_slot = left_slot
            .child(Spinner::new().size(14.0).essential(true).build(k))
            .child(
                text(format!("Importing {importing}…"))
                    .font(k.ty.caption())
                    .color(k.c.text_muted),
            );
    }

    let controls = if selecting_series {
        let visible_series_keys: Rc<[String]> = s
            .query_cache
            .borrow()
            .series_groups
            .iter()
            .map(|g| canonical_series_key(&g.name))
            .collect();
        let all_selected = !visible_series_keys.is_empty()
            && visible_series_keys
                .iter()
                .all(|key| s.selected_series_keys.contains(key));
        let toggle_label = if all_selected {
            "Deselect All"
        } else {
            "Select All"
        };
        row()
            .gap(6.0)
            .center_y()
            .flex_wrap()
            .child(
                Button::new(toggle_label)
                    .icon(if all_selected {
                        &icons::CLOSE
                    } else {
                        &icons::CIRCLE_CHECK
                    })
                    .control_size(rune_kit::ControlSize::Small)
                    .skin(frosted_button_skin(k))
                    .on_press(move |st: &mut State| {
                        if all_selected {
                            st.clear_selection();
                        } else {
                            for key in visible_series_keys.iter() {
                                st.selected_series_keys.insert(key.clone());
                            }
                        }
                    })
                    .build(k),
            )
            .child(
                Button::new("Set Series")
                    .icon(&icons::GROUP_STACK)
                    .control_size(rune_kit::ControlSize::Small)
                    .skin(frosted_button_skin(k))
                    .on_press(|st: &mut State| {
                        let paths = collect_selected_series_paths(st);
                        if !paths.is_empty() {
                            st.open_series_dialog(paths);
                            st.clear_selection();
                        }
                    })
                    .build(k),
            )
            .child(
                ghost_icon_button(&icons::CHECK)
                    .help("Mark Selected Read")
                    .on_press(|st: &mut State| {
                        let paths = collect_selected_series_paths(st);
                        for p in &paths {
                            st.mark_read(p, true);
                        }
                        st.clear_selection();
                    })
                    .build(k),
            )
            .child(
                ghost_icon_button(&icons::CIRCLE)
                    .help("Mark Selected Unread")
                    .on_press(|st: &mut State| {
                        let paths = collect_selected_series_paths(st);
                        for p in &paths {
                            st.mark_read(p, false);
                        }
                        st.clear_selection();
                    })
                    .build(k),
            )
            .child(
                ghost_icon_button(&icons::TRASH)
                    .variant(rune_kit::IconButtonVariant::GhostDanger)
                    .help("Remove Selected Series…")
                    .on_press(|st: &mut State| {
                        let paths = collect_selected_series_paths(st);
                        if !paths.is_empty() {
                            st.confirm_action = Some(ConfirmAction::RemoveBooks(paths));
                        }
                    })
                    .build(k),
            )
    } else if lib_empty {
        row()
            .gap(4.0)
            .center_y()
            .child(import_files_btn)
            .child(add_folder_btn)
    } else {
        row()
            .gap(4.0)
            .center_y()
            .flex_wrap()
            .child(filter_btn)
            .child(sort_mode_btn)
            .child(sort_btn)
            .child(card_size_btn)
            .child(el().w(1.0).h(18.0).mx(4.0).fill(k.c.border_muted))
            .child(import_files_btn)
            .child(add_folder_btn)
    };

    // Keep the search bar centered inside the main pane on wide viewports, and stack cleanly
    // with wrapping controls on compact/mobile viewports so nothing overlaps or clips.
    let header_inner = if lib_empty {
        row()
            .w_full()
            .px(20.0)
            .py(12.0)
            .gap(12.0)
            .center_y()
            .child(left_slot.grow(1.0))
            .child(controls)
    } else if wide_header {
        row()
            .w_full()
            .px(20.0)
            .py(12.0)
            .gap(12.0)
            .center_y()
            .child(left_slot.grow(1.0))
            .child(search_bar)
            .child(row().grow(1.0).min_w(0.0).justify_end().child(controls))
    } else {
        col()
            .w_full()
            .px(16.0)
            .py(12.0)
            .gap(10.0)
            .child(search_bar)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(left_slot.grow(1.0))
                    .child(controls),
            )
    };
    let header = col()
        .w_full()
        .child(header_inner)
        .child(el().w_full().h(1.0).fill(k.c.border_muted));

    let Some(out) = out else {
        return col().w_full().h_full().child(header);
    };

    if let Some(series_name) = s.selected_series.as_deref() {
        return series_details_view(s, out, series_name, pane_w, k_rc);
    }

    let card_size = s.card_size;
    let card_cell = card_size.cell_size();

    let lib_ver = out.library.version();
    let prog_ver = if s.sort_by == SortBy::Title {
        0
    } else {
        s.progress_version
    };
    let (group_count, series_version): (usize, _) = {
        let mut cache = s.query_cache.borrow_mut();
        if cache.series_lib_version != lib_ver
            || cache.series_query != s.search_edit.text
            || cache.series_sort_by != s.sort_by
            || cache.series_sort_asc != s.sort_asc
            || cache.series_progress_version != prog_ver
            || cache.series_filter != s.library_filter
        {
            let mut built = out.library.series_groups_filtered(
                &s.search_edit.text,
                s.sort_asc,
                s.library_filter,
            );
            if s.sort_by != SortBy::Title {
                let sort_by = s.sort_by;
                let sort_asc = s.sort_asc;
                let group_ts = |g: &SeriesGroup, added: bool| -> u64 {
                    g.entry_indices
                        .iter()
                        .filter_map(|&i| out.library.get(i))
                        .filter_map(|e| s.progress_meta.get(&e.path))
                        .map(|m| {
                            if added {
                                m.date_added_epoch_secs
                            } else {
                                m.last_read_epoch_secs
                            }
                        })
                        .max()
                        .unwrap_or(0)
                };
                let group_pct = |g: &SeriesGroup| -> f32 {
                    if g.total_pages > 0 {
                        (g.read_pages as f32 / g.total_pages as f32).min(1.0)
                    } else {
                        0.0
                    }
                };
                built.sort_by(|a, b| {
                    let ord = match sort_by {
                        SortBy::Title => natural_cmp(&a.name, &b.name),
                        SortBy::LastRead => group_ts(a, false).cmp(&group_ts(b, false)),
                        SortBy::DateAdded => group_ts(a, true).cmp(&group_ts(b, true)),
                        SortBy::Progress => group_pct(a).total_cmp(&group_pct(b)),
                    };
                    let ord = if sort_asc { ord } else { ord.reverse() };
                    ord.then_with(|| natural_cmp(&a.name, &b.name))
                });
            }
            cache.series_groups = Rc::from(built);
            cache.series_lib_version = lib_ver;
            cache.series_query.clear();
            cache.series_query.push_str(&s.search_edit.text);
            cache.series_sort_by = s.sort_by;
            cache.series_sort_asc = s.sort_asc;
            cache.series_progress_version = prog_ver;
            cache.series_filter = s.library_filter;
        }
        (
            cache.series_groups.len(),
            (
                lib_ver,
                s.search_edit.text.as_str(),
                s.sort_by as u8,
                s.sort_asc,
                prog_ver,
                s.library_filter as u8,
                s.card_size as u8,
                s.selected_series_keys.len(),
            ),
        )
    };
    if group_count > 0 {
        let (cols, grid_w) = grid_metrics(pane_w, card_cell.0);
        let k_series = Rc::clone(k_rc);
        let grid = virtual_card_grid(
            "series-virtual-grid",
            group_count,
            card_cell,
            pane_w,
            series_version,
            |_st, g_idx| {
                let mut buf = StackKey::<32>::new();
                let _ = write!(&mut buf, "series-grid-tile-{g_idx}");
                Cow::Owned(buf.as_str().to_owned())
            },
            move |st, g_idx| {
                let (cw, ch) = card_size.cell_size();
                let group = {
                    let cache = st.query_cache.borrow();
                    cache.series_groups.get(g_idx).cloned()
                };
                let Some(group) = group else {
                    return el().w(cw).h(ch);
                };
                let Ok(out) = st.out.lock() else {
                    return el().w(cw).h(ch);
                };
                let vol_count = group.entry_indices.len();
                let badge = format!("{vol_count} vol");
                let sub = if vol_count == 1 {
                    "1 volume".to_owned()
                } else {
                    format!("{vol_count} volumes")
                };
                let progress = if group.total_pages > 0 && group.read_pages > 0 {
                    Some((group.read_pages as f32 / group.total_pages as f32).min(1.0))
                } else {
                    None
                };
                let completed = group.total_pages > 0 && group.read_pages >= group.total_pages;
                let cover = out.covers.get(&group.cover_path);
                let name = group.name.clone();
                let menu_name = group.name.clone();
                let sel_key = canonical_series_key(&group.name);
                let selected = st.selected_series_keys.contains(&sel_key);
                let mod_sel_key = sel_key.clone();
                let mut card_key = StackKey::<32>::new();
                let _ = write!(&mut card_key, "series-card-{g_idx}");
                let card_inner = el()
                    .key(card_key.as_str())
                    .w(cw)
                    .on_press_with(rune::Mods::CMD, move |app: &mut State| {
                        if !app.selected_series_keys.remove(&mod_sel_key) {
                            app.selected_series_keys.insert(mod_sel_key.clone());
                        }
                    })
                    .on_press(move |app: &mut State| {
                        if !app.selected_series_keys.is_empty() {
                            if !app.selected_series_keys.remove(&sel_key) {
                                app.selected_series_keys.insert(sel_key.clone());
                            }
                            return;
                        }
                        app.open_series(name.clone());
                    })
                    .on_secondary_press(move |app: &mut State, p, _| {
                        app.library_menu = None;
                        app.series_menu = Some((p, menu_name.clone()));
                    })
                    .child(media_card(
                        MediaCardProps {
                            title: &group.name,
                            subtitle: Some(&sub),
                            progress,
                            cover,
                            placeholder_color: None,
                            size: card_size,
                            selected,
                            badge: Some(&badge),
                            footer_pill: None,
                            completed,
                            missing: false,
                            linked: st.lookup_tracker_binding(&group.name).is_some(),
                        },
                        &k_series,
                    ));
                el().w(cw).child(card_inner)
            },
        );

        let mut grid_surface = col()
            .w_full()
            .min_h(0.0)
            .px(GRID_PAD_X)
            .py(GRID_PAD_Y)
            .items_center()
            .on_drag(move |st: &mut State, drag: &mut Drag, _tx| {
                // Desktop-only marquee selection: touch drags always scroll normally.
                if drag.touch() {
                    return;
                }
                match drag.phase {
                    Phase::Down => {
                        let additive = drag.press_mods.shift
                            || drag.press_mods.ctrl
                            || drag.press_mods.cmd;
                        if additive {
                            st.marquee_seed_series = st.selected_series_keys.clone();
                        } else {
                            st.marquee_seed_series.clear();
                        }
                        st.marquee = Some(MarqueeState {
                            scope: MarqueeScope::Series,
                            start: [drag.start_x, drag.start_y],
                            current: [drag.x, drag.y],
                            additive,
                            active: false,
                        });
                    }
                    Phase::Move => {
                        let Some(mut m) = st.marquee.filter(|m| m.scope == MarqueeScope::Series)
                        else {
                            return;
                        };
                        m.current = [drag.x, drag.y];
                        if !m.active && m.moved_enough() {
                            m.active = true;
                        }
                        if m.active {
                            let rect = m.rect();
                            let hit_indices = intersecting_grid_indices(
                                rect,
                                drag.w.max(pane_w),
                                group_count,
                                cols,
                                grid_w,
                                card_cell,
                            );
                            let mut next = if m.additive {
                                st.marquee_seed_series.clone()
                            } else {
                                Default::default()
                            };
                            let cache = st.query_cache.borrow();
                            for idx in hit_indices {
                                if let Some(g) = cache.series_groups.get(idx) {
                                    next.insert(canonical_series_key(&g.name));
                                }
                            }
                            st.selected_series_keys = next;
                        }
                        st.marquee = Some(m);
                    }
                    Phase::Up => {
                        if let Some(m) = st.marquee.take()
                            && drag.cancelled()
                            && m.scope == MarqueeScope::Series
                        {
                            st.selected_series_keys = std::mem::take(&mut st.marquee_seed_series);
                        } else {
                            st.marquee_seed_series.clear();
                        }
                    }
                }
            })
            .child(grid);

        if let Some(rect_el) = s.marquee.and_then(|m| marquee_overlay(m, MarqueeScope::Series, k)) {
            grid_surface = grid_surface.child(rect_el);
        }

        return col()
            .w_full()
            .h_full()
            .child(header)
            .child(scroll_view(ScrollSpec::default(), grid_surface, k));
    }

    let import_cta = Button::new("Import CBZ Files")
        .icon(&icons::PLUS)
        .on_press(|_: &mut State, tx: &mut Tx| {
            tx.open_files(import_cbz_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(paths)) = res {
                    st.import_files(paths);
                }
            });
        })
        .build(k);

    let folder_cta = Button::new("Add Folder")
        .icon(&icons::FOLDER_OPEN)
        .on_press(|_: &mut State, tx: &mut Tx| {
            tx.open_folder(add_folder_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.scan_folder(path);
                }
            });
        })
        .build(k);

    let empty_is_filtered = !out.library.is_empty();
    let empty_msg = if empty_is_filtered {
        "No manga match your search or filter"
    } else {
        "Import CBZ archives or add a manga folder to build your library"
    };
    let cta_row = if empty_is_filtered {
        let mut r = row().gap(8.0).flex_wrap().center();
        if !s.search_edit.text.trim().is_empty() {
            r = r.child(
                Button::new("Clear Search")
                    .icon(&icons::CLOSE)
                    .on_press(|st: &mut State| {
                        st.search_edit = rune::TextEdit::new("");
                    })
                    .build(k),
            );
        }
        if s.library_filter != LibraryFilter::All {
            r = r.child(
                Button::new("Reset Filter")
                    .icon(&icons::FILTER)
                    .on_press(|st: &mut State| {
                        st.library_filter = LibraryFilter::All;
                        st.schedule_save();
                    })
                    .build(k),
            );
        }
        r
    } else {
        row().gap(8.0).flex_wrap().center().child(import_cta).child(folder_cta)
    };

    col()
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
                .child(icon(if empty_is_filtered { &icons::SEARCH } else { &icons::LIBRARY }, 36.0).color(k.c.icon_faint))
                .child(
                    text(empty_msg)
                        .font(k.ty.body)
                        .color(k.c.text_muted),
                )
                .child(cta_row),
        )
}

fn collect_selected_series_paths(st: &State) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let cache = st.query_cache.borrow();
    if let Ok(out) = st.out.lock() {
        for g in cache.series_groups.iter() {
            if st.selected_series_keys.contains(&canonical_series_key(&g.name)) {
                for &idx in &g.entry_indices {
                    if let Some(e) = out.library.get(idx) {
                        paths.push(e.path.clone());
                    }
                }
            }
        }
    }
    paths
}

pub fn series_details_view(
    s: &State,
    out: &WorkerOut,
    series_name: &str,
    pane_w: f32,
    k_rc: &Rc<rune_kit::Kit>,
) -> El {
    let k: &rune_kit::Kit = k_rc;
    let group: Option<SeriesGroup> = out.library.series_group_by_name(series_name);

    let back_btn = ghost_icon_button(&icons::CHEVRON_LEFT)
        .help("Back to Library")
        .on_press(|st: &mut State| {
            st.clear_selection();
            st.selected_series = None;
        })
        .build(k);

    let binding = s.lookup_tracker_binding(series_name);
    let visible_vol_paths: Rc<[PathBuf]> = group
        .as_ref()
        .map(|g| {
            g.entry_indices
                .iter()
                .filter_map(|&i| out.library.get(i).map(|e| e.path.clone()))
                .collect()
        })
        .unwrap_or_default();
    let header_row = if !s.selected_paths.is_empty() {
        let all_selected = !visible_vol_paths.is_empty()
            && visible_vol_paths
                .iter()
                .all(|p| s.selected_paths.contains(p));
        row()
            .w_full()
            .px(20.0)
            .py(6.0)
            .gap(12.0)
            .center_y()
            .flex_wrap()
            .child(selection_pill(
                format!("{} selected", s.selected_paths.len()),
                k,
            ))
            .child(el().grow(1.0).min_w(0.0))
            .child(volume_batch_actions(all_selected, visible_vol_paths, k))
    } else {
        let mut r = row()
            .w_full()
            .px(20.0)
            .py(6.0)
            .gap(12.0)
            .center_y()
            .child(back_btn)
            .child(el().grow(1.0).min_w(0.0));
        if let Some(b) = binding {
            let fetched_at = out
                .tracker_details_fetched_at
                .get(&b.media_id)
                .copied()
                .unwrap_or(0);
            let age = format_cache_age(fetched_at, now_epoch_secs());
            let media_id = b.media_id;
            let refreshing = out.tracker_details_in_flight.contains(&media_id);
            r = r.child(
                ghost_icon_button(&icons::REFRESH)
                    .help(format!("Refresh from AniList (cached {age})"))
                    .disabled(refreshing)
                    .on_press(move |st: &mut State| st.force_refresh_series_details(media_id))
                    .build(k),
            );
        }
        r
    };
    let header = col()
        .w_full()
        .child(header_row)
        .child(el().w_full().h(1.0).fill(k.c.border_muted));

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

    let anilist_details = binding.and_then(|b| out.tracker_details.get(&b.media_id));
    let narrow = pane_w < 640.0;

    let read_pct = if group.total_pages > 0 {
        ((group.read_pages as f32 / group.total_pages as f32) * 100.0)
            .round()
            .min(100.0) as u32
    } else {
        0
    };

    // Author(s) from AniList when linked, falling back to local ComicInfo writer.
    let author_line = anilist_details
        .filter(|d| !d.authors.is_empty())
        .map(|d| d.authors.join(", "))
        .or_else(|| first_entry.and_then(|e| e.meta.writer.clone()));
    let subtitle = author_line.map(|a| format!("by {a}"));
    let meta_line = format!(
        "{} {} · {} pages · {read_pct}% read",
        group.entry_indices.len(),
        if group.entry_indices.len() == 1 {
            "volume"
        } else {
            "volumes"
        },
        group.total_pages,
    );

    // Structured fact chips separated cleanly from quiet genre pills.
    let mut facts: Vec<HeroFact> = Vec::new();
    let mut genres: Vec<String> = Vec::new();
    if let Some(d) = anilist_details {
        if let Some(score) = d.average_score {
            facts.push(HeroFact::new("Score", format!("{score}%")).with_star());
        }
        if let Some(st) = d.status.as_deref() {
            facts.push(HeroFact::new("Status", st));
        }
        if let Some(fmt) = d.format.as_deref() {
            facts.push(HeroFact::new("Format", fmt));
        }
        if let Some(start) = d.start_date.as_deref() {
            let range = match d.end_date.as_deref() {
                Some(end) => format!("{start} – {end}"),
                None if d.status.as_deref() == Some("Publishing") => format!("{start} – Now"),
                None => start.to_owned(),
            };
            facts.push(HeroFact::new("Dates", range));
        }
        if let Some(v) = d.volumes {
            facts.push(HeroFact::new("Volumes", v.to_string()));
        }
        if let Some(c) = d.chapters {
            facts.push(HeroFact::new("Chapters", c.to_string()));
        }
        genres = d.genres.clone();
    } else if let Some(meta) = first_entry.map(|e| &e.meta) {
        if let Some(pub_name) = meta.publisher.as_deref() {
            facts.push(HeroFact::new("Publisher", pub_name));
        }
        if let Some(year) = meta.year {
            facts.push(HeroFact::new("Year", year.to_string()));
        }
        if let Some(genre) = meta.genre.as_deref() {
            genres.push(genre.to_owned());
        }
    }

    // Dedicated expandable synopsis section.
    let synopsis_raw = anilist_details
        .and_then(|d| d.description.as_deref())
        .or_else(|| first_entry.and_then(|e| e.meta.summary.as_deref()));
    let synopsis_el = synopsis_raw.map(|summary| {
        let is_long = summary.chars().count() > 280;
        let expanded = s.synopsis_expanded;
        let mut syn_col = col().w_full().min_w(0.0).gap(8.0).child(
            if is_long && !expanded {
                text(summary)
                    .font(k.ty.body)
                    .color(k.c.text_muted)
                    .max_lines(4)
                    .wrap()
            } else {
                text(summary)
                    .font(k.ty.body)
                    .color(k.c.text_muted)
                    .wrap()
            },
        );
        if is_long {
            syn_col = syn_col.child(
                row().child(
                    Button::new(if expanded { "Show less" } else { "Read more" })
                        .icon(if expanded {
                            &icons::CHEVRON_UP
                        } else {
                            &icons::CHEVRON_DOWN
                        })
                        .control_size(rune_kit::ControlSize::Small)
                        .skin(frosted_button_skin(k))
                        .on_press(|st: &mut State| {
                            st.synopsis_expanded = !st.synopsis_expanded;
                        })
                        .build(k),
                ),
            );
        }
        syn_col
    });

    // Large, adaptive, cohesive action buttons with generous separation.
    let btn_size = hero_button_size(k);
    let mut actions: Vec<El> = Vec::new();
    if let Some(entry) = continue_entry {
        let label = if entry.last_page > 0 {
            format!("Continue (p.{})", entry.last_page + 1)
        } else {
            "Start Reading".to_owned()
        };
        let path = entry.path.clone();
        actions.push(
            Button::new(label)
                .icon(&icons::READER)
                .control_size(btn_size)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                .on_press(move |st: &mut State| st.open_cbz(path.clone()))
                .build(k),
        );
    }
    let link_name = series_name.to_owned();
    let tracker_btn_label = match binding {
        Some(b) => format!("AniList · {}", b.sync_unit.label()),
        None => "Track on AniList".to_owned(),
    };
    actions.push(
        Button::new(tracker_btn_label)
            .icon(&icons::ANILIST)
            .control_size(btn_size)
            .skin(frosted_button_skin(k))
            .on_press(move |st: &mut State| st.open_link_dialog(link_name.clone()))
            .build(k),
    );
    if let Some(b) = binding {
        let url = format!("https://anilist.co/manga/{}", b.media_id);
        actions.push(
            Button::new("Open on AniList")
                .icon(&icons::EXTERNAL_LINK)
                .control_size(btn_size)
                .skin(frosted_button_skin(k))
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    let _ = tx.open_url_redacted(&url);
                })
                .build(k),
        );
        if anilist_details.is_none() && out.tracker_details_in_flight.contains(&b.media_id) {
            actions.push(Spinner::new().size(16.0).essential(true).build(k));
        }
    }

    let hero = el().w_full().min_w(0.0).px(20.0).py(14.0).child(
        series_hero_card(
            SeriesHeroData {
                title: series_name,
                subtitle: subtitle.as_deref(),
                meta_line: Some(&meta_line),
                cover: out.covers.get(&group.cover_path),
                banner: binding.and_then(|b| out.anilist_banners.get(&b.media_id)),
                fallback_icon: &icons::LIBRARY,
                facts: &facts,
                genres: &genres,
                synopsis: synopsis_el,
                actions,
                narrow,
            },
            k,
        ),
    );

    let card_size = s.card_size;
    let card_cell = card_size.cell_size();
    let entry_indices: Rc<[usize]> = Rc::from(group.entry_indices);
    let entry_count = entry_indices.len();
    let grid_indices_key = Rc::clone(&entry_indices);
    let grid_indices_build = Rc::clone(&entry_indices);
    let k_vols = Rc::clone(k_rc);
    let grid = virtual_card_grid(
        "series-details-virtual-grid",
        entry_count,
        card_cell,
        pane_w,
        (
            out.library.version(),
            series_name,
            s.card_size as u8,
            s.selected_paths.len(),
        ),
        move |_st, pos| {
            let idx = grid_indices_key.get(pos).copied().unwrap_or(pos);
            let mut buf = StackKey::<32>::new();
            let _ = write!(&mut buf, "series-vol-tile-{idx}");
            Cow::Owned(buf.as_str().to_owned())
        },
        move |st, pos| {
            let (cw, ch) = card_size.cell_size();
            let Some(&idx) = grid_indices_build.get(pos) else {
                return el().w(cw).h(ch);
            };
            let Ok(out) = st.out.lock() else {
                return el().w(cw).h(ch);
            };
            let Some(entry) = out.library.get(idx) else {
                return el().w(cw).h(ch);
            };
            let exists = !out.missing_paths.contains(&entry.path);
            let completed = entry.page_count > 0 && entry.last_page + 1 >= entry.page_count;
            let sub = if !exists {
                "Missing file".to_owned()
            } else if entry.page_count == 0 {
                "Empty archive".to_owned()
            } else {
                format!("p.{} / {}", entry.last_page + 1, entry.page_count)
            };
            let progress = if entry.page_count > 1 && entry.last_page > 0 {
                Some((entry.last_page + 1) as f32 / entry.page_count as f32)
            } else {
                None
            };
            let path = entry.path.clone();
            let menu_path = path.clone();
            let selected = st.selected_paths.contains(&path);
            let mut card_key = StackKey::<32>::new();
            let _ = write!(&mut card_key, "series-vol-{idx}");
            el().w(cw).child(
                el().key(card_key.as_str())
                    .w(cw)
                    .on_press(move |app: &mut State| {
                        if !app.selected_paths.is_empty() {
                            if !app.selected_paths.remove(&path) {
                                app.selected_paths.insert(path.clone());
                            }
                            return;
                        }
                        app.open_cbz(path.clone());
                    })
                    .on_secondary_press(move |app: &mut State, p, _| {
                        app.series_menu = None;
                        app.library_menu = Some((p, menu_path.clone()));
                    })
                    .child(media_card(
                        MediaCardProps {
                            title: &entry.title,
                            subtitle: Some(&sub),
                            progress,
                            cover: out.covers.get(&entry.path),
                            placeholder_color: None,
                            size: card_size,
                            selected,
                            badge: None,
                            footer_pill: None,
                            completed,
                            missing: !exists,
                            linked: false,
                        },
                        &k_vols,
                    )),
            )
        },
    );

    let (cols, grid_w) = grid_metrics(pane_w, card_cell.0);
    let drag_indices = Rc::clone(&entry_indices);
    let mut vol_grid_surface = col()
        .w_full()
        .px(GRID_PAD_X)
        .py(8.0)
        .items_center()
        .on_drag(move |st: &mut State, drag: &mut Drag, _tx| {
            // Desktop-only marquee selection: touch drags always scroll normally.
            if drag.touch() {
                return;
            }
            match drag.phase {
                Phase::Down => {
                    let additive = drag.press_mods.shift
                        || drag.press_mods.ctrl
                        || drag.press_mods.cmd;
                    if additive {
                        st.marquee_seed_paths = st.selected_paths.clone();
                    } else {
                        st.marquee_seed_paths.clear();
                    }
                    st.marquee = Some(MarqueeState {
                        scope: MarqueeScope::Volumes,
                        start: [drag.start_x, drag.start_y],
                        current: [drag.x, drag.y],
                        additive,
                        active: false,
                    });
                }
                Phase::Move => {
                    let Some(mut m) = st.marquee.filter(|m| m.scope == MarqueeScope::Volumes)
                    else {
                        return;
                    };
                    m.current = [drag.x, drag.y];
                    if !m.active && m.moved_enough() {
                        m.active = true;
                    }
                    if m.active {
                        let hit = intersecting_grid_indices(
                            m.rect(),
                            drag.w.max(pane_w),
                            entry_count,
                            cols,
                            grid_w,
                            card_cell,
                        );
                        let mut next = if m.additive {
                            st.marquee_seed_paths.clone()
                        } else {
                            Default::default()
                        };
                        if let Ok(out) = st.out.lock() {
                            for pos in hit {
                                if let Some(&idx) = drag_indices.get(pos)
                                    && let Some(e) = out.library.get(idx)
                                {
                                    next.insert(e.path.clone());
                                }
                            }
                        }
                        st.selected_paths = next;
                    }
                    st.marquee = Some(m);
                }
                Phase::Up => {
                    if let Some(m) = st.marquee.take()
                        && drag.cancelled()
                        && m.scope == MarqueeScope::Volumes
                    {
                        st.selected_paths = std::mem::take(&mut st.marquee_seed_paths);
                    } else {
                        st.marquee_seed_paths.clear();
                    }
                }
            }
        })
        .child(grid);
    if let Some(rect_el) = s.marquee.and_then(|m| marquee_overlay(m, MarqueeScope::Volumes, k)) {
        vol_grid_surface = vol_grid_surface.child(rect_el);
    }

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(scroll_view(
            ScrollSpec::default(),
            col()
                .w_full()
                .child(hero)
                .child(
                    el().w_full().px(GRID_PAD_X).pt(12.0).pb(6.0).child(
                        text("Volumes")
                            .font(ruka_ui::shell::scaled_text_style(
                                k.ty.body_medium,
                                if k.touch_controls() { 17.0 } else { 15.0 },
                                if k.touch_controls() { 22.0 } else { 20.0 },
                                k,
                            ))
                            .color(k.c.text_base),
                    ),
                )
                .child(vol_grid_surface),
            k,
        ))
}

pub fn continue_reading_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_w: f32,
    k_rc: &Rc<rune_kit::Kit>,
) -> El {
    let k: &rune_kit::Kit = k_rc;
    let Some(out) = out else {
        return col().w_full().h_full();
    };

    let lib_ver = out.library.version();
    let prog_ver = s.progress_version;
    let cont_count = {
        let mut cache = s.query_cache.borrow_mut();
        if cache.continue_lib_version != lib_ver || cache.continue_progress_version != prog_ver {
            let mut items: Vec<(u64, usize)> = out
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
                    (ts, i)
                })
                .collect();
            items.sort_by_key(|a| std::cmp::Reverse(a.0));
            cache.continue_indices = Rc::from(items.into_iter().map(|(_, i)| i).collect::<Vec<_>>());
            cache.continue_lib_version = lib_ver;
            cache.continue_progress_version = prog_ver;
        }
        cache.continue_indices.len()
    };

    if cont_count == 0 {
        return col()
            .w_full()
            .h_full()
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

    let card_size = s.card_size;
    let card_cell = card_size.cell_size();
    let k_cont = Rc::clone(k_rc);
    let grid = virtual_card_grid(
        "continue-virtual-grid",
        cont_count,
        card_cell,
        pane_w,
        (lib_ver, prog_ver, s.card_size as u8, s.selected_paths.len()),
        |st, pos| {
            let idx = st
                .query_cache
                .borrow()
                .continue_indices
                .get(pos)
                .copied()
                .unwrap_or(pos);
            let mut buf = StackKey::<32>::new();
            let _ = write!(&mut buf, "continue-grid-tile-{idx}");
            Cow::Owned(buf.as_str().to_owned())
        },
        move |st, pos| {
            let (cw, ch) = card_size.cell_size();
            let Some(idx) = st.query_cache.borrow().continue_indices.get(pos).copied() else {
                return el().w(cw).h(ch);
            };
            let Ok(out) = st.out.lock() else {
                return el().w(cw).h(ch);
            };
            let Some(entry) = out.library.get(idx) else {
                return el().w(cw).h(ch);
            };
            let exists = !out.missing_paths.contains(&entry.path);
            let completed = entry.page_count > 0 && entry.last_page + 1 >= entry.page_count;
            let sub = if !exists {
                "Missing file".to_owned()
            } else if entry.page_count == 0 {
                "Empty archive".to_owned()
            } else {
                format!("p.{} / {}", entry.last_page + 1, entry.page_count)
            };
            let progress = if entry.page_count > 1 {
                Some(((entry.last_page + 1) as f32 / entry.page_count as f32).min(1.0))
            } else {
                None
            };
            let path = entry.path.clone();
            let menu_path = path.clone();
            let mod_path = path.clone();
            let selected = st.selected_paths.contains(&path);
            let mut card_key = StackKey::<32>::new();
            let _ = write!(&mut card_key, "continue-card-{idx}");
            el().w(cw).child(
                el().key(card_key.as_str())
                    .w(cw)
                    .on_press_with(rune::Mods::CMD, move |app: &mut State| {
                        if !app.selected_paths.remove(&mod_path) {
                            app.selected_paths.insert(mod_path.clone());
                        }
                    })
                    .on_press(move |app: &mut State| {
                        if !app.selected_paths.is_empty() {
                            if !app.selected_paths.remove(&path) {
                                app.selected_paths.insert(path.clone());
                            }
                            return;
                        }
                        app.open_cbz(path.clone());
                    })
                    .on_secondary_press(move |app: &mut State, p, _| {
                        app.series_menu = None;
                        app.library_menu = Some((p, menu_path.clone()));
                    })
                    .child(media_card(
                        MediaCardProps {
                            title: &entry.title,
                            subtitle: Some(&sub),
                            progress,
                            cover: out.covers.get(&entry.path),
                            placeholder_color: None,
                            size: card_size,
                            selected,
                            badge: None,
                            footer_pill: None,
                            completed,
                            missing: !exists,
                            linked: false,
                        },
                        &k_cont,
                    )),
            )
        },
    );

    let (cols, grid_w) = grid_metrics(pane_w, card_cell.0);
    let mut grid_surface = col()
        .w_full()
        .min_h(0.0)
        .px(GRID_PAD_X)
        .py(GRID_PAD_Y)
        .items_center()
        .on_drag(move |st: &mut State, drag: &mut Drag, _tx| {
            // Desktop-only marquee selection: touch drags always scroll normally.
            if drag.touch() {
                return;
            }
            match drag.phase {
                Phase::Down => {
                    let additive = drag.press_mods.shift
                        || drag.press_mods.ctrl
                        || drag.press_mods.cmd;
                    if additive {
                        st.marquee_seed_paths = st.selected_paths.clone();
                    } else {
                        st.marquee_seed_paths.clear();
                    }
                    st.marquee = Some(MarqueeState {
                        scope: MarqueeScope::Volumes,
                        start: [drag.start_x, drag.start_y],
                        current: [drag.x, drag.y],
                        additive,
                        active: false,
                    });
                }
                Phase::Move => {
                    let Some(mut m) = st.marquee.filter(|m| m.scope == MarqueeScope::Volumes)
                    else {
                        return;
                    };
                    m.current = [drag.x, drag.y];
                    if !m.active && m.moved_enough() {
                        m.active = true;
                    }
                    if m.active {
                        let hit = intersecting_grid_indices(
                            m.rect(),
                            drag.w.max(pane_w),
                            cont_count,
                            cols,
                            grid_w,
                            card_cell,
                        );
                        let mut next = if m.additive {
                            st.marquee_seed_paths.clone()
                        } else {
                            Default::default()
                        };
                        let cache = st.query_cache.borrow();
                        if let Ok(out) = st.out.lock() {
                            for pos in hit {
                                if let Some(&idx) = cache.continue_indices.get(pos)
                                    && let Some(e) = out.library.get(idx)
                                {
                                    next.insert(e.path.clone());
                                }
                            }
                        }
                        st.selected_paths = next;
                    }
                    st.marquee = Some(m);
                }
                Phase::Up => {
                    if let Some(m) = st.marquee.take()
                        && drag.cancelled()
                        && m.scope == MarqueeScope::Volumes
                    {
                        st.selected_paths = std::mem::take(&mut st.marquee_seed_paths);
                    } else {
                        st.marquee_seed_paths.clear();
                    }
                }
            }
        })
        .child(grid);
    if let Some(rect_el) = s.marquee.and_then(|m| marquee_overlay(m, MarqueeScope::Volumes, k)) {
        grid_surface = grid_surface.child(rect_el);
    }

    let mut root = col().w_full().h_full();
    if !s.selected_paths.is_empty() {
        let visible_cont_paths: Rc<[PathBuf]> = s
            .query_cache
            .borrow()
            .continue_indices
            .iter()
            .filter_map(|&i| out.library.get(i).map(|e| e.path.clone()))
            .collect();
        let all_selected = !visible_cont_paths.is_empty()
            && visible_cont_paths
                .iter()
                .all(|p| s.selected_paths.contains(p));
        root = root.child(
            col()
                .w_full()
                .child(
                    row()
                        .w_full()
                        .px(20.0)
                        .py(10.0)
                        .gap(12.0)
                        .center_y()
                        .flex_wrap()
                        .child(selection_pill(
                            format!("{} selected", s.selected_paths.len()),
                            k,
                        ))
                        .child(el().grow(1.0).min_w(0.0))
                        .child(volume_batch_actions(all_selected, visible_cont_paths, k)),
                )
                .child(el().w_full().h(1.0).fill(k.c.border_muted)),
        );
    }
    root.child(scroll_view(ScrollSpec::default(), grid_surface, k))
}

/// Render active library/series right-click context menus onto the top-level window `overlays`
/// layer so menus always float above every card, scroll view, toolbar, and sidebar.
pub fn render_library_overlays(
    s: &State,
    out: Option<&WorkerOut>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) {
    if let Some((anchor, ref path)) = s.library_menu {
        let exists = out.is_some_and(|o| !o.missing_paths.contains(path));
        let (last_page, page_count) = out
            .and_then(|o| o.library.get_by_path(path))
            .map_or((0, 0), |e| (e.last_page, e.page_count));
        let selected = s.selected_paths.contains(path);
        let _ = library_item_menu(
            "lib-card-menu-overlay".to_owned(),
            el().w(0.0).h(0.0),
            path,
            exists,
            last_page,
            page_count,
            selected,
            s.selected_paths.len(),
            Some(anchor),
            k,
            overlays,
        );
    } else if let Some((anchor, ref group_name)) = s.series_menu {
        let sel_key = canonical_series_key(group_name);
        let selected = s.selected_series_keys.contains(&sel_key);
        let mut group_paths = Vec::new();
        let mut any_unread = false;
        let mut any_read = false;
        if let Some(o) = out
            && let Some(group) = o.library.series_group_by_name(group_name)
        {
            for &i in &group.entry_indices {
                if let Some(e) = o.library.get(i) {
                    group_paths.push(e.path.clone());
                    let completed = e.page_count > 0 && e.last_page + 1 >= e.page_count;
                    if !completed {
                        any_unread = true;
                    }
                    if e.last_page > 0 {
                        any_read = true;
                    }
                }
            }
        }
        let all_selected_paths: Vec<PathBuf> = if selected && s.selected_series_keys.len() > 1 {
            let mut acc = Vec::new();
            let cache = s.query_cache.borrow();
            if let Some(o) = out {
                for g in cache.series_groups.iter() {
                    if s.selected_series_keys.contains(&canonical_series_key(&g.name)) {
                        for &i in &g.entry_indices {
                            if let Some(e) = o.library.get(i) {
                                acc.push(e.path.clone());
                            }
                        }
                    }
                }
            }
            acc
        } else {
            Vec::new()
        };
        let _ = series_group_menu(
            "series-menu-overlay".to_owned(),
            el().w(0.0).h(0.0),
            group_name.clone(),
            group_paths,
            any_unread,
            any_read,
            selected,
            s.selected_series_keys.len(),
            all_selected_paths,
            Some(anchor),
            k,
            overlays,
        );
    }
}

