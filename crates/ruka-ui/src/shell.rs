//! Responsive application shell built directly on `rune_kit::shell`
//! (`SplitView`, `SidebarRow`, `SidebarToggle`, `Toolbar`, `PaneState`).

use rune::{El, ScrollSpec, SystemMaterial, col, el, row, text};
use rune_kit::shell::{PaneState, SidebarRow, SidebarToggle, SplitView, Toolbar};
use rune_kit::{Kit, ScrollBar};

use crate::icons;
use crate::primitives::{apply_surface_material, ruka_scrollbar_style};

/// Breakpoint below which the sidebar auto-collapses and opens full-width.
pub const COMPACT_BREAKPOINT: f32 = 720.0;

/// Canonical sidebar row height: generous libadwaita-style hit target on touchscreens,
/// comfortable and spacious on desktop pointers.
pub fn sidebar_row_height(k: &Kit) -> f32 {
    let base = if k.touch_controls() { 46.0 } else { 36.0 };
    k.text_size(base)
}

/// Canonical sidebar row label typography inheriting system font & scale.
pub fn sidebar_row_font(k: &Kit) -> rune::TextStyle {
    if k.touch_controls() {
        k.ty.body
    } else {
        k.ty.ui
    }
}

/// Canonical helper for deriving a system-scaled [`rune::TextStyle`] from a `Kit` style.
pub fn scaled_text_style(base: rune::TextStyle, size: f32, line_height: f32, k: &Kit) -> rune::TextStyle {
    let mut style = base;
    style.size = k.text_size(size);
    style.lh(k.text_size(line_height))
}

/// Canonical sidebar section header typography — always clearly larger and stronger
/// than the rows inside the section, inheriting the system font and scale.
pub fn sidebar_header_font(k: &Kit) -> rune::TextStyle {
    let base = if k.touch_controls() { 17.0 } else { 15.0 };
    scaled_text_style(k.ty.body_medium, base, base + 5.0, k)
}

/// Helper for constructing a consistent, touch-friendly [`SidebarRow`] using Ruka's
/// canonical row height and system-scaled typography.
pub fn ruka_sidebar_row(label: impl Into<String>, k: &Kit) -> SidebarRow {
    SidebarRow::new(label)
        .height(sidebar_row_height(k))
        .title_style(sidebar_row_font(k))
}

/// A titled group of rows rendered with Ruka's prominent header typography and clear
/// visual separation (consistent spacing + optional subtle hairline divider above).
pub struct RukaSidebarSection {
    pub title: String,
    pub rows: Vec<El>,
    pub divider_above: bool,
}

impl RukaSidebarSection {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            rows: Vec::new(),
            divider_above: false,
        }
    }

    pub fn row(mut self, row: El) -> Self {
        self.rows.push(row);
        self
    }

    pub fn divider_above(mut self, divider: bool) -> Self {
        self.divider_above = divider;
        self
    }

    pub fn build(self, k: &Kit) -> El {
        let mut s = col()
            .key(format!("ruka-sidebar-sec-{}", self.title))
            .role("group")
            .label(self.title.clone())
            .w_full()
            .gap(if k.touch_controls() { 4.0 } else { 2.0 });

        if self.divider_above {
            s = s.child(
                el().w_full()
                    .px(10.0)
                    .pt(6.0)
                    .pb(8.0)
                    .child(el().w_full().h(1.0).fill(k.c.border_muted)),
            );
        }

        let header = row()
            .w_full()
            .px(12.0)
            .pt(if self.divider_above { 2.0 } else { 8.0 })
            .pb(6.0)
            .center_y()
            .role("heading")
            .child(
                text(self.title)
                    .font(sidebar_header_font(k))
                    .color(k.c.text_base)
                    .truncate()
                    .shrink(),
            );

        s.child(header).children(self.rows)
    }
}

/// Build a scrollable sidebar column from [`RukaSidebarSection`] groups with consistent
/// padding, clear section separation, and an optional pinned bottom area (e.g. Settings/Actions).
pub fn build_sidebar_pane(
    sections: Vec<RukaSidebarSection>,
    bottom_sections: Vec<RukaSidebarSection>,
    sidebar_footer: Option<El>,
    k: &Kit,
) -> El {
    let mut scroll_list = col()
        .key("ruka-sidebar-list")
        .role("list")
        .w_full()
        .px(10.0)
        .pt(6.0)
        .pb(12.0)
        .gap(14.0);

    for (idx, sec) in sections.into_iter().enumerate() {
        let section = if idx > 0 {
            sec.divider_above(true)
        } else {
            sec
        };
        scroll_list = scroll_list.child(section.build(k));
    }

    let scroll_area = col()
        .key("ruka-sidebar-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(scroll_list)
        .scroll_bar_styled(ruka_scrollbar_style(k));

    let mut pane = col().w_full().h_full().child(scroll_area);

    if !bottom_sections.is_empty() {
        let mut bottom_col = col()
            .key("ruka-sidebar-bottom")
            .w_full()
            .px(10.0)
            .pt(4.0)
            .pb(10.0)
            .gap(10.0);
        for (idx, sec) in bottom_sections.into_iter().enumerate() {
            let section = if idx > 0 {
                sec.divider_above(true)
            } else {
                sec
            };
            bottom_col = bottom_col.child(section.build(k));
        }
        pane = pane
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(bottom_col);
    }

    if let Some(footer) = sidebar_footer {
        pane = pane
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(el().w_full().px(12.0).py(10.0).child(footer));
    }

    pane
}

/// Primary navigation destinations in Ruka.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NavSection {
    ContinueReading,
    #[default]
    Library,
    AniList,
}

impl NavSection {
    pub const ALL: &[Self] = &[Self::ContinueReading, Self::Library, Self::AniList];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ContinueReading => "Continue Reading",
            Self::Library => "Library",
            Self::AniList => "AniList",
        }
    }

    pub const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::ContinueReading => &icons::BOOKMARK,
            Self::Library => &icons::LIBRARY,
            Self::AniList => &icons::ANILIST,
        }
    }
}

/// App-owned shell state driving `rune_kit::shell::SplitView` and responsive collapse.
#[derive(Debug, Clone)]
pub struct ShellState {
    pub sidebar: PaneState,
    pub active: NavSection,
    compact: bool,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            sidebar: PaneState::new(240.0),
            active: NavSection::Library,
            compact: false,
        }
    }
}

impl ShellState {
    /// Adapt sidebar openness & width range when the window crosses [`COMPACT_BREAKPOINT`].
    pub fn sync_viewport(&mut self, window_width: f32) {
        let is_compact = window_width < COMPACT_BREAKPOINT;
        if is_compact != self.compact {
            self.compact = is_compact;
            if is_compact {
                self.sidebar.set_open(false);
            } else {
                self.sidebar = PaneState::new(240.0);
            }
        }
        if is_compact && self.sidebar.is_open() {
            self.sidebar = self.sidebar.range(window_width, window_width).with_width(window_width);
        }
    }

    /// Navigate to `section`, auto-hiding the sidebar in compact mode.
    pub fn is_compact(&self) -> bool {
        self.compact
    }

    pub fn select(&mut self, section: NavSection) {
        self.active = section;
        if self.compact {
            self.sidebar.set_open(false);
        }
    }
}

/// Build the unified responsive shell using `rune_kit::shell::SplitView` and Ruka's
/// canonical [`build_sidebar_pane`].
#[allow(clippy::too_many_arguments)]
pub fn build_shell<S: 'static>(
    state: &ShellState,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ShellState + Clone + 'static,
    sections: Vec<RukaSidebarSection>,
    bottom_sections: Vec<RukaSidebarSection>,
    reduced_motion: bool,
    toolbar: Toolbar,
    titlebar_inset: f32,
    sidebar_footer: Option<El>,
    main: El,
    k: &Kit,
) -> El {
    let sidebar_pane = build_sidebar_pane(sections, bottom_sections, sidebar_footer, k);

    let split = SplitView::new(main)
        .background(Some(k.c.bg_deep))
        .sidebar(
            &state.sidebar,
            move |s: &mut S| &mut access(s).sidebar,
            sidebar_pane,
        )
        .toolbar(toolbar)
        .titlebar_inset(titlebar_inset)
        .reduced_motion(reduced_motion)
        .sidebar_toggle(SidebarToggle::new().in_header())
        .build(k);

    apply_surface_material(split, k, SystemMaterial::Sidebar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_viewport_auto_collapses_and_selection_auto_hides() {
        let mut shell = ShellState::default();
        assert!(shell.sidebar.is_open());

        shell.sync_viewport(600.0);
        assert!(!shell.sidebar.is_open());

        shell.sidebar.set_open(true);
        shell.sync_viewport(600.0);
        assert!(shell.sidebar.is_open());

        shell.select(NavSection::ContinueReading);
        assert_eq!(shell.active, NavSection::ContinueReading);
        assert!(!shell.sidebar.is_open());
    }
}
