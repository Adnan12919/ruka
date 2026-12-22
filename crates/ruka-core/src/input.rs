//! Single-source-of-truth keybinding registry supporting Standard (default) and
//! first-party Vim input modes.

use serde::{Deserialize, Serialize};

/// Active input mode across the entire application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputMode {
    #[default]
    Standard,
    Vim,
}

/// Semantic actions shared across key dispatch, Settings display, tooltips, and context menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    NextPage,
    PrevPage,
    TurnLeft,
    TurnRight,
    ScrollDown,
    ScrollUp,
    FirstPage,
    LastPage,
    ToggleDoubleSpread,
    FitPage,
    FitWidth,
    FitHeight,
    FitOriginal,
    CycleFit,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleFullscreen,
    ToggleBookmark,
    ToggleBookmarksDrawer,
    ToggleIncognito,
    ToggleWebtoon,
    CycleSpreadOverride,
    ShowReaderInfo,
    ToggleHelp,
    PrevVolume,
    NextVolume,
    FocusSearch,
    OpenSettings,
    OpenArchive,
    ToggleSidebar,
    ExitOrClose,
}

/// A single shortcut definition rendered in Settings, tooltips, and context menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeybindingEntry {
    pub action: Action,
    pub label: &'static str,
    pub standard_hint: &'static str,
    pub vim_hint: &'static str,
}

impl KeybindingEntry {
    /// Returns the human-readable shortcut hint for the active input mode.
    pub const fn hint(&self, mode: InputMode) -> &'static str {
        match mode {
            InputMode::Standard => self.standard_hint,
            InputMode::Vim => self.vim_hint,
        }
    }
}

/// Canonical list of all application keybindings for both Standard and Vim modes.
pub const KEYBINDINGS: &[KeybindingEntry] = &[
    KeybindingEntry {
        action: Action::NextPage,
        label: "Next Page",
        standard_hint: "Space",
        vim_hint: "l / Space",
    },
    KeybindingEntry {
        action: Action::PrevPage,
        label: "Previous Page",
        standard_hint: "Shift+Space",
        vim_hint: "h / Shift+Space",
    },
    KeybindingEntry {
        action: Action::ScrollDown,
        label: "Scroll Down",
        standard_hint: "Down",
        vim_hint: "j",
    },
    KeybindingEntry {
        action: Action::ScrollUp,
        label: "Scroll Up",
        standard_hint: "Up",
        vim_hint: "k",
    },
    KeybindingEntry {
        action: Action::FirstPage,
        label: "First Page",
        standard_hint: "Home",
        vim_hint: "gg",
    },
    KeybindingEntry {
        action: Action::LastPage,
        label: "Last Page",
        standard_hint: "End",
        vim_hint: "G",
    },
    KeybindingEntry {
        action: Action::ToggleDoubleSpread,
        label: "Double-Page Spread",
        standard_hint: "D",
        vim_hint: "d",
    },
    KeybindingEntry {
        action: Action::FitPage,
        label: "Fit Page",
        standard_hint: "1",
        vim_hint: "z1",
    },
    KeybindingEntry {
        action: Action::FitWidth,
        label: "Fit Width",
        standard_hint: "2",
        vim_hint: "z2",
    },
    KeybindingEntry {
        action: Action::FitOriginal,
        label: "Original Size",
        standard_hint: "3",
        vim_hint: "z3",
    },
    KeybindingEntry {
        action: Action::FitHeight,
        label: "Fit Height",
        standard_hint: "4",
        vim_hint: "z4",
    },
    KeybindingEntry {
        action: Action::CycleFit,
        label: "Cycle Fit Mode",
        standard_hint: "Tab",
        vim_hint: "Tab",
    },
    KeybindingEntry {
        action: Action::ZoomIn,
        label: "Zoom In",
        standard_hint: "+",
        vim_hint: "+",
    },
    KeybindingEntry {
        action: Action::ZoomOut,
        label: "Zoom Out",
        standard_hint: "-",
        vim_hint: "-",
    },
    KeybindingEntry {
        action: Action::ZoomReset,
        label: "Reset Zoom",
        standard_hint: "0",
        vim_hint: "0",
    },
    KeybindingEntry {
        action: Action::ToggleFullscreen,
        label: "Fullscreen",
        standard_hint: "F",
        vim_hint: "f",
    },
    KeybindingEntry {
        action: Action::ToggleBookmark,
        label: "Bookmark Page",
        standard_hint: "B",
        vim_hint: "m",
    },
    KeybindingEntry {
        action: Action::PrevVolume,
        label: "Previous Volume",
        standard_hint: "[",
        vim_hint: "[",
    },
    KeybindingEntry {
        action: Action::NextVolume,
        label: "Next Volume",
        standard_hint: "]",
        vim_hint: "]",
    },
    KeybindingEntry {
        action: Action::FocusSearch,
        label: "Search Library",
        standard_hint: "Cmd/Ctrl+F",
        vim_hint: "/",
    },
    KeybindingEntry {
        action: Action::OpenSettings,
        label: "Settings",
        standard_hint: "Cmd/Ctrl+,",
        vim_hint: "Cmd/Ctrl+,",
    },
    KeybindingEntry {
        action: Action::OpenArchive,
        label: "Open Archive",
        standard_hint: "Cmd/Ctrl+O",
        vim_hint: "Cmd/Ctrl+O",
    },
    KeybindingEntry {
        action: Action::ToggleSidebar,
        label: "Toggle Sidebar",
        standard_hint: "Cmd/Ctrl+\\",
        vim_hint: "Cmd/Ctrl+\\",
    },
    KeybindingEntry {
        action: Action::ExitOrClose,
        label: "Close / Back",
        standard_hint: "Esc",
        vim_hint: "Esc",
    },
    KeybindingEntry {
        action: Action::ShowReaderInfo,
        label: "Reader Info HUD",
        standard_hint: "i",
        vim_hint: "i",
    },
    KeybindingEntry {
        action: Action::ToggleHelp,
        label: "Keyboard Shortcuts Help",
        standard_hint: "?",
        vim_hint: "?",
    },
    KeybindingEntry {
        action: Action::ToggleBookmarksDrawer,
        label: "Bookmarks Drawer",
        standard_hint: "Cmd/Ctrl+B",
        vim_hint: "zb / Cmd/Ctrl+B",
    },
    KeybindingEntry {
        action: Action::ToggleIncognito,
        label: "Incognito Mode",
        standard_hint: "Cmd/Ctrl+Shift+I",
        vim_hint: "Cmd/Ctrl+Shift+I",
    },
    KeybindingEntry {
        action: Action::ToggleWebtoon,
        label: "Toggle Webtoon Mode",
        standard_hint: "w",
        vim_hint: "w",
    },
    KeybindingEntry {
        action: Action::CycleSpreadOverride,
        label: "Cycle Spread Override",
        standard_hint: "s",
        vim_hint: "zs",
    },
];

/// Look up the active shortcut hint for `action` in `mode` (used by tooltips & menus).
pub fn shortcut_hint(action: Action, mode: InputMode) -> &'static str {
    KEYBINDINGS
        .iter()
        .find(|entry| entry.action == action)
        .map_or("", |entry| entry.hint(mode))
}

/// Framework-agnostic key representation mapped from Rune's `KeyEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPress<'a> {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Tab,
    Escape,
    Command(char),
    Text(&'a str),
}

/// Resolve a key press into a semantic [`Action`] according to the active [`InputMode`].
/// Tracks `pending_g` for Vim's `gg` first-page sequence.
pub fn resolve_key(
    mode: InputMode,
    pending_g: &mut bool,
    key: KeyPress<'_>,
    shift: bool,
) -> Option<Action> {
    let was_g = std::mem::take(pending_g);

    match key {
        KeyPress::Escape => return Some(Action::ExitOrClose),
        KeyPress::Tab => return Some(Action::CycleFit),
        KeyPress::Command(ch) => {
            return match ch.to_ascii_lowercase() {
                'f' => Some(Action::FocusSearch),
                ',' => Some(Action::OpenSettings),
                'o' => Some(Action::OpenArchive),
                '\\' => Some(Action::ToggleSidebar),
                'b' => Some(Action::ToggleBookmarksDrawer),
                'i' if shift => Some(Action::ToggleIncognito),
                _ => None,
            };
        }
        KeyPress::Text("?") => return Some(Action::ToggleHelp),
        KeyPress::Text(t) if t.eq_ignore_ascii_case("i") => return Some(Action::ShowReaderInfo),
        KeyPress::Text(t) if t.eq_ignore_ascii_case("w") => return Some(Action::ToggleWebtoon),
        _ => {}
    }

    match mode {
        InputMode::Standard => match key {
            KeyPress::Right => Some(Action::TurnRight),
            KeyPress::Left => Some(Action::TurnLeft),
            KeyPress::Down => Some(Action::ScrollDown),
            KeyPress::Up => Some(Action::ScrollUp),
            KeyPress::Home => Some(Action::FirstPage),
            KeyPress::End => Some(Action::LastPage),
            KeyPress::Text(" ") => Some(if shift {
                Action::PrevPage
            } else {
                Action::NextPage
            }),
            KeyPress::Text("1") => Some(Action::FitPage),
            KeyPress::Text("2") => Some(Action::FitWidth),
            KeyPress::Text("3") => Some(Action::FitOriginal),
            KeyPress::Text("4") => Some(Action::FitHeight),
            KeyPress::Text("+" | "=") => Some(Action::ZoomIn),
            KeyPress::Text("-") => Some(Action::ZoomOut),
            KeyPress::Text("0") => Some(Action::ZoomReset),
            KeyPress::Text(t) if t.eq_ignore_ascii_case("d") => Some(Action::ToggleDoubleSpread),
            KeyPress::Text(t) if t.eq_ignore_ascii_case("s") => Some(Action::CycleSpreadOverride),
            KeyPress::Text(t) if t.eq_ignore_ascii_case("f") => Some(Action::ToggleFullscreen),
            KeyPress::Text(t) if t.eq_ignore_ascii_case("b") => Some(Action::ToggleBookmark),
            KeyPress::Text("[") => Some(Action::PrevVolume),
            KeyPress::Text("]") => Some(Action::NextVolume),
            _ => None,
        },
        InputMode::Vim => match key {
            KeyPress::Text("g") => {
                if was_g {
                    Some(Action::FirstPage)
                } else {
                    *pending_g = true;
                    None
                }
            }
            KeyPress::Text("G") => Some(Action::LastPage),
            KeyPress::Text("l") => Some(Action::NextPage),
            KeyPress::Text("h") => Some(Action::PrevPage),
            KeyPress::Right => Some(Action::TurnRight),
            KeyPress::Left => Some(Action::TurnLeft),
            KeyPress::Text(" ") => Some(if shift {
                Action::PrevPage
            } else {
                Action::NextPage
            }),
            KeyPress::Text("j") => Some(Action::ScrollDown),
            KeyPress::Text("k") => Some(Action::ScrollUp),
            KeyPress::Text("d") => Some(Action::ToggleDoubleSpread),
            KeyPress::Text("f") => Some(Action::ToggleFullscreen),
            KeyPress::Text("m") => Some(Action::ToggleBookmark),
            KeyPress::Text("[") => Some(Action::PrevVolume),
            KeyPress::Text("]") => Some(Action::NextVolume),
            KeyPress::Text("/") => Some(Action::FocusSearch),
            KeyPress::Text("+" | "=") => Some(Action::ZoomIn),
            KeyPress::Text("-") => Some(Action::ZoomOut),
            KeyPress::Text("0") => Some(Action::ZoomReset),
            _ => None,
        },
    }
}

/// Parsed Vim ex-command (`:double`, `:single`, `:layout`, `:incognito`, `:help`, `:q`, `:<page>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExCommand {
    Double,
    Single,
    Layout,
    Incognito,
    Help,
    Quit,
    Page(usize),
}

/// Parse a Vim ex-command string (with or without leading `:`).
pub fn parse_ex_command(raw: &str) -> Option<ExCommand> {
    let cmd = raw.trim().strip_prefix(':').unwrap_or(raw.trim()).trim();
    if cmd.is_empty() {
        return None;
    }
    if let Ok(page_1based) = cmd.parse::<usize>() {
        return (page_1based > 0).then(|| ExCommand::Page(page_1based - 1));
    }
    match cmd.to_ascii_lowercase().as_str() {
        "double" | "spread" => Some(ExCommand::Double),
        "single" => Some(ExCommand::Single),
        "layout" | "mode" => Some(ExCommand::Layout),
        "incognito" | "private" => Some(ExCommand::Incognito),
        "help" | "h" => Some(ExCommand::Help),
        "q" | "quit" | "close" => Some(ExCommand::Quit),
        _ => None,
    }
}

/// Opt-in Vim modal state supporting counts (`5j`, `12G`), chords (`gg`, `zd`, `zs`),
/// named marks (`ma`, `'a`, `''`), and ex-command input (`:double`, `:12`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VimState {
    pub count: Option<u32>,
    pub pending_g: bool,
    pub pending_z: bool,
    pub pending_mark: bool,
    pub pending_quote: bool,
    pub command_open: bool,
    pub command_buf: String,
}

impl VimState {
    pub fn has_pending(&self) -> bool {
        self.count.is_some()
            || self.pending_g
            || self.pending_z
            || self.pending_mark
            || self.pending_quote
            || self.command_open
    }

    pub fn clear_pending(&mut self) {
        self.count = None;
        self.pending_g = false;
        self.pending_z = false;
        self.pending_mark = false;
        self.pending_quote = false;
        self.command_open = false;
        self.command_buf.clear();
    }

    pub fn push_digit(&mut self, digit: u32) {
        let next = self.count.unwrap_or(0).saturating_mul(10).saturating_add(digit);
        self.count = Some(next.min(9_999));
    }

    pub fn take_count(&mut self) -> Option<u32> {
        self.count.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mode_is_standard_and_hints_switch_cleanly() {
        assert_eq!(InputMode::default(), InputMode::Standard);
        assert_eq!(
            shortcut_hint(Action::ScrollDown, InputMode::Standard),
            "Down"
        );
        assert_eq!(shortcut_hint(Action::ScrollDown, InputMode::Vim), "j");
        assert_eq!(
            shortcut_hint(Action::FocusSearch, InputMode::Standard),
            "Cmd/Ctrl+F"
        );
        assert_eq!(shortcut_hint(Action::FocusSearch, InputMode::Vim), "/");
    }

    #[test]
    fn resolves_standard_and_vim_sequences_accurately() {
        let mut g = false;
        assert_eq!(
            resolve_key(InputMode::Standard, &mut g, KeyPress::Right, false),
            Some(Action::TurnRight)
        );
        assert_eq!(
            resolve_key(InputMode::Standard, &mut g, KeyPress::Left, false),
            Some(Action::TurnLeft)
        );
        assert_eq!(
            resolve_key(InputMode::Standard, &mut g, KeyPress::Text(" "), false),
            Some(Action::NextPage)
        );
        assert_eq!(
            resolve_key(InputMode::Standard, &mut g, KeyPress::Text("j"), false),
            None
        );

        assert_eq!(
            resolve_key(InputMode::Vim, &mut g, KeyPress::Text("g"), false),
            None
        );
        assert!(g);
        assert_eq!(
            resolve_key(InputMode::Vim, &mut g, KeyPress::Text("g"), false),
            Some(Action::FirstPage)
        );
        assert!(!g);
        assert_eq!(
            resolve_key(InputMode::Vim, &mut g, KeyPress::Text("G"), true),
            Some(Action::LastPage)
        );
        assert_eq!(
            resolve_key(InputMode::Vim, &mut g, KeyPress::Text("/"), false),
            Some(Action::FocusSearch)
        );
    }

    #[test]
    fn vim_state_tracks_counts_and_parses_ex_commands() {
        let mut vim = VimState::default();
        assert!(!vim.has_pending());
        vim.push_digit(1);
        vim.push_digit(2);
        assert!(vim.has_pending());
        assert_eq!(vim.take_count(), Some(12));
        assert!(!vim.has_pending());

        vim.pending_z = true;
        vim.clear_pending();
        assert!(!vim.has_pending());

        assert_eq!(parse_ex_command(":double"), Some(ExCommand::Double));
        assert_eq!(parse_ex_command("single"), Some(ExCommand::Single));
        assert_eq!(parse_ex_command(":layout"), Some(ExCommand::Layout));
        assert_eq!(parse_ex_command(":15"), Some(ExCommand::Page(14)));
        assert_eq!(parse_ex_command(":0"), None);
        assert_eq!(parse_ex_command(":unknown"), None);
        assert_eq!(
            resolve_key(InputMode::Standard, &mut false, KeyPress::Text("s"), false),
            Some(Action::CycleSpreadOverride)
        );
    }
}
