//! Reader canvas view: single/double spreads, Webtoon `virtual_rows`, empty state,
//! backdrop color, lateral click zones/chevrons, and context menu.

use std::fmt::Write as _;
use std::sync::atomic::Ordering;

use ruka_core::input::{Action, shortcut_hint};
use ruka_core::persistence::now_epoch_secs;
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_ui::icons;
use ruka_ui::image_pipeline::page_el;
use ruka_ui::primitives::{StackKey, apply_frost, ruka_scrollbar_style};
use ruka_ui::theme::backdrop_color;
use rune::{
    Anim, Cursor, Curve, Easing, El, GrowthSpec, Image, MagnifyEvent, ScrollSpec, SurfaceFit,
    Transition, Tx, col, el, icon, row, text,
};
use rune_kit::zoom_pan::ZoomPanView;
use rune_kit::{Button, Callout, Canvas, MenuItem, ScrollBar, Slider, Spinner, context_menu};

use crate::state::{ReaderCmd, State, WorkerOut};

/// Natural pixel dimensions for a single page or side-by-side spread.
pub fn reader_content_size(left: Option<&Image>, right: Option<&Image>) -> [f32; 2] {
    let dim = |img: Option<&Image>| -> Option<[f32; 2]> {
        img.and_then(Image::size)
            .map(|[w, h]| [w.max(1) as f32, h.max(1) as f32])
    };
    reader_content_size_with_dims(dim(left), dim(right))
}

/// Natural pixel dimensions using resolved image or header-probed dimensions.
pub fn reader_content_size_with_dims(left: Option<[f32; 2]>, right: Option<[f32; 2]>) -> [f32; 2] {
    let [lw, lh] = left.unwrap_or([800.0, 1200.0]);
    if let Some([rw, rh]) = right {
        let h = lh.max(rh);
        let lw_s = lw * (h / lh);
        let rw_s = rw * (h / rh);
        [lw_s + 4.0 + rw_s, h]
    } else {
        [lw, lh]
    }
}

/// Map a Ruka [`FitMode`] directly onto a native [`ZoomPanView`].
pub fn fit_mode_view(fit: FitMode, content: [f32; 2], pane: [f32; 2]) -> ZoomPanView {
    let cw = content[0].max(1.0);
    let ch = content[1].max(1.0);
    let pw = pane[0].max(1.0);
    let ph = pane[1].max(1.0);
    match fit {
        FitMode::FitPage => ZoomPanView::Fit,
        FitMode::FitWidth => ZoomPanView::Held {
            scale: (pw / cw).clamp(0.25, 8.0),
            pan: [0.0, 0.0],
        },
        FitMode::FitHeight => ZoomPanView::Held {
            scale: (ph / ch).clamp(0.25, 8.0),
            pan: [0.0, 0.0],
        },
        FitMode::Original => ZoomPanView::Held {
            scale: 1.0,
            pan: [0.0, 0.0],
        },
    }
}

pub fn reader_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_size: [f32; 2],
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) -> El {
    let bg = backdrop_color(s.reader_backdrop, k);
    let Some(out) = out else {
        return el().w_full().h_full().fill(bg);
    };
    if let Some(err) = out.error.as_deref() {
        return col()
            .w_full()
            .h_full()
            .fill(bg)
            .center()
            .px(24.0)
            .child(
                el().max_w(460.0).child(
                    Callout::danger()
                        .title("Could not open archive")
                        .description(err)
                        .build(k),
                ),
            );
    }
    if out.page_count == 0 {
        if out.active_path.is_some() && !out.archive_loaded {
            return col()
                .w_full()
                .h_full()
                .fill(bg)
                .center()
                .child(Spinner::new().size(24.0).essential(true).build(k));
        }
        let msg = if out.active_path.is_some() {
            "No pages found in archive"
        } else {
            "No CBZ loaded"
        };
        return col()
            .w_full()
            .h_full()
            .fill(bg)
            .center()
            .child(
                text(msg)
                    .key("reader-empty-state")
                    .font(k.ty.body)
                    .color(k.c.text_muted),
            );
    }

    let canvas = if s.direction == ReadingDirection::VerticalScroll {
        let zoom = s.webtoon_zoom.clamp(0.5, 4.0);
        let zoom_version = (zoom * 100.0).round() as u32;
        let base_w = (pane_size[0] - 2.0 * s.webtoon_padding).max(200.0);
        let zoomed_w = (base_w * zoom).max(160.0);
        let estimated_h = (zoomed_w * 1.4).clamp(320.0, 4800.0);
        let gap = if s.webtoon_gapless { 0.0 } else { 8.0 };
        let heights_version = (
            out.dims_version,
            zoom_version,
            s.webtoon_padding.to_bits(),
            s.webtoon_gapless,
            pane_size[0].to_bits(),
        );
        let caption_font = k.ty.caption();
        let muted_color = k.c.text_muted;
        let rows_col = col()
            .key("reader-webtoon-rows")
            .growth(GrowthSpec::default())
            .virtual_fill(rune::VirtualFill::Eager)
            .virtual_rows_key_with::<State>(
                out.page_count,
                estimated_h,
                |_, i, emit| {
                    let mut buf = StackKey::<22>::new();
                    let _ = write!(&mut buf, "page-{i}");
                    emit(buf.as_str());
                },
                move |st, i| {
                    // Keep row building strictly pure: no state mutations or worker sends here.
                    let (img, dims) = st
                        .out
                        .lock()
                        .ok()
                        .map(|o| {
                            let img = o.pages.get(&i).cloned();
                            let dims = img
                                .as_ref()
                                .and_then(Image::size)
                                .or_else(|| o.probed_dims.get(&i).map(|&(w, h)| [w, h]));
                            (img, dims)
                        })
                        .unwrap_or((None, None));
                    let pad = st.webtoon_padding;
                    let gap = if st.webtoon_gapless { 0.0 } else { 8.0 };
                    let row_w = ((pane_size[0] - 2.0 * pad).max(160.0)
                        * st.webtoon_zoom.clamp(0.5, 4.0))
                    .max(160.0);
                    let row_h = dims.map_or(estimated_h, |[w, h]| {
                        (row_w * (h.max(1) as f32 / w.max(1) as f32)).max(64.0)
                    });
                    if let Some(img) = img {
                        img.warm();
                        el().w_full().center().px(pad).pb(gap).child(
                            el().w(row_w)
                                .h(row_h)
                                .pixels_fit(img.pixels(), SurfaceFit::Fit),
                        )
                    } else {
                        el().w_full().h(row_h).pb(gap).center().child(
                            text(format!("Page {}", i + 1))
                                .font(caption_font)
                                .color(muted_color),
                        )
                    }
                },
            )
            .virtual_row_heights::<State, _>(move |st, i| {
                let dims = st.out.lock().ok().and_then(|o| {
                    o.probed_dims
                        .get(&i)
                        .copied()
                        .or_else(|| o.pages.get(&i).and_then(Image::size).map(|[w, h]| (w, h)))
                });
                dims.map(|(w, h)| {
                    (zoomed_w * (h.max(1) as f32 / w.max(1) as f32)).max(64.0) + gap
                })
            })
            .virtual_row_heights_version(heights_version)
            .virtual_rows_version(zoom_version)
            .virtual_overscan(1.0, 0.25)
            .on_visible_rows(|st: &mut State, range| {
                if range.is_empty() || st.pending_webtoon_scroll_page.get().is_some() {
                    return false;
                }
                let top = range.start;
                let (updated, missing_visible, completed_path) = {
                    let Ok(mut out) = st.out.lock() else {
                        return false;
                    };
                    if out.page_count == 0 {
                        return false;
                    }
                    let target = top.min(out.page_count - 1);
                    let win_end = range.end.saturating_add(2).min(out.page_count);
                    let missing = (target..win_end).any(|idx| {
                        !out.pages.contains_key(&idx) && !out.failed_pages.contains(&idx)
                    });
                    let reached_end = range.end >= out.page_count;
                    let completed = if reached_end && !st.incognito {
                        out.active_path.clone()
                    } else {
                        None
                    };
                    let saved_page = if reached_end { out.page_count - 1 } else { target };
                    let changed = if target != out.current_page {
                        out.current_page = target;
                        let path = out.active_path.clone();
                        if let Some(ref p) = path
                            && !st.incognito
                        {
                            out.library.set_progress(p, saved_page);
                        }
                        Some((path, saved_page))
                    } else {
                        None
                    };
                    (changed, missing, completed)
                };
                if missing_visible
                    && (st.last_webtoon_prefetch.swap(top, Ordering::Relaxed) != top
                        || !st.out.lock().is_ok_and(|o| o.pages.contains_key(&top)))
                    && let Some(tx) = &st.reader_tx
                {
                    let _ = tx.send(ReaderCmd::LoadWindow(top));
                }
                let mut changed = false;
                if let Some((path, target)) = updated {
                    if !st.incognito
                        && let Some(p) = path
                    {
                        let now = now_epoch_secs();
                        let entry = st.progress_meta.entry(p).or_default();
                        if entry.started_at_epoch_secs == 0 {
                            entry.started_at_epoch_secs = now;
                        }
                        entry.last_page = target;
                        entry.last_read_epoch_secs = now;
                        st.progress_version = st.progress_version.wrapping_add(1);
                        st.schedule_save();
                    }
                    changed = true;
                }
                if let Some(p) = completed_path {
                    st.on_book_completed(&p);
                }
                changed
            });
        let rows_col = if zoom > 1.01 {
            rows_col.w(zoomed_w + 2.0 * s.webtoon_padding)
        } else {
            rows_col.w_full()
        };
        let mut scroller = col()
            .key("reader-webtoon-scroll")
            .w_full()
            .h_full()
            .min_h(0.0);
        if zoom > 1.01 {
            scroller = scroller.scroll_xy();
        } else {
            scroller = scroller.scroll(ScrollSpec::default());
        }
        let scroller = scroller
            .child(rows_col)
            .scroll_bar_styled(ruka_scrollbar_style(k))
            .on_magnify(|st: &mut State, ev: MagnifyEvent, tx: &mut Tx| {
                if !ev.delta.is_finite() {
                    return false;
                }
                if ev.delta != 0.0 {
                    let factor = (1.0 + ev.delta).clamp(0.5, 2.0);
                    if st.set_webtoon_zoom(st.webtoon_zoom * factor) {
                        tx.instant();
                    }
                }
                true
            });
        if zoom > 1.01 {
            scroller.cursor(Cursor::Grab)
        } else {
            scroller
        }
    } else {
        let narrow = s.viewport_narrow.load(Ordering::Relaxed);
        let plan = s.build_spread_plan(out, narrow);
        let (left_idx, right_idx) = plan.pair_for(out.current_page);
        let left_img = left_idx.and_then(|idx| out.pages.get(&idx));
        let right_img = right_idx.and_then(|idx| out.pages.get(&idx));
        if left_img.is_none() && right_img.is_none() {
            let failed_page = left_idx
                .filter(|i| out.failed_pages.contains(i))
                .or_else(|| right_idx.filter(|i| out.failed_pages.contains(i)));
            if let Some(page) = failed_page {
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .center()
                    .px(24.0)
                    .child(
                        el().max_w(420.0).child(
                            Callout::danger()
                                .title(format!("Failed to load page {}", page + 1))
                                .description("The archive entry could not be decoded or read.")
                                .action(
                                    Button::new("Retry")
                                        .icon(&icons::REFRESH)
                                        .on_press(move |st: &mut State| st.retry_page(page))
                                        .build(k),
                                )
                                .build(k),
                        ),
                    )
            } else {
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .center()
                    .gap(8.0)
                    .cursor(Cursor::Progress)
                    .child(Spinner::new().size(28.0).essential(true).build(k))
                    .child(
                        text("Loading page…")
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    )
            }
        } else {
            // Key the spread container by `(left_idx, right_idx)` using a zero-alloc stack buffer
            // so turning pages mounts the new spread immediately at its exact final scale.
            let mut spread_key = StackKey::<48>::new();
            let _ = write!(&mut spread_key, "reader-spread-{left_idx:?}-{right_idx:?}");
            let mut r = row()
                .key(spread_key.as_str())
                .w_full()
                .h_full()
                .gap(4.0);
            if s.slide_dir != 0.0 && !s.reduced_motion.load(Ordering::Relaxed) {
                r = r
                    .transition(Transition::asymmetric(
                        Transition::offset(s.slide_dir * pane_size[0] * 0.12, 0.0),
                        Transition::none(),
                    ))
                    .transition_motion(Curve::tween(0.14, Easing::EASE_OUT), Anim::INSTANT);
            } else {
                r = r.transition(Transition::none());
            }
            if let Some(img) = left_img {
                r = r.child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .child(page_el(img, FitMode::FitPage).key("reader-page-left")),
                );
            }
            if let Some(img) = right_img {
                r = r.child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .child(page_el(img, FitMode::FitPage).key("reader-page-right")),
                );
            }
            let dim_of = |idx: Option<usize>, img: Option<&Image>| -> Option<[f32; 2]> {
                img.and_then(Image::size)
                    .or_else(|| idx.and_then(|i| out.probed_dims.get(&i).map(|&(w, h)| [w, h])))
                    .map(|[w, h]| [w.max(1) as f32, h.max(1) as f32])
            };
            let content_size =
                reader_content_size_with_dims(dim_of(left_idx, left_img), dim_of(right_idx, right_img));
            let canvas = Canvas::new(|st: &mut State| &mut st.zoom_pan, content_size, r)
                .key("reader-zoom-canvas")
                .grows(true)
                .padding(0.0)
                .min_scale(0.25)
                .max_scale(8.0)
                .label("Reader Canvas")
                .build(&s.zoom_pan, pane_size);
            if !s.zoom_pan.fitted() {
                canvas.cursor(Cursor::Grab)
            } else {
                canvas
            }
        }
    };

    let trigger = canvas.on_secondary_press(|st: &mut State, p, _| st.reader_menu = Some(p));

    let menu_trigger = if s.reader_menu.is_some() {
        let is_webtoon = s.direction == ReadingDirection::VerticalScroll;
        let has_prev_vol = out
            .active_path
            .as_deref()
            .and_then(|p| out.library.adjacent_volume(p, false))
            .is_some();
        let has_next_vol = out
            .active_path
            .as_deref()
            .and_then(|p| out.library.adjacent_volume(p, true))
            .is_some();
        let is_bookmarked = s.bookmarks.contains(&out.current_page);
        let mut menu = context_menu("reader-menu", trigger, s.reader_menu).item(
            MenuItem::new("Bookmark Page")
                .icon(if is_bookmarked {
                    &icons::BOOKMARK_FILLED
                } else {
                    &icons::BOOKMARK
                })
                .checked(is_bookmarked)
                .shortcut(shortcut_hint(Action::ToggleBookmark, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.toggle_bookmark();
                }),
        );
        if let Some(prev) = s
            .jump_history
            .filter(|&p| p < out.page_count && p != out.current_page)
        {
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
        menu = menu
            .item(
                MenuItem::new("Bookmarks…")
                    .icon(&icons::LIST)
                    .shortcut(shortcut_hint(Action::ToggleBookmarksDrawer, s.input_mode))
                    .on_select(|st: &mut State| {
                        st.reader_menu = None;
                        st.set_bookmarks_drawer_open(true);
                    }),
            )
            .separator()
            .item(
                MenuItem::new("Incognito Mode")
                    .icon(if s.incognito {
                        &icons::EYE_OFF
                    } else {
                        &icons::EYE
                    })
                    .checked(s.incognito)
                    .shortcut(shortcut_hint(Action::ToggleIncognito, s.input_mode))
                    .on_select(|st: &mut State| {
                        st.reader_menu = None;
                        st.toggle_incognito();
                    }),
            )
            .item(
                MenuItem::new("Reader Info")
                    .icon(&icons::INFO)
                    .shortcut(shortcut_hint(Action::ShowReaderInfo, s.input_mode))
                    .on_select(|st: &mut State| {
                        st.reader_menu = None;
                        st.show_reader_info();
                    }),
            )
            .separator();
        if is_webtoon {
            menu = menu
                .item(
                    MenuItem::new("Gapless Strip")
                        .icon(if s.webtoon_gapless {
                            &icons::STRIP_GAPLESS
                        } else {
                            &icons::STRIP_SPACED
                        })
                        .checked(s.webtoon_gapless)
                        .on_select(|st: &mut State| {
                            st.reader_menu = None;
                            st.toggle_webtoon_gapless();
                        }),
                )
                .item(
                    MenuItem::new(format!("Side Padding: {} px", s.webtoon_padding.round() as i32))
                        .icon(&icons::PADDING_X)
                        .on_select(|st: &mut State| {
                            st.reader_menu = None;
                            st.cycle_webtoon_padding();
                        }),
                );
        } else {
            menu = menu
                .item(
                    MenuItem::new("Double-Page Spread")
                        .icon(if s.double_spread {
                            &icons::SPREAD
                        } else {
                            &icons::SINGLE_PAGE
                        })
                        .checked(s.double_spread)
                        .shortcut(shortcut_hint(Action::ToggleDoubleSpread, s.input_mode))
                        .on_select(|st: &mut State| {
                            st.reader_menu = None;
                            st.toggle_double_spread();
                        }),
                )
                .item(
                    MenuItem::new(
                        s.spread_override_for(out.active_path.as_deref(), out.current_page)
                            .label(),
                    )
                    .icon(&icons::SPREAD)
                    .shortcut(shortcut_hint(Action::CycleSpreadOverride, s.input_mode))
                    .on_select(|st: &mut State| {
                        st.reader_menu = None;
                        st.cycle_spread_override();
                    }),
                )
                .item(
                    MenuItem::new(format!("Fit: {}", s.fit.label()))
                        .icon(&icons::FIT)
                        .shortcut(shortcut_hint(Action::CycleFit, s.input_mode))
                        .on_select_tx(|st: &mut State, tx: &mut Tx| {
                            st.reader_menu = None;
                            let next = st.fit.next();
                            st.apply_fit_mode(next, tx);
                            st.show_toast(next.label());
                            st.schedule_save();
                        }),
                );
        }
        menu = menu.item(
            MenuItem::new(format!("Mode: {}", s.direction.label()))
                .icon(match s.direction {
                    ReadingDirection::RightToLeft => &icons::DIR_RTL,
                    ReadingDirection::LeftToRight => &icons::DIR_LTR,
                    ReadingDirection::VerticalScroll => &icons::VERTICAL_SCROLL,
                })
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.set_direction(st.direction.next());
                }),
        );
        if has_prev_vol || has_next_vol {
            menu = menu.separator();
            if has_prev_vol {
                menu = menu.item(
                    MenuItem::new("Previous Volume")
                        .icon(&icons::CHEVRON_LEFT)
                        .shortcut(shortcut_hint(Action::PrevVolume, s.input_mode))
                        .on_select(|st: &mut State| {
                            st.reader_menu = None;
                            st.step_volume(false);
                        }),
                );
            }
            if has_next_vol {
                menu = menu.item(
                    MenuItem::new("Next Volume")
                        .icon(&icons::CHEVRON_RIGHT)
                        .shortcut(shortcut_hint(Action::NextVolume, s.input_mode))
                        .on_select(|st: &mut State| {
                            st.reader_menu = None;
                            st.step_volume(true);
                        }),
                );
            }
        }
        menu.on_close(|st: &mut State| st.reader_menu = None)
            .build(k, overlays)
    } else {
        trigger
    };

    // Frosted glass backdrop (`layered.fill(bg)`), lateral click zones, and floating scrubber
    // pill stay 100% stationary because only the keyed spread inside `Canvas` transitions.
    let mut layered = el()
        .w_full()
        .h_full()
        .fill(bg)
        .grow(1.0)
        .clip_soft(0.0)
        .child(menu_trigger.w_full().h_full());
    if s.direction != ReadingDirection::VerticalScroll && s.zoom_pan.fitted() {
        let rtl = s.direction == ReadingDirection::RightToLeft;
        let zone_w = (pane_size[0] * 0.22).clamp(56.0, 220.0);
        let left_zone = k.apply_interaction_motion(
            el().key("reader-turn-left")
                .hover_group()
                .w(zone_w)
                .h_full()
                .center_y()
                .pl(16.0)
                .cursor(Cursor::Pointer)
                .hover_fill(k.c.surface_float.alpha(0.18))
                .on_press(move |st: &mut State| st.turn_page(rtl))
                .child(
                    icon(&icons::CHEVRON_LEFT, 22.0)
                        .color(k.c.icon_base)
                        .group_opacity(0.0, 0.85)
                        .token_motion(k.motion.overlay),
                ),
        );
        let right_zone = k.apply_interaction_motion(
            el().key("reader-turn-right")
                .hover_group()
                .w(zone_w)
                .h_full()
                .center_y()
                .justify_end()
                .pr(16.0)
                .cursor(Cursor::Pointer)
                .hover_fill(k.c.surface_float.alpha(0.18))
                .on_press(move |st: &mut State| st.turn_page(!rtl))
                .child(
                    icon(&icons::CHEVRON_RIGHT, 22.0)
                        .color(k.c.icon_base)
                        .group_opacity(0.0, 0.85)
                        .token_motion(k.motion.overlay),
                ),
        );
        layered = layered
            .child(
                row()
                    .w_full()
                    .h_full()
                    .absolute(0.0, 0.0)
                    .justify_between()
                    .child(left_zone)
                    .child(right_zone),
            )
            // Bubble trackpad/touchscreen pinch-to-zoom from the lateral click zones
            // directly into rune_kit's native ZoomPan handler.
            .on_magnify(|st: &mut State, ev: MagnifyEvent, tx: &mut Tx| {
                st.zoom_pan.handle_magnify(ev, tx)
            });
    }
    if out.page_count > 1 {
        let rtl = s.direction == ReadingDirection::RightToLeft;
        let total = out.page_count as f32;
        let page_1based = (out.current_page + 1).min(out.page_count);
        let slider_val = if rtl {
            (out.page_count + 1 - page_1based) as f32
        } else {
            page_1based as f32
        };
        let total_pages = out.page_count;
        let slider = Slider::new("reader-page-slider", slider_val)
            .range(1.0..=total)
            .step(1.0)
            .hide_label()
            .label("Page")
            .value_text(format!("Page {page_1based} of {total_pages}"))
            .fill()
            .on_change(move |st: &mut State, val, _| {
                if !val.is_finite() {
                    return;
                }
                let raw = val.round().clamp(1.0, total_pages as f32) as usize;
                let page = if rtl { total_pages + 1 - raw } else { raw };
                st.jump_to_page(page.saturating_sub(1));
            })
            .build(k);
        let (lead_label, trail_label) = if rtl {
            (
                format!("{total_pages}"),
                format!("{page_1based}"),
            )
        } else {
            (
                format!("{page_1based}"),
                format!("{total_pages}"),
            )
        };
        let is_bookmarked = s.bookmarks.contains(&out.current_page);
        let bm_toggle = ruka_ui::primitives::ghost_icon_button(if is_bookmarked {
            &icons::BOOKMARK_FILLED
        } else {
            &icons::BOOKMARK
        })
        .help(if is_bookmarked {
            "Remove Bookmark"
        } else {
            "Bookmark Page"
        })
        .pressed(is_bookmarked)
        .on_press(|st: &mut State| st.toggle_bookmark())
        .build(k);

        let mut tick_overlay = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert();
        if !s.bookmarks.is_empty() && total_pages > 1 {
            let max_idx = (total_pages - 1) as f32;
            for &bm in s.bookmarks.iter().take(24) {
                let frac = (bm as f32 / max_idx).clamp(0.0, 1.0);
                let pos = if rtl { 1.0 - frac } else { frac };
                let tick_row = row()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .w_full()
                    .h_full()
                    .child(el().grow(pos))
                    .child(el().w(2.0).h(6.0).radius(1.0).fill(k.c.text_accent.alpha(0.85)))
                    .child(el().grow((1.0 - pos).max(0.0)));
                tick_overlay = tick_overlay.child(tick_row);
            }
        }
        let slider_with_ticks = col()
            .w_full()
            .gap(2.0)
            .child(slider)
            .child(el().w_full().h(6.0).child(tick_overlay));

        let pill = row()
            .key("reader-scrubber-pill")
            .w_full()
            .max_w(480.0)
            .px(14.0)
            .py(8.0)
            .gap(12.0)
            .center_y()
            .radius(k.radius.xl)
            .continuous_corners()
            .fill(k.c.surface_float)
            .border(1.0, k.c.border_base)
            .child(
                text(lead_label)
                    .font(k.ty.small_medium)
                    .color(if rtl { k.c.text_muted } else { k.c.text_base }),
            )
            .child(el().grow(1.0).min_w(0.0).child(slider_with_ticks))
            .child(
                text(trail_label)
                    .font(k.ty.small_medium)
                    .color(if rtl { k.c.text_base } else { k.c.text_muted }),
            )
            .child(bm_toggle);
        // Sleek frosted auto-hiding page scrubber using in-window GPU `BackdropBlur` only
        // (no redundant compositor `SystemMaterial` slot on an in-window pill).
        // Mark the pill `.inert()` while hidden at rest so accidental clicks/focus near the
        // bottom edge pass straight through instead of scrubbing pages.
        let pill = k.elevate(apply_frost(pill, k), &k.elevation.overlay);
        let pill = pill.group_opacity(0.0, 1.0).token_motion(k.motion.overlay);
        let pill = if s.scrubber_hovered {
            pill
        } else {
            pill.inert()
        };
        let scrubber = row()
            .w_full()
            .px(18.0)
            .pb(14.0)
            .center()
            .child(pill);
        layered = layered.child(
            col()
                .key("reader-scrubber-zone")
                .hover_group()
                .on_hover_change(|st: &mut State, hovered, _tx| st.scrubber_hovered = hovered)
                .w_full()
                .h(68.0)
                .justify_end()
                // El::pin order is (left, top, right, bottom).
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .child(scrubber),
        );
    }
    layered
}
