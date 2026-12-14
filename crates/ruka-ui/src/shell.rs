//! Responsive application shell built directly on `rune_kit::shell`
//! (`SplitView`, `Sidebar`, `SidebarSection`, `SidebarRow`, `SidebarToggle`, `Toolbar`, `PaneState`).

use rune::{BackdropBlur, El, SystemMaterial};
use rune_kit::Kit;
use rune_kit::shell::{
    PaneState, Sidebar, SidebarRow, SidebarSection, SidebarToggle, SplitView, Toolbar,
};

use crate::icons;

/// Breakpoint below which the sidebar auto-collapses and opens full-width.
pub const COMPACT_BREAKPOINT: f32 = 720.0;

/// Primary navigation destinations in Ruka.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum NavSection {
    ContinueReading,
    #[default]
    Library,
}

impl NavSection {
    pub const ALL: &[Self] = &[Self::ContinueReading, Self::Library];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ContinueReading => "Continue Reading",
            Self::Library => "Library",
        }
    }

    pub const fn icon(self) -> &'static rune::Icon {
        match self {
            Self::ContinueReading => &icons::BOOKMARK,
            Self::Library => &icons::LIBRARY,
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
            sidebar: PaneState::new(220.0),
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
                self.sidebar = PaneState::new(220.0);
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

/// Build the unified responsive shell using `rune_kit::shell::SplitView` and `Sidebar`.
pub fn build_shell<S: 'static>(
    state: &ShellState,
    access: impl for<'a> Fn(&'a mut S) -> &'a mut ShellState + Clone + 'static,
    on_open_settings: impl Fn(&mut S) + Clone + 'static,
    settings_open: bool,
    toolbar: Toolbar,
    titlebar_inset: f32,
    main: El,
    k: &Kit,
) -> El {
    let mut section = SidebarSection::new("Ruka");
    for &nav in NavSection::ALL {
        let access_row = access.clone();
        section = section.row(
            SidebarRow::new(nav.label())
                .icon(nav.icon())
                .selected(state.active == nav)
                .on_select(move |s: &mut S, _tx| {
                    access_row(s).select(nav);
                })
                .build(k),
        );
    }

    let access_settings = access.clone();
    let prefs_section = SidebarSection::new("Preferences").row(
        SidebarRow::new("Settings")
            .icon(&icons::SETTINGS)
            .selected(settings_open)
            .on_select(move |s: &mut S, _tx| {
                let shell = access_settings(s);
                if shell.compact {
                    shell.sidebar.set_open(false);
                }
                on_open_settings(s);
            })
            .build(k),
    );

    let mut sidebar_el = Sidebar::new()
        .section(section)
        .section(prefs_section)
        .build(k)
        .system_material(SystemMaterial::Sidebar);
    if state.compact && k.metrics.popup_backdrop.is_some() {
        sidebar_el = sidebar_el.backdrop_blur(BackdropBlur::new(16.0).saturate(1.3));
    }

    let toolbar = toolbar.material(SystemMaterial::Popover);

    SplitView::new(main)
        .sidebar(
            &state.sidebar,
            move |s: &mut S| &mut access(s).sidebar,
            sidebar_el,
        )
        .toolbar(toolbar)
        .titlebar_inset(titlebar_inset)
        .sidebar_toggle(SidebarToggle::new().in_header())
        .build(k)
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
