//! Library card grid, context menus, series details, and continue reading views.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ruka_core::library::{LibraryFilter, SeriesGroup, SortBy};
use ruka_ui::icons;
use ruka_ui::primitives::{
    MediaCardProps, apply_frost, media_card, ruka_scrollbar_style, scroll_view,
};
use rune::{
    El, FileDialogOptions, GrowthSpec, PointerPress, ScrollSpec, Tx, col, el, icon, row, text,
};
use rune_kit::{
    Badge, Button, IconButton, MenuItem, ScrollBar, Spinner, TextInput, context_menu,
};

use crate::state::{ConfirmAction, State, WorkerOut};

#[allow(clippy::too_many_arguments)]
fn library_item_menu(
    menu_key: String,
    trigger: El,
    path: &Path,
    exists: bool,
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
                    .icon(&icons::EYE_OFF)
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

    context_menu(menu_key, trigger, anchor)
        .item(
            MenuItem::new("Open Volume")
                .icon(&icons::READER)
                .disabled(!exists)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.open_cbz(open_path.clone());
                }),
        )
        .item(
            MenuItem::new("Start from Beginning")
                .icon(&icons::REFRESH)
                .disabled(!exists)
                .on_select(move |st: &mut State| {
                    st.library_menu = None;
                    st.reset_book_progress(&restart_path);
                    st.open_cbz(restart_path.clone());
                }),
        )
        .item(
            MenuItem::new("Details…")
                .icon(&icons::READER)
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
                .icon(&icons::EYE_OFF)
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

fn series_group_menu(
    menu_key: String,
    trigger: El,
    group_name: String,
    paths: Vec<PathBuf>,
    anchor: Option<PointerPress>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    if anchor.is_none() {
        return el().child(trigger);
    }
    let open_name = group_name.clone();
    let read_paths = paths.clone();
    let unread_paths = paths.clone();
    let series_paths = paths.clone();
    let remove_paths = paths;
    context_menu(menu_key, trigger, anchor)
        .item(
            MenuItem::new("Open Series")
                .icon(&icons::LIBRARY)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    st.selected_series = Some(open_name.clone());
                }),
        )
        .item(
            MenuItem::new(format!("Mark {} Read", read_paths.len()))
                .icon(&icons::CHECK)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    for p in &read_paths {
                        st.mark_read(p, true);
                    }
                }),
        )
        .item(
            MenuItem::new(format!("Mark {} Unread", unread_paths.len()))
                .icon(&icons::EYE_OFF)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    for p in &unread_paths {
                        st.mark_read(p, false);
                    }
                }),
        )
        .item(
            MenuItem::new("Set Series…")
                .icon(&icons::LIBRARY)
                .on_select(move |st: &mut State| {
                    st.series_menu = None;
                    st.open_series_dialog(series_paths.clone());
                }),
        )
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

pub fn library_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_w: f32,
    k_rc: &Rc<rune_kit::Kit>,
    overlays: &mut Vec<El>,
) -> El {
    let k: &rune_kit::Kit = k_rc;
    let mut search_bar = row()
        .key("library-search-scope")
        .gap(4.0)
        .center_y()
        .child(
            TextInput::new(&s.search_edit)
                .leading_icon(&icons::SEARCH)
                .placeholder("Search CBZ library...")
                .width(Some(220.0))
                .on_edit(|st: &mut State| &mut st.search_edit)
                .build(k),
        );
    if !s.search_edit.text.is_empty() {
        search_bar = search_bar.child(
            IconButton::new(&icons::CLOSE)
                .help("Clear Search")
                .on_press(|st: &mut State| st.search_edit = rune::TextEdit::default())
                .build(k),
        );
    }

    let filter_btn = IconButton::new(&icons::FILTER)
        .pressed(s.library_filter != LibraryFilter::All)
        .help(format!("Filter: {}", s.library_filter.label()))
        .on_press(|st: &mut State| {
            st.library_filter = st.library_filter.next();
            st.show_toast(format!("Filter: {}", st.library_filter.label()));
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

    let card_size_btn = IconButton::new(&icons::GRID)
        .help(format!("Card Size: {}", s.card_size.label()))
        .on_press(|st: &mut State| {
            st.card_size = st.card_size.next();
            st.show_toast(format!("Card Size: {}", st.card_size.label()));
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
    let mut left_slot = row()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .child(Badge::new(format!("{total_count} items")).build(k));
    if importing > 0 {
        left_slot = left_slot
            .child(Spinner::new().size(14.0).essential(true).build(k))
            .child(
                text(format!("Importing {importing}…"))
                    .font(k.ty.caption())
                    .color(k.c.text_muted),
            );
    }

    let controls = row()
        .gap(4.0)
        .center_y()
        .child(filter_btn)
        .child(sort_mode_btn)
        .child(sort_btn)
        .child(card_size_btn)
        .child(el().w(1.0).h(16.0).mx(4.0).fill(k.c.border_muted))
        .child(import_files_btn)
        .child(add_folder_btn);

    // Keep the search bar geometrically centered inside the main pane on wide/standard viewports,
    // and stack cleanly when narrow so controls never collide or clip.
    let header = if pane_w >= 680.0 {
        row()
            .w_full()
            .px(20.0)
            .py(10.0)
            .gap(12.0)
            .center_y()
            .child(left_slot.grow(1.0))
            .child(search_bar)
            .child(row().grow(1.0).min_w(0.0).justify_end().child(controls))
    } else {
        col()
            .w_full()
            .px(16.0)
            .py(10.0)
            .gap(8.0)
            .child(row().w_full().center().child(search_bar))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(left_slot.grow(1.0))
                    .child(controls),
            )
    };

    let Some(out) = out else {
        return col().w_full().h_full().child(header);
    };

    if let Some(series_name) = s.selected_series.as_deref() {
        return series_details_view(s, out, series_name, k);
    }

    let card_size = s.card_size;
    let card_w = card_size.width();
    let card_cell = card_size.cell_size();

    if s.group_series {
        let lib_ver = out.library.version();
        let groups: Rc<[SeriesGroup]> = {
            let mut cache = s.query_cache.borrow_mut();
            if cache.series_lib_version != lib_ver
                || cache.series_query != s.search_edit.text
                || cache.series_sort_asc != s.sort_asc
                || cache.series_filter != s.library_filter
            {
                let built = out.library.series_groups_filtered(
                    &s.search_edit.text,
                    s.sort_asc,
                    s.library_filter,
                );
                cache.series_groups = Rc::from(built);
                cache.series_lib_version = lib_ver;
                cache.series_query.clear();
                cache.series_query.push_str(&s.search_edit.text);
                cache.series_sort_asc = s.sort_asc;
                cache.series_filter = s.library_filter;
            }
            Rc::clone(&cache.series_groups)
        };
        if !groups.is_empty() {
            let mut grid = row()
                .w_full()
                .px(20.0)
                .py(16.0)
                .gap(18.0)
                .wrap()
                .justify_center();
            for (g_idx, group) in groups.iter().enumerate() {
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
                let card_inner = el()
                    .key(format!("series-card-{g_idx}"))
                    .w(card_w)
                    .on_press(move |st: &mut State| st.selected_series = Some(name.clone()))
                    .on_secondary_press(move |st: &mut State, p, _| {
                        st.series_menu = Some((p, menu_name.clone()));
                    })
                    .child(media_card(
                        MediaCardProps {
                            title: &group.name,
                            subtitle: Some(&sub),
                            progress,
                            cover,
                            size: card_size,
                            selected: false,
                            badge: Some(&badge),
                            completed,
                            missing: false,
                        },
                        k,
                    ));
                let anchor = s
                    .series_menu
                    .as_ref()
                    .and_then(|(p, sn)| (sn == &group.name).then_some(*p));
                let card = if anchor.is_some() {
                    let group_paths: Vec<PathBuf> = group
                        .entry_indices
                        .iter()
                        .filter_map(|&i| out.library.get(i).map(|e| e.path.clone()))
                        .collect();
                    series_group_menu(
                        format!("series-menu-{g_idx}"),
                        card_inner,
                        group.name.clone(),
                        group_paths,
                        anchor,
                        k,
                        overlays,
                    )
                } else {
                    card_inner
                };
                grid = grid.child(card);
            }
            return col()
                .w_full()
                .h_full()
                .child(header)
                .child(scroll_view(ScrollSpec::default(), grid, k));
        }
    }

    let (item_count, grid_version) = {
        let lib_ver = out.library.version();
        let prog_ver = s.progress_version;
        let sort_uses_ts = matches!(s.sort_by, SortBy::LastRead | SortBy::DateAdded);
        let mut cache = s.query_cache.borrow_mut();
        if cache.lib_version != lib_ver
            || (sort_uses_ts && cache.progress_version != prog_ver)
            || cache.query != s.search_edit.text
            || cache.sort_by != s.sort_by
            || cache.sort_asc != s.sort_asc
            || cache.filter != s.library_filter
        {
            cache.indices = out.library.query_sorted(
                &s.search_edit.text,
                s.sort_by,
                s.sort_asc,
                s.library_filter,
                |p| {
                    s.progress_meta
                        .get(p)
                        .map_or((0, 0), |m| (m.last_read_epoch_secs, m.date_added_epoch_secs))
                },
            );
            cache.lib_version = lib_ver;
            cache.progress_version = prog_ver;
            cache.query.clear();
            cache.query.push_str(&s.search_edit.text);
            cache.sort_by = s.sort_by;
            cache.sort_asc = s.sort_asc;
            cache.filter = s.library_filter;
        }
        (
            cache.indices.len(),
            (
                lib_ver,
                if sort_uses_ts { prog_ver } else { 0 },
                s.search_edit.text.as_str(),
                cache.sort_by as u8,
                cache.sort_asc,
                cache.filter as u8,
            ),
        )
    };
    if item_count == 0 {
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
            apply_frost(
                row()
                    .w_full()
                    .px(20.0)
                    .py(8.0)
                    .gap(8.0)
                    .center_y()
                    .fill(k.c.surface_float)
                    .border(1.0, k.c.border_base),
                k,
            )
                .child(
                    text(format!("{} selected", s.selected_paths.len()))
                        .font(k.ty.small_medium)
                        .color(k.c.text_base),
                )
                .child(
                    IconButton::new(&icons::CIRCLE_CHECK)
                        .help("Select All Visible")
                        .on_press(|st: &mut State| {
                            let visible: Vec<usize> = st.query_cache.borrow().indices.clone();
                            if let Ok(out) = st.out.lock() {
                                for idx in visible {
                                    if let Some(e) = out.library.get(idx) {
                                        st.selected_paths.insert(e.path.clone());
                                    }
                                }
                            }
                        })
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::CHECK)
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
                    IconButton::new(&icons::LIBRARY)
                        .help("Set Series for Selected")
                        .on_press(|st: &mut State| {
                            let paths: Vec<PathBuf> = st.selected_paths.iter().cloned().collect();
                            if !paths.is_empty() {
                                st.open_series_dialog(paths);
                            }
                        })
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::TRASH)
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

    let k_grid = Rc::clone(k_rc);
    const GRID_GAP: f32 = 18.0;
    let avail_w = (pane_w - 40.0).max(card_w);
    let cols = (((avail_w + GRID_GAP) / (card_w + GRID_GAP)).floor() as usize).max(1);
    let grid_w = cols as f32 * card_w + (cols.saturating_sub(1)) as f32 * GRID_GAP;

    // Single native `El::virtual_grid` path for all library sizes:
    // - `items_center()` on the outer `col()` centers the grid horizontally with equal margins
    //   at every window size (no dead gap on the right, no vertical jump from `justify_center()`).
    // - `growth(GrowthSpec::default())` sits directly on `library-virtual-grid` per Rune's contract.
    // - `virtual_grid_cols(cols)` uses the target `pane_w` so toggling the sidebar snaps cleanly
    //   to the final column count once instead of reflowing repeatedly mid-animation.
    // - `VirtualFill::Eager` commits the mounted window atomically in one frame.
    root.child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(20.0)
            .py(16.0)
            .items_center()
            .scroll(ScrollSpec::default())
            .child(
                col()
                    .key("library-virtual-grid")
                    .w(grid_w)
                    .gap(GRID_GAP)
                    .growth(GrowthSpec::default())
                    .virtual_fill(rune::VirtualFill::Eager)
                    .virtual_keep_mounted_up_to(24)
                    .virtual_rows_version(grid_version)
                    .virtual_grid_cols(cols)
                    .virtual_grid::<State>(
                        item_count,
                        card_cell,
                        |st, pos| {
                            let idx = st.query_cache.borrow().indices.get(pos).copied().unwrap_or(pos);
                            Cow::Owned(format!("library-grid-tile-{idx}"))
                        },
                        move |st, pos| {
                            let (cw, ch) = card_size.cell_size();
                            let Some(idx) = st.query_cache.borrow().indices.get(pos).copied() else {
                                return el().w(cw).h(ch);
                            };
                            let Ok(out) = st.out.lock() else {
                                return el().w(cw).h(ch);
                            };
                            let Some(entry) = out.library.get(idx) else {
                                return el().w(cw).h(ch);
                            };
                            let path = entry.path.clone();
                            let exists = !out.missing_paths.contains(&path);
                            let completed = entry.page_count > 0
                                && entry.last_page + 1 >= entry.page_count;
                            let sub = if !exists {
                                "Missing file".to_owned()
                            } else {
                                match entry.series.as_deref() {
                                    Some(series) if !series.is_empty() && series != entry.title => {
                                        format!(
                                            "{series} · p.{}/{}",
                                            entry.last_page + 1,
                                            entry.page_count
                                        )
                                    }
                                    _ => format!(
                                        "p.{} / {}",
                                        entry.last_page + 1,
                                        entry.page_count
                                    ),
                                }
                            };
                            let progress = if entry.page_count > 1 && entry.last_page > 0 {
                                Some((entry.last_page + 1) as f32 / entry.page_count as f32)
                            } else {
                                None
                            };
                            let cover = out.covers.get(&entry.path);
                            let open_path = path.clone();
                            let menu_path = path.clone();
                            let selected = st.selected_paths.contains(&path);
                            let card_inner = el()
                                .key(format!("library-card-{idx}"))
                                .w(cw)
                                .on_press(move |app: &mut State| app.open_cbz(open_path.clone()))
                                .on_secondary_press(move |app: &mut State, p, _| {
                                    app.library_menu = Some((p, menu_path.clone()));
                                })
                                .child(media_card(
                                    MediaCardProps {
                                        title: &entry.title,
                                        subtitle: Some(&sub),
                                        progress,
                                        cover,
                                        size: card_size,
                                        selected,
                                        badge: None,
                                        completed,
                                        missing: !exists,
                                    },
                                    &k_grid,
                                ));
                            let anchor = st
                                .library_menu
                                .as_ref()
                                .and_then(|(p, mp)| (*mp == path).then_some(*p));
                            let mut tile_overlays = Vec::new();
                            let card = if anchor.is_some() {
                                library_item_menu(
                                    format!("lib-card-menu-{idx}"),
                                    card_inner,
                                    &path,
                                    exists,
                                    selected,
                                    st.selected_paths.len(),
                                    anchor,
                                    &k_grid,
                                    &mut tile_overlays,
                                )
                            } else {
                                el().w(cw).child(card_inner)
                            };
                            if tile_overlays.is_empty() {
                                card
                            } else {
                                el().w(cw).child(card).children(tile_overlays)
                            }
                        },
                    ),
            )
            .scroll_bar_styled(ruka_scrollbar_style(k)),
    )
}

pub fn series_details_view(
    s: &State,
    out: &WorkerOut,
    series_name: &str,
    k: &rune_kit::Kit,
) -> El {
    let group: Option<SeriesGroup> = out.library.series_group_by_name(series_name);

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

    let card_size = s.card_size;
    let card_w = card_size.width();
    let mut grid = row().w_full().px(20.0).py(12.0).gap(18.0).wrap();
    for idx in group.entry_indices {
        if let Some(entry) = out.library.get(idx) {
            let exists = !out.missing_paths.contains(&entry.path);
            let completed = entry.page_count > 0 && entry.last_page + 1 >= entry.page_count;
            let sub = if !exists {
                "Missing file".to_owned()
            } else {
                format!("p.{} / {}", entry.last_page + 1, entry.page_count)
            };
            let progress = if entry.page_count > 1 && entry.last_page > 0 {
                Some((entry.last_page + 1) as f32 / entry.page_count as f32)
            } else {
                None
            };
            let path = entry.path.clone();
            let card = el()
                .key(format!("series-vol-{idx}"))
                .w(card_w)
                .on_press(move |st: &mut State| st.open_cbz(path.clone()))
                .child(media_card(
                    MediaCardProps {
                        title: &entry.title,
                        subtitle: Some(&sub),
                        progress,
                        cover: out.covers.get(&entry.path),
                        size: card_size,
                        selected: false,
                        badge: None,
                        completed,
                        missing: !exists,
                    },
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
            k,
        ))
}

pub fn continue_reading_view(s: &State, out: Option<&WorkerOut>, k: &rune_kit::Kit) -> El {
    let Some(out) = out else {
        return col().w_full().h_full();
    };

    let lib_ver = out.library.version();
    let prog_ver = s.progress_version;
    let in_progress_indices: Vec<usize> = {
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
            cache.continue_indices = items.into_iter().map(|(_, i)| i).collect();
            cache.continue_lib_version = lib_ver;
            cache.continue_progress_version = prog_ver;
        }
        cache.continue_indices.clone()
    };

    if in_progress_indices.is_empty() {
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
    let card_w = card_size.width();
    let mut grid = row().w_full().px(20.0).py(16.0).gap(18.0).wrap();
    for idx in in_progress_indices {
        let Some(entry) = out.library.get(idx) else {
            continue;
        };
        let exists = !out.missing_paths.contains(&entry.path);
        let completed = entry.page_count > 0 && entry.last_page + 1 >= entry.page_count;
        let sub = if !exists {
            "Missing file".to_owned()
        } else {
            format!("p.{} / {}", entry.last_page + 1, entry.page_count)
        };
        let progress = if entry.page_count > 1 {
            Some(((entry.last_page + 1) as f32 / entry.page_count as f32).min(1.0))
        } else {
            None
        };
        let path = entry.path.clone();
        let card = el()
            .key(format!("continue-card-{idx}"))
            .w(card_w)
            .on_press(move |st: &mut State| st.open_cbz(path.clone()))
            .child(media_card(
                MediaCardProps {
                    title: &entry.title,
                    subtitle: Some(&sub),
                    progress,
                    cover: out.covers.get(&entry.path),
                    size: card_size,
                    selected: false,
                    badge: None,
                    completed,
                    missing: !exists,
                },
                k,
            ));
        grid = grid.child(card);
    }

    col()
        .w_full()
        .h_full()
        .child(scroll_view(ScrollSpec::default(), grid, k))
}

