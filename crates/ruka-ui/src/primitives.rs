//! Single-source-of-truth UI helpers built directly on `rune` and `rune-kit` native primitives.

use ruka_core::input::{Action, InputMode, KEYBINDINGS};
use rune::{BackdropBlur, Cursor, El, Icon, Image, ScrollSpec, SystemMaterial, col, icon, row, text};
use rune_kit::{IconButton, Kit, Progress};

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

/// Build a vertical manga/comic library card using Rune's native `El`, `cover_el`,
/// `clip_rounded`, `shadows`, and `rune_kit::Progress`.
pub fn media_card(
    title: impl rune::IntoTextStr,
    subtitle: Option<&str>,
    progress: Option<f32>,
    cover: Option<&Image>,
    k: &Kit,
) -> El {
    let radius = k.radius.md;

    let cover_slot = match cover {
        Some(img) => cover_el(img),
        None => col()
            .w_full()
            .h_full()
            .center()
            .fill(k.c.layer_01)
            .child(icon(&icons::READER, 28.0).color(k.c.icon_faint)),
    };

    let mut meta = col()
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(4.0)
        .child(
            text(title)
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .max_lines(2)
                .w_full(),
        );

    if let Some(sub) = subtitle {
        meta = meta.child(
            text(sub)
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .max_lines(1)
                .w_full(),
        );
    }

    if let Some(frac) = progress {
        meta = meta.child(Progress::new(Some(frac.clamp(0.0, 1.0))).build(k));
    }

    let card = col()
        .w_full()
        .radius(radius)
        .continuous_corners()
        .clip_rounded(radius)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base)
        .hover_fill(k.c.layer_03)
        .hover_border(k.c.border_strong)
        .cursor(Cursor::Pointer)
        .child(col().w_full().h(252.0).child(cover_slot))
        .child(meta);
    k.elevate(card, &k.elevation.raised)
}

/// Wrap any view in Rune's native scrollable container for consistent scrolling everywhere.
pub fn scroll_view(spec: ScrollSpec, child: El) -> El {
    col().w_full().grow(1.0).min_h(0.0).scroll(spec).child(child)
}

/// Floating macOS-style translucent bar using Rune's native `BackdropBlur` and `SystemMaterial`.
pub fn frosted_bar(k: &Kit, child: El) -> El {
    let mut bar = row()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.lg)
        .fill(k.c.surface_float)
        .border(1.0, k.c.border_base)
        .system_material(SystemMaterial::Popover);
    if k.metrics.popup_backdrop.is_some() {
        bar = bar.backdrop_blur(BackdropBlur::new(18.0).saturate(1.4));
    }
    bar.child(child)
}

/// Apply Rune's native app-level `BackdropBlur` to modal/toast overlays pushed since `start_len`.
pub fn frost_new_overlays(overlays: &mut [El], start_len: usize, k: &Kit) {
    if k.metrics.popup_backdrop.is_none() {
        return;
    }
    for overlay in overlays.iter_mut().skip(start_len) {
        let el = std::mem::replace(overlay, rune::el());
        *overlay = el.backdrop_blur(BackdropBlur::new(16.0).saturate(1.2));
    }
}
