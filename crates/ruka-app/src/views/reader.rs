//! Reader canvas view: single/double spreads, Webtoon `virtual_rows`, empty state,
//! backdrop color, lateral click zones/chevrons, and context menu.

use std::borrow::Cow;
use std::sync::atomic::Ordering;

use ruka_core::input::{Action, shortcut_hint};
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_ui::icons;
use ruka_ui::image_pipeline::page_el;
use ruka_ui::primitives::{apply_frost, apply_surface_material, ruka_scrollbar_style};
use ruka_ui::theme::backdrop_color;
use rune::{
    Cursor, El, GrowthSpec, Image, MagnifyEvent, ScrollSpec, Tx, col, el, icon, row, text,
};
use rune_kit::zoom_pan::ZoomPanView;
use rune_kit::{Canvas, MenuItem, ScrollBar, Slider, Spinner, context_menu};

use crate::state::{ReaderCmd, State, WorkerOut};

/// Natural pixel dimensions for a single page or side-by-side spread.
pub fn reader_content_size(left: Option<&Image>, right: Option<&Image>) -> [f32; 2] {
    let dim = |img: Option<&Image>| -> [f32; 2] {
        img.and_then(Image::size)
            .map_or([800.0, 1200.0], |[w, h]| [w.max(1) as f32, h.max(1) as f32])
    };
    let [lw, lh] = dim(left);
    if let Some(r) = right {
        let [rw, rh] = dim(Some(r));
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
            .child(text(err).font(k.ty.body).color(k.c.danger.fg));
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
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .growth(GrowthSpec::default())
            .virtual_rows::<State>(
                out.page_count,
                960.0,
                |_, i| Cow::Owned(format!("page-{i}")),
                move |st, i| {
                    // Avoid jumping saved progress far ahead due to virtual_rows overscan.
                    let prev_page = st.last_webtoon_page.load(Ordering::Relaxed);
                    if prev_page == usize::MAX || i.abs_diff(prev_page) <= 3 {
                        st.last_webtoon_page.store(i, Ordering::Relaxed);
                    }
                    let img = st
                        .out
                        .lock()
                        .ok()
                        .and_then(|o| o.pages.get(&i).cloned());
                    if let Some(img) = img {
                        img.warm();
                        let gap = if st.webtoon_gapless { 0.0 } else { 8.0 };
                        let pad = st.webtoon_padding;
                        el().w_full()
                            .center()
                            .px(pad)
                            .pb(gap)
                            .child(page_el(&img, FitMode::FitWidth))
                    } else {
                        if st.last_webtoon_prefetch.swap(i, Ordering::Relaxed) != i
                            && let Some(tx) = &st.reader_tx
                        {
                            let _ = tx.send(ReaderCmd::LoadWindow(i));
                        }
                        el().w_full().h(pane_size[1].max(600.0)).center()
                    }
                },
            )
            .scroll_bar_styled(ruka_scrollbar_style(k))
    } else {
        let narrow = s.viewport_narrow.load(Ordering::Relaxed);
        let plan = s.build_spread_plan(out, narrow);
        let (left_idx, right_idx) = plan.pair_for(out.current_page);
        let left_img = left_idx.and_then(|idx| out.pages.get(&idx));
        let right_img = right_idx.and_then(|idx| out.pages.get(&idx));
        if left_img.is_none() && right_img.is_none() {
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .gap(8.0)
                .child(Spinner::new().size(28.0).essential(true).build(k))
                .child(
                    text("Loading page…")
                        .font(k.ty.caption())
                        .color(k.c.text_muted),
                )
        } else {
            // Key the spread container by `(left_idx, right_idx)` so turning pages mounts the
            // new spread immediately at its exact final scale & dimensions (zero zoom/stretch
            // spring interpolation between old and new page aspect ratios).
            let mut r = row()
                .key(format!("reader-spread-{left_idx:?}-{right_idx:?}"))
                .w_full()
                .h_full()
                .gap(4.0);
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
            let content_size = reader_content_size(left_img, right_img);
            Canvas::new(|st: &mut State| &mut st.zoom_pan, content_size, r)
                .key("reader-zoom-canvas")
                .grows(true)
                .padding(0.0)
                .min_scale(0.25)
                .max_scale(8.0)
                .label("Reader Canvas")
                .build(&s.zoom_pan, pane_size)
        }
    };

    let trigger = canvas.on_secondary_press(|st: &mut State, p, _| st.reader_menu = Some(p));

    let mut menu = context_menu("reader-menu", trigger, s.reader_menu).item(
        MenuItem::new("Bookmark Page")
            .icon(&icons::BOOKMARK)
            .shortcut(shortcut_hint(Action::ToggleBookmark, s.input_mode))
            .on_select(|st: &mut State| {
                st.reader_menu = None;
                st.toggle_bookmark();
            }),
    );
    if let Some(prev) = s.jump_history {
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
    let menu_trigger = menu
        .item(
            MenuItem::new("Bookmarks…")
                .icon(&icons::LIST)
                .shortcut(shortcut_hint(Action::ToggleBookmarksDrawer, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.bookmarks_drawer_open = true;
                }),
        )
        .item(
            MenuItem::new(if s.incognito {
                "Disable Incognito Mode"
            } else {
                "Enable Incognito Mode"
            })
            .icon(&icons::EYE_OFF)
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
        .item(
            MenuItem::new("Double-Page Spread")
                .icon(&icons::SPREAD)
                .shortcut(shortcut_hint(Action::ToggleDoubleSpread, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.double_spread = !st.double_spread;
                    st.show_toast(if st.double_spread {
                        "Double-Page Spread: On"
                    } else {
                        "Double-Page Spread: Off"
                    });
                    st.schedule_save();
                }),
        )
        .item(
            MenuItem::new(
                s.spread_override_for(out.active_path.as_deref(), out.current_page)
                    .label(),
            )
            .icon(&icons::SPREAD)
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
        )
        .item(
            MenuItem::new("Previous Volume")
                .icon(&icons::CHEVRON_LEFT)
                .shortcut(shortcut_hint(Action::PrevVolume, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.step_volume(false);
                }),
        )
        .item(
            MenuItem::new("Next Volume")
                .icon(&icons::CHEVRON_RIGHT)
                .shortcut(shortcut_hint(Action::NextVolume, s.input_mode))
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.step_volume(true);
                }),
        )
        .item(
            MenuItem::new(format!("Mode: {}", s.direction.next().label()))
                .icon(match s.direction.next() {
                    ReadingDirection::RightToLeft => &icons::DIR_RTL,
                    ReadingDirection::LeftToRight => &icons::DIR_LTR,
                    ReadingDirection::VerticalScroll => &icons::VERTICAL_SCROLL,
                })
                .on_select(|st: &mut State| {
                    st.reader_menu = None;
                    st.direction = st.direction.next();
                    if st.direction != ReadingDirection::VerticalScroll {
                        st.prev_non_webtoon_dir = st.direction;
                    }
                    st.show_toast(st.direction.label());
                    st.schedule_save();
                }),
        )
        .on_close(|st: &mut State| st.reader_menu = None)
        .build(k, overlays);

    // Slide ONLY the transparent inner page layer so the frosted glass backdrop (`layered.fill(bg)`),
    // lateral click zones, and floating scrubber pill stay 100% stationary during page turns.
    let mut slide_layer = el()
        .w_full()
        .h_full()
        .clip_soft(0.0)
        .child(menu_trigger.w_full().h_full());
    if let Some(started) = s.slide_started
        && s.direction != ReadingDirection::VerticalScroll
        && !s.reduced_motion.load(Ordering::Relaxed)
    {
        let dur = s.slide_duration.as_secs_f32().max(0.001);
        let t = (started.elapsed().as_secs_f32() / dur).clamp(0.0, 1.0);
        // Cubic ease-out remaining offset so behavior is identical at any refresh rate.
        let eased_rem = (1.0 - t).powi(3);
        let offset_x = s.slide_dir * pane_size[0] * 0.12 * eased_rem;
        slide_layer = slide_layer.transform_matrix([1.0, 0.0, 0.0, 1.0, offset_x, 0.0]);
    }
    let mut layered = el()
        .w_full()
        .h_full()
        .fill(bg)
        .grow(1.0)
        .clip_soft(0.0)
        .child(slide_layer);
    if s.direction != ReadingDirection::VerticalScroll && s.zoom_pan.fitted() {
        let rtl = s.direction == ReadingDirection::RightToLeft;
        let zone_w = (pane_size[0] * 0.22).clamp(56.0, 220.0);
        let left_zone = k.apply_interaction_motion(
            el().key("reader-turn-left")
                .w(zone_w)
                .h_full()
                .center_y()
                .pl(16.0)
                .cursor(Cursor::Pointer)
                .hover_fill(k.c.surface_float.alpha(0.20))
                .on_press(move |st: &mut State| st.turn_page(rtl))
                .child(icon(&icons::CHEVRON_LEFT, 20.0).color(k.c.icon_faint)),
        );
        let right_zone = k.apply_interaction_motion(
            el().key("reader-turn-right")
                .w(zone_w)
                .h_full()
                .center_y()
                .justify_end()
                .pr(16.0)
                .cursor(Cursor::Pointer)
                .hover_fill(k.c.surface_float.alpha(0.20))
                .on_press(move |st: &mut State| st.turn_page(!rtl))
                .child(icon(&icons::CHEVRON_RIGHT, 20.0).color(k.c.icon_faint)),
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
        let pill = row()
            .key("reader-scrubber-pill")
            .w_full()
            .max_w(460.0)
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
            .child(el().grow(1.0).min_w(0.0).child(slider))
            .child(
                text(trail_label)
                    .font(k.ty.small_medium)
                    .color(if rtl { k.c.text_base } else { k.c.text_muted }),
            );
        // Sleek frosted auto-hiding page scrubber: hidden at rest so the page stays unobstructed,
        // smoothly fading in when hovering near the bottom edge with full theme + blur matching.
        let pill = k.elevate(
            apply_surface_material(apply_frost(pill, k), k, rune::SystemMaterial::Popover),
            &k.elevation.overlay,
        );
        let scrubber = row()
            .w_full()
            .px(18.0)
            .pb(14.0)
            .center()
            .child(pill.group_opacity(0.0, 1.0).token_motion(k.motion.overlay));
        layered = layered.child(
            col()
                .key("reader-scrubber-zone")
                .hover_group()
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
