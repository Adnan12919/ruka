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
    pub const ALL: [Self; 4] = [Self::FitPage, Self::FitWidth, Self::FitHeight, Self::Original];

    /// Cycle through `FitPage -> FitWidth -> FitHeight -> Original`.
    pub const fn next(self) -> Self {
        match self {
            Self::FitPage => Self::FitWidth,
            Self::FitWidth => Self::FitHeight,
            Self::FitHeight => Self::Original,
            Self::Original => Self::FitPage,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::FitPage => "fit-page",
            Self::FitWidth => "fit-width",
            Self::FitHeight => "fit-height",
            Self::Original => "original",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "fit-page" => Some(Self::FitPage),
            "fit-width" => Some(Self::FitWidth),
            "fit-height" => Some(Self::FitHeight),
            "original" => Some(Self::Original),
            _ => None,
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
/// Absolute floor for relative-aspect spread detection (must still be strictly landscape).
const MIN_RELATIVE_LANDSCAPE_RATIO: f32 = 1.05;
/// Multiplier over the book's median portrait page aspect ratio to flag a cropped double spread.
const RELATIVE_SPREAD_MULTIPLIER: f32 = 1.55;

/// Compute the median `width / height` aspect ratio of portrait pages (`0.35 <= ratio < 1.0`).
/// Returns `None` if no valid portrait dimensions are available yet.
pub fn median_portrait_aspect(dims: impl IntoIterator<Item = (u32, u32)>) -> Option<f32> {
    let mut ratios: Vec<f32> = dims
        .into_iter()
        .filter(|&(w, h)| w >= MIN_SPREAD_DIMENSION && h >= MIN_SPREAD_DIMENSION)
        .map(|(w, h)| w as f32 / h as f32)
        .filter(|&r| r.is_finite() && (0.35..1.0).contains(&r))
        .collect();
    if ratios.is_empty() {
        return None;
    }
    let mid = ratios.len() / 2;
    let (_, &mut upper, _) = ratios.select_nth_unstable_by(mid, f32::total_cmp);
    let median = if ratios.len() % 2 == 1 {
        upper
    } else {
        let lower = ratios[..mid]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        (lower + upper) * 0.5
    };
    Some(median.clamp(0.55, 0.85))
}

/// Returns `true` when `width x height` exceeds `threshold` (landscape double-page spread),
/// OR when it is strictly landscape (`>= 1.05`) and significantly wider in aspect ratio than
/// the book's typical single portrait page (`>= median_portrait * 1.55`).
pub fn is_wide_page_smart(
    width: u32,
    height: u32,
    threshold: f32,
    median_portrait_ratio: Option<f32>,
) -> bool {
    if width < MIN_SPREAD_DIMENSION || height < MIN_SPREAD_DIMENSION {
        return false;
    }
    let ratio = width as f32 / height as f32;
    if !ratio.is_finite() {
        return false;
    }
    if ratio >= threshold.max(1.0) {
        return true;
    }
    if let Some(base) = median_portrait_ratio {
        return ratio >= MIN_RELATIVE_LANDSCAPE_RATIO
            && ratio >= base.clamp(0.55, 0.85) * RELATIVE_SPREAD_MULTIPLIER;
    }
    false
}

/// Returns `true` when `width x height` exceeds `threshold` (landscape double-page spread).
pub fn is_wide_page_with_threshold(width: u32, height: u32, threshold: f32) -> bool {
    is_wide_page_smart(width, height, threshold, None)
}

/// Returns `true` when `width x height` represents a wide landscape spread.
pub fn is_wide_page(width: u32, height: u32) -> bool {
    is_wide_page_with_threshold(width, height, DEFAULT_SPREAD_RATIO_THRESHOLD)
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

/// Precomputed O(N) spread plan providing O(1) pair and step lookups per page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpreadPlan {
    pairs: Vec<(Option<usize>, Option<usize>)>,
    anchor_of: Vec<usize>,
    spread_index_of: Vec<usize>,
    anchors: Vec<usize>,
}

impl SpreadPlan {
    /// Build a spread plan once per archive or layout change in O(N).
    pub fn build(
        total: usize,
        direction: ReadingDirection,
        double_spread: bool,
        first_page_is_cover: bool,
        viewport_narrow: bool,
        is_wide: impl Fn(usize) -> bool,
        override_at: impl Fn(usize) -> SpreadOverride,
    ) -> Self {
        let mut pairs = Vec::new();
        let mut anchors = Vec::new();
        let mut anchor_of = vec![0; total];
        let mut spread_index_of = vec![0; total];

        if total == 0 {
            return Self {
                pairs,
                anchor_of,
                spread_index_of,
                anchors,
            };
        }

        let single_mode =
            !double_spread || direction == ReadingDirection::VerticalScroll || viewport_narrow;
        let mut i = 0;
        while i < total {
            let spread_idx = pairs.len();
            let solo = single_mode
                || is_solo_page(i, first_page_is_cover, &is_wide, &override_at);
            let partner = if !solo
                && i + 1 < total
                && !is_solo_page(i + 1, first_page_is_cover, &is_wide, &override_at)
            {
                Some(i + 1)
            } else {
                None
            };
            let pair = match direction {
                ReadingDirection::RightToLeft if partner.is_some() => (partner, Some(i)),
                _ => (Some(i), partner),
            };
            anchors.push(i);
            pairs.push(pair);
            anchor_of[i] = i;
            spread_index_of[i] = spread_idx;
            if let Some(p) = partner {
                anchor_of[p] = i;
                spread_index_of[p] = spread_idx;
                i += 2;
            } else {
                i += 1;
            }
        }

        Self {
            pairs,
            anchor_of,
            spread_index_of,
            anchors,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    pub fn spread_count(&self) -> usize {
        self.pairs.len()
    }

    /// O(1) lookup for the `(left, right)` page pair containing `page`.
    pub fn pair_for(&self, page: usize) -> (Option<usize>, Option<usize>) {
        self.spread_index_of
            .get(page)
            .and_then(|&s| self.pairs.get(s))
            .copied()
            .unwrap_or((None, None))
    }

    /// O(1) lookup for the anchor page after stepping forward/backward from `page`.
    pub fn step_from(&self, page: usize, forward: bool) -> usize {
        let Some(&spread_idx) = self.spread_index_of.get(page) else {
            return 0;
        };
        let target = if forward {
            (spread_idx + 1).min(self.anchors.len().saturating_sub(1))
        } else {
            spread_idx.saturating_sub(1)
        };
        self.anchors.get(target).copied().unwrap_or(0)
    }

    /// O(1) lookup for the canonical anchor page of the spread containing `page`.
    pub fn anchor_of(&self, page: usize) -> usize {
        self.anchor_of.get(page).copied().unwrap_or(0)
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

    #[test]
    fn spread_plan_builds_in_o_n_and_steps_in_o_1() {
        let plan = SpreadPlan::build(
            8,
            ReadingDirection::RightToLeft,
            true,
            true,
            false,
            |i| i == 3,
            |_| SpreadOverride::Auto,
        );
        assert_eq!(plan.pair_for(0), (Some(0), None));
        assert_eq!(plan.pair_for(1), (Some(2), Some(1)));
        assert_eq!(plan.pair_for(2), (Some(2), Some(1)));
        assert_eq!(plan.pair_for(3), (Some(3), None));
        assert_eq!(plan.step_from(0, true), 1);
        assert_eq!(plan.step_from(1, true), 3);
        assert_eq!(plan.step_from(3, true), 4);
        assert_eq!(plan.step_from(4, false), 3);
        assert_eq!(plan.anchor_of(2), 1);

        let empty = SpreadPlan::build(
            0,
            ReadingDirection::RightToLeft,
            true,
            true,
            false,
            |_| false,
            |_| SpreadOverride::Auto,
        );
        assert!(empty.is_empty());
        assert_eq!(empty.pair_for(0), (None, None));
        assert_eq!(empty.step_from(0, true), 0);
    }

    #[test]
    fn smart_wide_detection_catches_cropped_and_downscaled_spreads() {
        let single_pages = [(1000, 1400), (1000, 1420), (980, 1400), (1020, 1410)];
        let median = median_portrait_aspect(single_pages);
        assert!(median.is_some());
        let m = median.unwrap_or(0.0);
        assert!((m - 0.71).abs() < 0.03, "expected ~0.71, got {m}");

        // Normal single portrait page stays single-pairable.
        assert!(!is_wide_page_smart(1000, 1400, 1.25, median));
        // Square splash page stays below the strict landscape floor (1.05).
        assert!(!is_wide_page_smart(1000, 1000, 1.25, median));
        // Slightly cropped double spread (1600x1350 => 1.185 < 1.25) is now caught!
        assert!(is_wide_page_smart(1600, 1350, 1.25, median));
        // Downscaled double spread (1000x700 => 1.43 >= 1.25) is caught even though width == single.
        assert!(is_wide_page_smart(1000, 700, 1.25, median));
    }
}
