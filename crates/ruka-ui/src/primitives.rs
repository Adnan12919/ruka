//! Single-source-of-truth UI helpers built directly on `rune` and `rune-kit` native primitives.

use ruka_core::input::{Action, InputMode, KEYBINDINGS};
use ruka_core::library::CardSize;
use rune::{
    BackdropBlur, Color, Cursor, El, Icon, Image, ScrollSpec, SystemMaterial, col, el, icon, row,
    text,
};
use rune_kit::{
    Badge, ButtonSkin, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, ScrollBar,
    ScrollBarStyle,
};

use crate::icons;
use crate::image_pipeline::cover_el;
use crate::shell::scaled_text_style;

/// Fixed-capacity stack buffer implementing `fmt::Write` for zero-allocation inline
/// element and virtual-list row keys (e.g. `page-{i}`, `library-card-{idx}`).
pub struct StackKey<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackKey<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for StackKey<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> std::fmt::Write for StackKey<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        if take == bytes.len() {
            Ok(())
        } else {
            Err(std::fmt::Error)
        }
    }
}

/// Canonical `FileDialogOptions` for opening a single `.cbz` archive.
pub fn open_cbz_dialog_options() -> rune::FileDialogOptions {
    rune::FileDialogOptions {
        title: "Open CBZ Archive".into(),
        ..Default::default()
    }
    .filter("CBZ Archives", &["cbz"])
}

/// Canonical `FileDialogOptions` for importing multiple `.cbz` archives.
pub fn import_cbz_dialog_options() -> rune::FileDialogOptions {
    rune::FileDialogOptions {
        title: "Import CBZ Archives".into(),
        ..Default::default()
    }
    .filter("CBZ Archives", &["cbz"])
}

/// Canonical `FileDialogOptions` for selecting a manga/comic library folder.
pub fn add_folder_dialog_options() -> rune::FileDialogOptions {
    rune::FileDialogOptions {
        title: "Select Manga/Comic Folder".into(),
        ..Default::default()
    }
}

/// Canonical viewport-clamped modal width so dialogs adapt cleanly down to narrow phones.
pub fn modal_width(viewport_w: f32, max_w: f32) -> f32 {
    (viewport_w - 24.0).clamp(260.0_f32.min(viewport_w.max(200.0)), max_w)
}

/// Canonical viewport-clamped modal height so dialogs never overflow vertically.
pub fn modal_height(viewport_h: f32, max_h: f32) -> f32 {
    (viewport_h - 24.0).clamp(240.0_f32.min(viewport_h.max(200.0)), max_h)
}

/// Build a clean borderless ghost `IconButton` (no opaque dark pill/circle behind toolbar glyphs).
pub fn ghost_icon_button(glyph: &'static Icon) -> IconButton {
    IconButton::new(glyph).variant(IconButtonVariant::Ghost)
}

/// Build a native `rune_kit::IconButton` pre-wired with the action's tooltip label and
/// mode-aware shortcut hint (`Standard` vs `Vim`) from `ruka_core::input::KEYBINDINGS`.
pub fn action_icon_button(glyph: &'static Icon, action: Action, mode: InputMode) -> IconButton {
    let entry = KEYBINDINGS.iter().find(|e| e.action == action);
    let mut btn = ghost_icon_button(glyph);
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
    pub placeholder_color: Option<Color>,
    pub size: CardSize,
    pub selected: bool,
    pub badge: Option<&'a str>,
    pub footer_pill: Option<&'a str>,
    pub completed: bool,
    pub missing: bool,
    pub linked: bool,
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
        None => {
            let tint = props
                .placeholder_color
                .map_or(k.c.layer_01, |c| c.alpha(0.28));
            col()
                .w_full()
                .h_full()
                .center()
                .fill(tint)
                .child(icon(&icons::READER, (card_w * 0.18).clamp(26.0, 44.0)).color(k.c.icon_faint))
        }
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

    // Subtle top-left AniList micro-pill when linked.
    if props.linked {
        cover_layers = cover_layers.child(
            el().pin(Some(8.0), Some(8.0), None, None).child(
                el().size(20.0, 20.0)
                    .radius(6.0)
                    .continuous_corners()
                    .fill(Color::srgba_u8(12, 16, 26, 195))
                    .border(1.0, Color::srgba_u8(255, 255, 255, 50))
                    .center()
                    .child(icon(&icons::ANILIST, 11.0).color(Color::srgba_u8(255, 255, 255, 240))),
            ),
        );
    }

    // Optional bottom-left airing / releasing schedule pill above the progress bar.
    if let Some(pill_label) = props.footer_pill {
        let bottom_off = if props.progress.is_some_and(|f| f.is_finite() && f > 0.0) {
            10.0
        } else {
            8.0
        };
        cover_layers = cover_layers.child(
            el().pin(Some(8.0), None, Some(8.0), Some(bottom_off)).child(
                row()
                    .px(7.0)
                    .py(3.0)
                    .gap(4.0)
                    .center_y()
                    .radius(999.0)
                    .fill(Color::srgba_u8(12, 14, 20, 205))
                    .border(1.0, Color::srgba_u8(255, 255, 255, 42))
                    .child(icon(&icons::CLOCK, 10.5).color(k.c.text_accent))
                    .child(
                        text(pill_label)
                            .font(k.ty.caption())
                            .color(Color::srgba_u8(255, 255, 255, 242))
                            .truncate(),
                    ),
            ),
        );
    }

    // Sleek integrated reading-progress bar pinned to the bottom edge of the cover art.
    if let Some(frac) = props.progress
        && frac.is_finite()
        && frac > 0.0
    {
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

/// Floating macOS-style translucent bar using Rune's native in-window `BackdropBlur`.
/// Compositor `SystemMaterial` is intentionally scoped to window-backed root surfaces so
/// small in-window floating bars do not consume extra native material slots or double-blur.
pub fn frosted_bar(k: &Kit, child: El) -> El {
    let bar = row()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.lg)
        .fill(k.c.surface_float)
        .border(1.0, k.c.border_base);
    apply_frost(bar, k).child(child)
}

/// Apply Rune's native in-window `BackdropBlur` to floating overlays pushed since `start_len`.
pub fn frost_new_overlays(overlays: &mut [El], start_len: usize, k: &Kit) {
    if k.metrics.popup_backdrop.is_none() {
        return;
    }
    for overlay in overlays.iter_mut().skip(start_len) {
        let el = std::mem::replace(overlay, rune::el());
        *overlay = apply_frost(el, k);
    }
}

/// Canonical display title typography for Series / Media Hero cards.
pub fn hero_title(label: &str, k: &Kit) -> El {
    let base = if k.touch_controls() { 26.0 } else { 24.0 };
    text(label)
        .font(scaled_text_style(k.ty.body_medium, base, base + 8.0, k))
        .color(k.c.text_base)
        .wrap()
}

/// Canonical section heading typography inside cards and panels.
pub fn section_title(label: &str, k: &Kit) -> El {
    let base = if k.touch_controls() { 17.0 } else { 15.0 };
    text(label)
        .font(scaled_text_style(k.ty.body_medium, base, base + 5.0, k))
        .color(k.c.text_base)
}

/// Canonical numeric/value typography for stat tiles and fact chips.
pub fn stat_value(label: impl Into<String>, k: &Kit) -> El {
    let base = if k.touch_controls() { 17.0 } else { 15.0 };
    text(label.into())
        .font(scaled_text_style(k.ty.body_medium, base, base + 4.0, k))
        .color(k.c.text_base)
}

/// Canonical muted uppercase-like small label above a fact value.
pub fn meta_label(label: &str, k: &Kit) -> El {
    text(label).font(k.ty.caption()).color(k.c.text_muted)
}

/// Sleek frosted secondary button skin matching Ruka's elevated glass surfaces.
pub fn frosted_button_skin(k: &Kit) -> ButtonSkin {
    ButtonSkin::for_variant(k, ButtonVariant::Outline)
        .fill(k.c.layer_02)
        .ink(k.c.text_base)
        .icon(k.c.icon_base)
}

/// Calm ghost-danger button skin for destructive footer actions (e.g. Remove from List).
pub fn ghost_danger_button_skin(k: &Kit) -> ButtonSkin {
    ButtonSkin::for_variant(k, ButtonVariant::Ghost)
        .ink(k.c.danger.fg)
        .icon(k.c.danger.fg)
}

/// Canonical `ControlSize` for spacious hero action buttons (`42–46pt` desktop, `48pt` touch).
pub fn hero_button_size(_k: &Kit) -> ControlSize {
    ControlSize::Large
}

/// High-signal fact chip used inside the unified Series Hero card (muted label over crisp value).
#[derive(Clone, Debug)]
pub struct HeroFact {
    pub label: String,
    pub value: String,
    pub star: bool,
}

impl HeroFact {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            star: false,
        }
    }

    pub fn with_star(mut self) -> Self {
        self.star = true;
        self
    }
}

/// Render a sleek mini fact chip (`Score`, `Status`, `Dates`, `Volumes`, `Chapters`).
pub fn hero_fact_chip(fact: &HeroFact, k: &Kit) -> El {
    let val_row = if fact.star {
        row()
            .gap(4.0)
            .center_y()
            .child(icon(&icons::STAR_FILLED, 13.0).color(k.c.text_accent))
            .child(stat_value(&fact.value, k))
    } else {
        row().center_y().child(stat_value(&fact.value, k))
    };
    col()
        .px(12.0)
        .py(8.0)
        .gap(2.0)
        .radius(k.radius.md)
        .continuous_corners()
        .fill(k.c.layer_02.alpha(0.75))
        .border(1.0, k.c.border_muted)
        .child(meta_label(&fact.label, k))
        .child(val_row)
}

/// Inputs for the single canonical [`series_hero_card`] shared by Library Series Details
/// and AniList Hub Media Details.
pub struct SeriesHeroData<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub meta_line: Option<&'a str>,
    pub cover: Option<&'a Image>,
    pub banner: Option<&'a Image>,
    pub fallback_icon: &'static Icon,
    pub facts: &'a [HeroFact],
    pub genres: &'a [String],
    pub synopsis: Option<El>,
    pub actions: Vec<El>,
    pub narrow: bool,
}

/// Build the unified, spacious, adaptive Series / Media Hero card with:
/// - Crisp wide AniList `bannerImage` header strip fading smoothly into the card surface
///   (falling back to a soft cover-tinted blurred wash when no banner is available)
/// - Elevated squircle cover (`180×260` desktop, `140×198` narrow)
/// - Clear typography hierarchy (`hero_title` + muted subtitle)
/// - Structured mini fact chips separated from quiet genre pills
/// - Hairline-separated wrapping action buttons (`ControlSize::Large`)
/// - Optional dedicated synopsis section (`max_w(720.0)` comfortable measure)
pub fn series_hero_card(data: SeriesHeroData<'_>, k: &Kit) -> El {
    let SeriesHeroData {
        title,
        subtitle,
        meta_line,
        cover,
        banner,
        fallback_icon,
        facts,
        genres,
        synopsis: synopsis_el,
        actions,
        narrow,
    } = data;
    let (cov_w, cov_h) = if narrow {
        (140.0, 198.0)
    } else {
        (180.0, 260.0)
    };
    let cover_inner = match cover {
        Some(img) => cover_el(img),
        None => el()
            .w_full()
            .h_full()
            .center()
            .fill(k.c.layer_02)
            .child(icon(fallback_icon, 40.0).color(k.c.icon_faint)),
    };
    let cover_box = el()
        .size(cov_w, cov_h)
        .shrink()
        .radius(k.radius.lg)
        .continuous_corners()
        .clip_rounded(k.radius.lg)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base)
        .child(cover_inner);
    let cover_box = k.elevate(cover_box, &k.elevation.raised);

    let title_block = col()
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .child(hero_title(title, k))
        .children(subtitle.map(|sub| {
            text(sub)
                .font(k.ty.body_medium)
                .color(k.c.text_muted)
                .wrap()
        }))
        .children(meta_line.map(|line| {
            text(line).font(k.ty.caption()).color(k.c.text_faint).wrap()
        }));

    let mut info_col = col()
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .child(title_block);

    // Full-width wrapping action row so buttons never clip at any window width.
    if !actions.is_empty() {
        info_col = info_col.child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .children(actions),
        );
    }

    if !facts.is_empty() {
        let mut facts_row = row().w_full().min_w(0.0).gap(8.0).flex_wrap();
        for f in facts {
            facts_row = facts_row.child(hero_fact_chip(f, k));
        }
        info_col = info_col.child(facts_row);
    }

    if !genres.is_empty() {
        let mut genres_row = row().w_full().min_w(0.0).gap(6.0).flex_wrap();
        for g in genres {
            genres_row = genres_row.child(Badge::new(g).build(k));
        }
        info_col = info_col.child(genres_row);
    }

    let banner_h = if banner.is_some() {
        if narrow { 136.0 } else { 200.0 }
    } else {
        0.0
    };
    let cover_top_pad = if banner.is_some() {
        if narrow { 56.0 } else { 96.0 }
    } else {
        0.0
    };
    let info_top_pad = if banner.is_some() {
        banner_h + 18.0
    } else {
        0.0
    };

    let hero_top = if narrow {
        col()
            .w_full()
            .min_w(0.0)
            .gap(16.0)
            .child(
                el().w_full()
                    .pt(cover_top_pad)
                    .center()
                    .child(cover_box),
            )
            .child(info_col)
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .gap(26.0)
            .child(el().shrink().pt(cover_top_pad).child(cover_box))
            .child(el().grow(1.0).min_w(0.0).pt(info_top_pad).child(info_col))
    };

    let mut card_body = col().w_full().min_w(0.0).gap(16.0).child(hero_top);
    if let Some(syn) = synopsis_el {
        card_body = card_body
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(el().w_full().max_w(820.0).child(syn));
    }

    // Crisp wide AniList `bannerImage` cleanly above the text (only the cover overlaps the bottom edge).
    let card_radius = k.radius.lg;
    let mut card = el()
        .w_full()
        .min_w(0.0)
        .radius(card_radius)
        .continuous_corners()
        .clip_rounded(card_radius)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted);
    if let Some(banner_img) = banner {
        card = card.child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(banner_h)
                .child(cover_el(banner_img))
                .child(
                    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .linear_gradient(
                            std::f32::consts::PI,
                            [
                                (0.0, k.c.layer_01.alpha(0.0)),
                                (0.68, k.c.layer_01.alpha(0.18)),
                                (1.0, k.c.layer_01.alpha(0.92)),
                            ],
                        ),
                ),
        );
    }
    let card_top_pad = if banner.is_some() { 0.0 } else { 24.0 };
    card.child(card_body.px(24.0).pt(card_top_pad).pb(22.0))
}
