//! Single-source-of-truth theme helper built directly on `rune_kit::Kit`.
//!
//! Uses Rune's native system font resolution (`Fontique` + `Parley`) with
//! Rune's bundled Inter as fallback, and `Kit::with_text_scale` for system scale.

use rune_kit::{Kit, PopupBackdrop, Radius};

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

    pub fn radius(self, k: &Kit) -> f32 {
        k.radius.md
    }
}

/// Build Ruka's unified macOS-inspired `Kit` for light or dark appearance,
/// respecting the host system's text scale factor, corner rounding tier,
/// compositor blur (`ext_background_effect_v1` / macOS vibrancy), and reduced transparency.
pub fn ruka_kit(
    dark: bool,
    system_text_scale: f32,
    rounding: CardRounding,
    compositor_blur: bool,
    reduced_transparency: bool,
) -> Kit {
    let mut kit = Kit::neutral(dark).with_text_scale(system_text_scale);
    kit.radius = rounding.kit_radius();
    if !reduced_transparency {
        kit.metrics.popup_backdrop = Some(PopupBackdrop::frosted(20.0, 0.78));
        kit.c.surface_float = kit.c.surface_float.alpha(0.78);
        if compositor_blur {
            // Wayland `ext_background_effect_v1` and macOS `NSVisualEffectView` require
            // translucent fills (`alpha < 1.0`) on `system_material` surfaces so behind-window
            // blur composites through rather than being occluded by an opaque fill.
            kit.c.bg_base = kit.c.bg_base.alpha(0.76);
            kit.c.layer_01 = kit.c.layer_01.alpha(0.82);
        }
    }
    kit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruka_kit_configures_app_and_compositor_blur_and_respects_reduced_transparency() {
        let frosted = ruka_kit(true, 1.0, CardRounding::Slightly, true, false);
        assert!(frosted.metrics.popup_backdrop.is_some());
        assert!(frosted.c.bg_base.a < 1.0);

        let reduced = ruka_kit(true, 1.0, CardRounding::Slightly, true, true);
        assert!(reduced.metrics.popup_backdrop.is_none());
        assert_eq!(reduced.c.bg_base.a, 1.0);
    }
}
