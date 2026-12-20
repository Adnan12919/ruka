//! Single-source-of-truth UI helpers built directly on `rune` and `rune-kit` native primitives.

use ruka_core::input::{Action, InputMode, KEYBINDINGS};
use ruka_core::library::CardSize;
use rune::{
    BackdropBlur, Color, Cursor, El, Icon, Image, ScrollSpec, SystemMaterial, col, el, icon, row,
    text,
};
use rune_kit::{IconButton, Kit, ScrollBar, ScrollBarStyle};

use crate::icons;
use crate::image_pipeline::cover_el;

/// Build a native `rune_kit::IconButton` pre-wired with the action's tooltip label and
/// mode-aware shortcut hint (`Standard` vs `Vim`) from `ruka_core::input::KEYBINDINGS`.
pub fn action_icon_button(glyph: &'static Icon, action: Action, mode: InputMode) -> IconButton {
    let entry = KEYBINDINGS.iter().find(|e| e.action == action);
    let mut btn = IconButton::new(glyph);
    if let Some(e) = entry {
        btn = btn.help(e.label).shortcut(e.hint(mode));
    }
    btn
}

/// Parameters for rendering a poster-style manga/comic cover card via [`media_card`].
#[derive(Clone, Copy)]
pub struct MediaCardProps<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub progress: Option<f32>,
    pub cover: Option<&'a Image>,
    pub size: CardSize,
    pub selected: bool,
    pub badge: Option<&'a str>,
    pub completed: bool,
    pub missing: bool,
}

/// Build a vertical manga/comic poster card from Rune's native primitives:
/// `El::continuous_corners`, `El::clip_rounded`, `El::linear_gradient` bottom scrim,
/// `SurfaceFit::Fill` cover art, `El::hover_scale`/`El::press_scale`, and `Kit::elevate`.
pub fn media_card(props: MediaCardProps<'_>, k: &Kit) -> El {
    let radius = k.radius.md;
    let card_w = props.size.width();
    let cover_h = props.size.cover_height();

    let cover_bg = match props.cover {
        Some(img) => cover_el(img),
        None => col()
            .w_full()
            .h_full()
            .center()
            .fill(k.c.layer_01)
            .child(icon(&icons::READER, (card_w * 0.18).clamp(26.0, 44.0)).color(k.c.icon_faint)),
    };

    // Subtle bottom scrim so the progress bar and cover bottom edge read cleanly on any artwork.
    let scrim = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, Color::srgba_u8(0, 0, 0, 0)),
                (0.62, Color::srgba_u8(0, 0, 0, 0)),
                (1.0, Color::srgba_u8(0, 0, 0, 145)),
            ],
        );

    let mut cover_layers = el()
        .w_full()
        .h(cover_h)
        .child(cover_bg)
        .child(scrim);

    // Compact top-right corner indicator pill (selected / missing / series badge / completed).
    let pill = if props.selected {
        Some(
            el()
                .size(22.0, 22.0)
                .radius(11.0)
                .fill(k.c.bg_accent)
                .border(1.5, Color::srgba_u8(255, 255, 255, 220))
                .center()
                .child(icon(&icons::CHECK, 12.0).color(k.c.submit_fg)),
        )
    } else if props.missing {
        Some(
            row()
                .px(7.0)
                .py(2.0)
                .gap(4.0)
                .center_y()
                .radius(999.0)
                .fill(Color::srgba_u8(180, 45, 45, 220))
                .border(1.0, Color::srgba_u8(255, 255, 255, 60))
                .child(icon(&icons::WARNING, 11.0).color(Color::srgba_u8(255, 255, 255, 245)))
                .child(
                    text("Missing")
                        .font(k.ty.caption())
                        .color(Color::srgba_u8(255, 255, 255, 245)),
                ),
        )
    } else if let Some(label) = props.badge {
        Some(
            el()
                .px(7.0)
                .py(2.0)
                .radius(999.0)
                .fill(Color::srgba_u8(12, 12, 16, 178))
                .border(1.0, Color::srgba_u8(255, 255, 255, 42))
                .child(
                    text(label)
                        .font(k.ty.caption())
                        .color(Color::srgba_u8(255, 255, 255, 240)),
                ),
        )
    } else if props.completed {
        Some(
            el()
                .size(22.0, 22.0)
                .radius(11.0)
                .fill(Color::srgba_u8(12, 12, 16, 178))
                .border(1.0, Color::srgba_u8(255, 255, 255, 60))
                .center()
                .child(icon(&icons::CHECK, 12.0).color(Color::srgba_u8(255, 255, 255, 245))),
        )
    } else {
        None
    };

    if let Some(badge_el) = pill {
        cover_layers = cover_layers.child(
            el().pin(None, Some(8.0), Some(8.0), None)
                .child(badge_el),
        );
    }

    // Sleek integrated reading-progress bar pinned to the bottom edge of the cover art.
    if let Some(frac) = props.progress {
        let filled_w = (card_w * frac.clamp(0.0, 1.0)).max(card_w * 0.02);
        cover_layers = cover_layers.child(
            el().pin(Some(0.0), None, Some(0.0), Some(0.0))
                .h(3.5)
                .fill(Color::srgba_u8(0, 0, 0, 120))
                .child(el().h_full().w(filled_w).fill(k.c.bg_accent)),
        );
    }

    let mut meta = col()
        .w_full()
        .h(CardSize::META_HEIGHT)
        .px(11.0)
        .pt(9.0)
        .pb(9.0)
        .gap(3.0)
        .child(
            text(props.title)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .max_lines(2)
                .w_full(),
        );

    if let Some(sub) = props.subtitle {
        meta = meta.child(
            text(sub)
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .max_lines(1)
                .w_full(),
        );
    }

    let (border_w, border_c, hover_border_c) = if props.selected {
        (2.0, k.c.border_focus, k.c.border_focus)
    } else {
        (1.0, k.c.border_base, k.c.border_strong)
    };

    let card = col()
        .w(card_w)
        .radius(radius)
        .continuous_corners()
        .clip_rounded(radius)
        .fill(k.c.layer_02)
        .border(border_w, border_c)
        .hover_fill(k.c.layer_03)
        .hover_border(hover_border_c)
        .hover_scale(1.02)
        .press_scale(0.985)
        .cursor(Cursor::Pointer)
        .child(cover_layers)
        .child(el().w_full().h(1.0).fill(k.c.border_base.alpha(0.35)))
        .child(meta);
    let card = k.apply_interaction_motion(card);
    k.elevate(card, &k.elevation.raised)
}

/// Canonical auto-hiding overlay scrollbar style shared across every Ruka scroll surface.
/// Stays hidden at rest, appears smoothly while scrolling, widens on hover, and fades out.
pub fn ruka_scrollbar_style(k: &Kit) -> ScrollBarStyle {
    ScrollBarStyle::scroll_view(k)
        .thumb(k.c.text_faint.alpha(0.45))
        .thumb_hover(k.c.text_muted.alpha(0.85))
        .width(5.0)
        .hover_width(8.0)
        .scroll_only()
}

/// Wrap any view in Rune's native scrollable container with Ruka's canonical auto-hiding scrollbar.
pub fn scroll_view(spec: ScrollSpec, child: El, k: &Kit) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(spec)
        .child(child)
        .scroll_bar_styled(ruka_scrollbar_style(k))
}

/// Wrap any horizontal strip in Rune's native `scroll_x` container with edge fade and Ruka's
/// canonical auto-hiding horizontal overlay scrollbar.
pub fn scroll_x_strip(key: &'static str, edge_fade: f32, child: El, k: &Kit) -> El {
    rune::el()
        .key(key)
        .w_full()
        .min_w(0.0)
        .scroll_x()
        .scroll_edge_fade(edge_fade)
        .child(child)
        .scroll_bar_styled(ruka_scrollbar_style(k).horizontal())
}

/// Single canonical compositor-blur material helper for window-backed surfaces
/// (sidebars, main content panes, reader canvas, and modal surfaces).
/// Requests Wayland `ext_background_effect_v1` (with `org_kde_kwin_blur_manager` fallback)
/// and macOS vibrancy via Rune's native `El::system_material` when transparency/blur is active.
pub fn apply_surface_material(el: El, k: &Kit, material: SystemMaterial) -> El {
    if k.metrics.popup_backdrop.is_some() {
        el.system_material(material)
    } else {
        el
    }
}

/// Single canonical in-window backdrop-blur recipe shared across floating chrome in Ruka.
/// Returns `el` untouched when transparency/blur is disabled or reduced transparency is active.
pub fn apply_frost(el: El, k: &Kit) -> El {
    if k.metrics.popup_backdrop.is_some() {
        el.backdrop_blur(BackdropBlur::new(20.0).saturate(1.3))
    } else {
        el
    }
}

/// Floating macOS-style translucent bar using Rune's native `BackdropBlur` and `SystemMaterial`.
pub fn frosted_bar(k: &Kit, child: El) -> El {
    let bar = row()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.lg)
        .fill(k.c.surface_float)
        .border(1.0, k.c.border_base);
    apply_surface_material(apply_frost(bar, k), k, SystemMaterial::Popover).child(child)
}

/// Apply Rune's native app-level `BackdropBlur` and compositor `SystemMaterial` to modal/toast
/// overlays pushed since `start_len`.
pub fn frost_new_overlays(overlays: &mut [El], start_len: usize, k: &Kit) {
    if k.metrics.popup_backdrop.is_none() {
        return;
    }
    for overlay in overlays.iter_mut().skip(start_len) {
        let el = std::mem::replace(overlay, rune::el());
        *overlay = apply_surface_material(apply_frost(el, k), k, SystemMaterial::Popover);
    }
}
