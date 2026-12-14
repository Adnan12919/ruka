//! Reader layout modes, double-page spread pairing, and fit configurations.

use serde::{Deserialize, Serialize};

/// Manga, comic, and webtoon reading directions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReadingDirection {
    /// Manga (right-to-left).
    #[default]
    RightToLeft,
    /// Western comics (left-to-right).
    LeftToRight,
    /// Webtoons / manhwa (continuous vertical scroll).
    VerticalScroll,
}

impl ReadingDirection {
    /// Cycle through Manga (RTL) -> Comic (LTR) -> Webtoon (VerticalScroll).
    pub const fn next(self) -> Self {
        match self {
            Self::RightToLeft => Self::LeftToRight,
            Self::LeftToRight => Self::VerticalScroll,
            Self::VerticalScroll => Self::RightToLeft,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::RightToLeft => "Manga (RTL)",
            Self::LeftToRight => "Comic (LTR)",
            Self::VerticalScroll => "Webtoon",
        }
    }
}

/// Page scaling modes mapped onto Rune's `SurfaceFit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FitMode {
    #[default]
    FitPage,
    FitWidth,
    FitHeight,
    Original,
}

impl FitMode {
    /// Cycle through `FitPage -> FitWidth -> FitHeight -> Original`.
    pub const fn next(self) -> Self {
        match self {
            Self::FitPage => Self::FitWidth,
            Self::FitWidth => Self::FitHeight,
            Self::FitHeight => Self::Original,
            Self::Original => Self::FitPage,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FitPage => "Fit Page",
            Self::FitWidth => "Fit Width",
            Self::FitHeight => "Fit Height",
            Self::Original => "Original Size",
        }
    }
}

/// Minimum width-to-height aspect ratio to treat a page as a pre-stitched wide spread.
pub const DEFAULT_SPREAD_RATIO_THRESHOLD: f32 = 1.25;
const MIN_SPREAD_DIMENSION: u32 = 200;

/// Returns `true` when `width x height` represents a wide landscape spread.
pub fn is_wide_page(width: u32, height: u32) -> bool {
    width >= MIN_SPREAD_DIMENSION
        && height >= MIN_SPREAD_DIMENSION
        && (width as f32 / height as f32) >= DEFAULT_SPREAD_RATIO_THRESHOLD
}

/// Per-page override for double-page spread pairing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpreadOverride {
    #[default]
    Auto,
    ForceSingle,
    ForceSpread,
}

impl SpreadOverride {
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::ForceSingle,
            Self::ForceSingle => Self::ForceSpread,
            Self::ForceSpread => Self::Auto,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Spread: Auto",
            Self::ForceSingle => "Spread: Force Single",
            Self::ForceSpread => "Spread: Force Pair",
        }
    }
}

/// Compute `(left_page, right_page)` indices for the current view in O(1).
pub fn spread_pair(
    current: usize,
    total: usize,
    direction: ReadingDirection,
    double_spread: bool,
) -> (Option<usize>, Option<usize>) {
    smart_spread_pair(
        current,
        total,
        direction,
        double_spread,
        false,
        false,
        |_| false,
        |_| SpreadOverride::Auto,
    )
}

fn is_solo_page(
    idx: usize,
    first_page_is_cover: bool,
    is_wide: &impl Fn(usize) -> bool,
    override_at: &impl Fn(usize) -> SpreadOverride,
) -> bool {
    match override_at(idx) {
        SpreadOverride::ForceSingle => true,
        SpreadOverride::ForceSpread => false,
        SpreadOverride::Auto => (first_page_is_cover && idx == 0) || is_wide(idx),
    }
}

/// Compute `(left_page, right_page)` indices with cover isolation, wide-page detection,
/// per-page overrides, and narrow-viewport fallback in O(1).
#[allow(clippy::too_many_arguments)]
pub fn smart_spread_pair(
    current: usize,
    total: usize,
    direction: ReadingDirection,
    double_spread: bool,
    first_page_is_cover: bool,
    viewport_narrow: bool,
    is_wide: impl Fn(usize) -> bool,
    override_at: impl Fn(usize) -> SpreadOverride,
) -> (Option<usize>, Option<usize>) {
    if total == 0 || current >= total {
        return (None, None);
    }
    if !double_spread || direction == ReadingDirection::VerticalScroll || viewport_narrow {
        return (Some(current), None);
    }
    if is_solo_page(current, first_page_is_cover, &is_wide, &override_at) {
        return (Some(current), None);
    }
    let partner = if current + 1 < total
        && !is_solo_page(current + 1, first_page_is_cover, &is_wide, &override_at)
    {
        Some(current + 1)
    } else {
        None
    };
    match direction {
        ReadingDirection::RightToLeft => (partner, Some(current)),
        ReadingDirection::LeftToRight => (Some(current), partner),
        ReadingDirection::VerticalScroll => (Some(current), None),
    }
}

/// Compute the next/previous anchor page respecting solo covers and wide spreads in O(1).
#[allow(clippy::too_many_arguments)]
pub fn step_spread_page(
    current: usize,
    total: usize,
    direction: ReadingDirection,
    double_spread: bool,
    forward: bool,
    first_page_is_cover: bool,
    viewport_narrow: bool,
    is_wide: impl Fn(usize) -> bool,
    override_at: impl Fn(usize) -> SpreadOverride,
) -> usize {
    if total == 0 {
        return 0;
    }
    if !double_spread || direction == ReadingDirection::VerticalScroll || viewport_narrow {
        return if forward {
            (current + 1).min(total - 1)
        } else {
            current.saturating_sub(1)
        };
    }

    if forward {
        let (l, r) = smart_spread_pair(
            current,
            total,
            direction,
            true,
            first_page_is_cover,
            false,
            &is_wide,
            &override_at,
        );
        let showing_two = l.is_some() && r.is_some();
        let step = if showing_two { 2 } else { 1 };
        (current + step).min(total - 1)
    } else {
        if current == 0 {
            return 0;
        }
        let prev = current - 1;
        if is_solo_page(prev, first_page_is_cover, &is_wide, &override_at) {
            return prev;
        }
        if prev == 0 {
            return 0;
        }
        let prev2 = prev - 1;
        if is_solo_page(prev2, first_page_is_cover, &is_wide, &override_at) {
            prev
        } else {
            prev2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_pair_orders_rtl_and_ltr_correctly() {
        assert_eq!(
            spread_pair(0, 10, ReadingDirection::RightToLeft, true),
            (Some(1), Some(0))
        );
        assert_eq!(
            spread_pair(0, 10, ReadingDirection::LeftToRight, true),
            (Some(0), Some(1))
        );
        assert_eq!(
            spread_pair(9, 10, ReadingDirection::RightToLeft, true),
            (None, Some(9))
        );
        assert_eq!(
            spread_pair(2, 10, ReadingDirection::VerticalScroll, true),
            (Some(2), None)
        );
    }

    #[test]
    fn smart_spread_handles_cover_wide_pages_overrides_and_narrow_viewports() {
        let wide = |idx: usize| idx == 3;
        let auto = |_: usize| SpreadOverride::Auto;

        // Cover page 0 renders solo when first_page_is_cover = true.
        assert_eq!(
            smart_spread_pair(0, 8, ReadingDirection::RightToLeft, true, true, false, wide, auto),
            (Some(0), None)
        );
        assert_eq!(
            step_spread_page(0, 8, ReadingDirection::RightToLeft, true, true, true, false, wide, auto),
            1
        );

        // Page 1 pairs with page 2 (RTL: [2, 1]).
        assert_eq!(
            smart_spread_pair(1, 8, ReadingDirection::RightToLeft, true, true, false, wide, auto),
            (Some(2), Some(1))
        );
        assert_eq!(
            step_spread_page(1, 8, ReadingDirection::RightToLeft, true, true, true, false, wide, auto),
            3
        );

        // Wide page 3 renders solo and stepping forward advances by 1 to page 4.
        assert_eq!(
            smart_spread_pair(3, 8, ReadingDirection::LeftToRight, true, true, false, wide, auto),
            (Some(3), None)
        );
        assert_eq!(
            step_spread_page(3, 8, ReadingDirection::LeftToRight, true, true, true, false, wide, auto),
            4
        );
        // Stepping back from 4 lands on solo wide page 3, not 2.
        assert_eq!(
            step_spread_page(4, 8, ReadingDirection::LeftToRight, true, false, true, false, wide, auto),
            3
        );

        // Narrow viewport collapses to single page.
        assert_eq!(
            smart_spread_pair(1, 8, ReadingDirection::LeftToRight, true, true, true, wide, auto),
            (Some(1), None)
        );

        // Per-page ForceSingle prevents pairing.
        let force_single = |idx: usize| {
            if idx == 2 {
                SpreadOverride::ForceSingle
            } else {
                SpreadOverride::Auto
            }
        };
        assert_eq!(
            smart_spread_pair(1, 8, ReadingDirection::LeftToRight, true, true, false, wide, force_single),
            (Some(1), None)
        );
    }
}
