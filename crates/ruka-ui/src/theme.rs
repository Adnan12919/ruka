//! Single-source-of-truth theme helper built directly on `rune_kit::Kit`.
//!
//! Uses Rune's native system font resolution (`Fontique` + `Parley`) with
//! Rune's bundled Inter as fallback, and `Kit::with_text_scale` for system scale.

use ruka_core::themes::{BuiltinTheme, BuiltinVariant, CustomTheme, ReaderBackdrop, ThemePalette};
use rune::Color;
use rune_kit::{BySize, IconButtonMetrics, Kit, PopupBackdrop, Radius};

/// Three-tier corner rounding setting applied across the entire UI via `rune_kit::Kit::radius`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardRounding {
    None,
    #[default]
    Slightly,
    Rounded,
}

impl CardRounding {
    pub const ALL: [Self; 3] = [Self::None, Self::Slightly, Self::Rounded];
    pub const LABELS: [&'static str; 3] = ["None", "Slightly", "Rounded"];

    pub const fn index(self) -> usize {
        match self {
            Self::None => 0,
            Self::Slightly => 1,
            Self::Rounded => 2,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::None,
            2 => Self::Rounded,
            _ => Self::Slightly,
        }
    }

    pub const fn kit_radius(self) -> Radius {
        match self {
            Self::None => Radius::square(),
            Self::Slightly => Radius {
                xs: 2.0,
                sm: 4.0,
                md: 6.0,
                lg: 8.0,
                xl: 10.0,
            },
            Self::Rounded => Radius {
                xs: 4.0,
                sm: 8.0,
                md: 12.0,
                lg: 16.0,
                xl: 20.0,
            },
        }
    }
}

fn to_color(rgba: [u8; 4]) -> Color {
    Color::srgba_u8(rgba[0], rgba[1], rgba[2], rgba[3])
}

fn apply_palette(kit: &mut Kit, p: &ThemePalette) {
    if let Some(c) = p.bg_base {
        let color = to_color(c);
        kit.c.bg_base = color;
        kit.c.page = color;
    }
    if let Some(c) = p.bg_deep {
        kit.c.bg_deep = to_color(c);
    }
    if let Some(c) = p.layer_01 {
        kit.c.layer_01 = to_color(c);
    }
    if let Some(c) = p.layer_02 {
        kit.c.layer_02 = to_color(c);
    }
    if let Some(c) = p.layer_03 {
        kit.c.layer_03 = to_color(c);
    }
    if let Some(c) = p.text_base {
        let color = to_color(c);
        kit.c.text_base = color;
        kit.c.icon_base = color;
    }
    if let Some(c) = p.text_muted {
        let color = to_color(c);
        kit.c.text_muted = color;
        kit.c.icon_muted = color;
    }
    if let Some(c) = p.text_faint {
        let color = to_color(c);
        kit.c.text_faint = color;
        kit.c.icon_faint = color;
    }
    if let Some(c) = p.border_base {
        kit.c.border_base = to_color(c);
    }
    if let Some(c) = p.border_strong {
        kit.c.border_strong = to_color(c);
    }
    if let Some(c) = p.border_focus {
        kit.c.border_focus = to_color(c);
    }
    if let Some(c) = p.accent {
        let color = to_color(c);
        kit.c.bg_accent = color;
        kit.c.bg_icon_button_contrast = color;
        kit.c.text_accent = color;
        kit.c.icon_accent = color;
        kit.c.border_focus = color;
        kit.c.border_active = color;
        // Automatically ensure crisp ink contrast on `Submit` buttons & active pills
        // when the theme does not specify an explicit `accent_fg`.
        if p.accent_fg.is_none() {
            let ink = if is_color_dark(color) {
                Color::srgba_u8(255, 255, 255, 255)
            } else {
                Color::srgba_u8(16, 16, 20, 255)
            };
            kit.c.submit_fg = ink;
            kit.c.submit_icon = ink;
        }
    }
    if let Some(c) = p.accent_fg {
        let color = to_color(c);
        kit.c.submit_fg = color;
        kit.c.submit_icon = color;
    }
}

fn builtin_to_palette(v: &BuiltinVariant) -> ThemePalette {
    ThemePalette {
        bg_base: v.bg_base,
        bg_deep: v.bg_deep,
        layer_01: v.layer_01,
        layer_02: v.layer_02,
        layer_03: v.layer_03,
        text_base: v.text_base,
        text_muted: v.text_muted,
        text_faint: None,
        border_base: v.border_base,
        border_strong: None,
        border_focus: v.accent,
        accent: v.accent,
        accent_fg: None,
    }
}

/// Canonical translucency hierarchy modeled after Lucid's layered frosted glass.
/// The sidebar is noticeably more translucent than the main content pane so navigation
/// chrome and content stay clearly distinguishable while both receive compositor blur.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceAlpha {
    pub sidebar: f32,
    pub content: f32,
    pub modal: f32,
    pub float: f32,
    pub reader: f32,
}

/// Resolve surface alphas for light or dark appearance.
pub const fn surface_alpha(dark: bool) -> SurfaceAlpha {
    if dark {
        SurfaceAlpha {
            sidebar: 0.48,
            // Composited over `bg_deep` (0.48) inside `SplitView`, 0.54 yields ~0.76 effective
            // opacity — classy frosted glass while keeping sidebar and main pane clearly layered.
            content: 0.54,
            modal: 0.72,
            float: 0.68,
            reader: 0.70,
        }
    } else {
        SurfaceAlpha {
            sidebar: 0.54,
            // Composited over `bg_deep` (0.54) inside `SplitView`, 0.58 yields ~0.81 effective.
            content: 0.58,
            modal: 0.74,
            float: 0.70,
            reader: 0.72,
        }
    }
}

/// Returns `true` when `color` has dark perceptual luminance (`< 0.5`).
pub fn is_color_dark(color: Color) -> bool {
    (0.299 * color.r + 0.587 * color.g + 0.114 * color.b) < 0.5
}

/// Resolve the active reader canvas backdrop color from `ReaderBackdrop` and the active `Kit`.
/// Applies translucent frosted alpha whenever transparency/blur is enabled so the compositor
/// blur (`ext_background_effect_v1`) shows through reader margins as well.
pub fn backdrop_color(backdrop: ReaderBackdrop, k: &Kit) -> Color {
    let base = backdrop.rgba().map_or(k.c.bg_deep, to_color);
    if k.metrics.popup_backdrop.is_some() {
        base.alpha(surface_alpha(is_color_dark(k.c.bg_base)).reader)
    } else {
        base.alpha(1.0)
    }
}

/// Build Ruka's unified `Kit` for light or dark appearance, optionally applying a built-in
/// or custom theme override, while respecting system text scale, corner rounding,
/// touch-control sizing, compositor blur (`ext_background_effect_v1` / macOS vibrancy),
/// increased contrast, and reduced transparency.
#[allow(clippy::too_many_arguments)]
pub fn ruka_kit(
    dark: bool,
    system_text_scale: f32,
    rounding: CardRounding,
    compositor_blur: bool,
    reduced_transparency: bool,
    increased_contrast: bool,
    touch_controls: bool,
    builtin: Option<&BuiltinTheme>,
    custom: Option<&CustomTheme>,
) -> Kit {
    let resolved_dark = custom.map_or(dark, |c| c.dark);
    let mut kit = Kit::neutral(resolved_dark).with_text_scale(system_text_scale);
    if let Some(theme) = custom {
        apply_palette(&mut kit, &theme.colors);
    } else if let Some(preset) = builtin.filter(|b| b.id != "neutral") {
        apply_palette(&mut kit, &builtin_to_palette(preset.variant(resolved_dark)));
    }
    kit.radius = rounding.kit_radius();
    // Generous libadwaita-inspired touch targets when `cx.touch_controls()` is active;
    // balanced, comfortable pointer sizing otherwise.
    let ib = |size, radius, icon| IconButtonMetrics { size, radius, icon };
    kit.metrics.icon_button = Some(if touch_controls {
        BySize {
            mini: ib(32.0, kit.radius.sm, 16.0),
            small: ib(38.0, kit.radius.md, 19.0),
            regular: ib(44.0, kit.radius.md, 21.0),
            large: ib(48.0, kit.radius.lg, 23.0),
            extra_large: ib(52.0, kit.radius.lg, 25.0),
        }
    } else {
        BySize {
            mini: ib(24.0, kit.radius.sm, 14.0),
            small: ib(30.0, kit.radius.sm, 16.0),
            regular: ib(36.0, kit.radius.md, 18.0),
            large: ib(40.0, kit.radius.md, 20.0),
            extra_large: ib(46.0, kit.radius.lg, 22.0),
        }
    });
    if !reduced_transparency {
        let a = surface_alpha(resolved_dark);
        let blur_sigma = if compositor_blur { 20.0 } else { 14.0 };
        kit.metrics.popup_backdrop = Some(PopupBackdrop::frosted(blur_sigma, a.float));
        // Distinct layered glass hierarchy:
        // - Sidebars (`bg_deep`) are more translucent so the wallpaper/windows glow through.
        // - Main content panes (`bg_base`, `page`) are noticeably more opaque for crisp contrast.
        // - Dialogs/modals (`layer_01`) and floating chrome (`surface_float`) match the theme.
        // Note: `Kit::neutral` sets `surface_float = t.text` (white in dark mode!), so derive it
        // from `layer_01` instead so floating bars/scrubber/toasts always follow the active theme.
        let float_base = kit.c.layer_01;
        kit.c.bg_deep = kit.c.bg_deep.alpha(a.sidebar);
        kit.c.bg_base = kit.c.bg_base.alpha(a.content);
        kit.c.page = kit.c.page.alpha(a.content);
        kit.c.layer_01 = kit.c.layer_01.alpha(a.modal);
        kit.c.surface_float = float_base.alpha(a.float);
        // Keep text and icons crisp over translucent blurred glass: make secondary inks opaque
        // and nudge muted/faint tokens closer to `text_base` before WCAG enforcement below.
        let ink = kit.c.text_base.alpha(1.0);
        kit.c.text_base = ink;
        kit.c.text_muted = kit.c.text_muted.alpha(1.0).mix(ink, 0.35);
        kit.c.text_faint = kit.c.text_faint.alpha(1.0).mix(ink, 0.45);
        kit.c.icon_base = kit.c.icon_base.alpha(1.0);
        kit.c.icon_muted = kit.c.icon_muted.alpha(1.0).mix(kit.c.icon_base, 0.35);
        kit.c.icon_faint = kit.c.icon_faint.alpha(1.0).mix(kit.c.icon_base, 0.45);
    }
    if increased_contrast {
        kit = kit.increased_contrast();
    }
    kit.legible_text()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruka_core::themes::find_builtin_theme;

    #[test]
    fn ruka_kit_configures_layered_blur_and_respects_reduced_transparency() {
        let frosted = ruka_kit(true, 1.0, CardRounding::Slightly, true, false, false, false, None, None);
        assert!(frosted.metrics.popup_backdrop.is_some());
        assert!(frosted.c.bg_deep.a < frosted.c.bg_base.a);
        assert!(frosted.c.bg_base.a < 1.0);
        assert!(frosted.c.page.a < 1.0);
        assert!(frosted.c.layer_01.a < 1.0);
        assert_eq!(frosted.c.text_base.a, 1.0);
        assert_eq!(frosted.c.text_muted.a, 1.0);
        assert_eq!(frosted.c.text_faint.a, 1.0);
        assert!(backdrop_color(ReaderBackdrop::PureBlack, &frosted).a < 1.0);
        assert!(backdrop_color(ReaderBackdrop::MatchTheme, &frosted).a < 1.0);

        let light_frosted = ruka_kit(false, 1.0, CardRounding::Slightly, true, false, false, false, None, None);
        assert!(light_frosted.c.bg_deep.a < light_frosted.c.bg_base.a);
        assert!(backdrop_color(ReaderBackdrop::Paper, &light_frosted).a < 1.0);

        let reduced = ruka_kit(true, 1.0, CardRounding::Slightly, true, true, false, false, None, None);
        assert!(reduced.metrics.popup_backdrop.is_none());
        assert_eq!(reduced.c.bg_base.a, 1.0);
        assert_eq!(reduced.c.bg_deep.a, 1.0);
        assert_eq!(reduced.c.layer_01.a, 1.0);
        assert_eq!(backdrop_color(ReaderBackdrop::PureBlack, &reduced).a, 1.0);

        let touch = ruka_kit(true, 1.0, CardRounding::Slightly, false, true, false, true, None, None);
        assert!(
            touch.metrics.icon_button.expect("touch metrics").regular.size
                > reduced.metrics.icon_button.expect("pointer metrics").regular.size
        );
    }

    #[test]
    fn builtin_preset_and_backdrop_apply_cleanly() {
        let nord = find_builtin_theme("nord");
        let nord_dark = ruka_kit(true, 1.0, CardRounding::Slightly, false, true, false, false, Some(nord), None);
        assert_eq!(nord_dark.c.bg_accent, to_color([0x88, 0xc0, 0xd0, 0xff]));
        let nord_light = ruka_kit(false, 1.0, CardRounding::Slightly, false, true, false, false, Some(nord), None);
        assert_eq!(nord_light.c.bg_accent, to_color([0x5e, 0x81, 0xac, 0xff]));

        let gruvbox = find_builtin_theme("gruvbox-material");
        let gb_light = ruka_kit(false, 1.0, CardRounding::Slightly, false, true, false, false, Some(gruvbox), None);
        let gb_dark = ruka_kit(true, 1.0, CardRounding::Slightly, false, true, false, false, Some(gruvbox), None);
        assert_eq!(gb_light.c.bg_base, to_color([0xfb, 0xf1, 0xc7, 0xff]));
        assert_eq!(gb_dark.c.bg_base, to_color([0x28, 0x28, 0x28, 0xff]));

        assert_eq!(backdrop_color(ReaderBackdrop::PureBlack, &nord_dark), Color::srgba_u8(0, 0, 0, 255));
        assert_eq!(backdrop_color(ReaderBackdrop::MatchTheme, &nord_dark), nord_dark.c.bg_deep);
    }
}
