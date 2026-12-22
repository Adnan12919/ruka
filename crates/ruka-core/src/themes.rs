//! Single-source-of-truth theme catalog, reader backdrop presets, and custom
//! `$XDG_CONFIG_HOME/ruka/themes.toml` loader built on native `rune-toml`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum size allowed when reading `themes.toml` (1 MiB).
const MAX_THEMES_TOML_BYTES: u64 = 1024 * 1024;

use rune_toml::Value;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Reader canvas backdrop preset independent of UI chrome theme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderBackdrop {
    #[default]
    MatchTheme,
    PureBlack,
    Charcoal,
    Sepia,
    Paper,
}

impl ReaderBackdrop {
    pub const ALL: [Self; 5] = [
        Self::MatchTheme,
        Self::PureBlack,
        Self::Charcoal,
        Self::Sepia,
        Self::Paper,
    ];

    pub const LABELS: [&'static str; 5] = [
        "Match Theme",
        "Pure Black",
        "Charcoal",
        "Sepia",
        "Paper",
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::MatchTheme => 0,
            Self::PureBlack => 1,
            Self::Charcoal => 2,
            Self::Sepia => 3,
            Self::Paper => 4,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::PureBlack,
            2 => Self::Charcoal,
            3 => Self::Sepia,
            4 => Self::Paper,
            _ => Self::MatchTheme,
        }
    }

    pub const fn label(self) -> &'static str {
        Self::LABELS[self.index()]
    }

    /// Fixed RGBA color for this backdrop, or `None` when matching the active UI theme.
    pub const fn rgba(self) -> Option<[u8; 4]> {
        match self {
            Self::MatchTheme => None,
            Self::PureBlack => Some([0x00, 0x00, 0x00, 0xff]),
            Self::Charcoal => Some([0x18, 0x18, 0x1b, 0xff]),
            Self::Sepia => Some([0xf4, 0xec, 0xd8, 0xff]),
            Self::Paper => Some([0xfa, 0xfa, 0xf8, 0xff]),
        }
    }
}

/// Optional semantic palette overrides applied onto `rune_kit::Kit`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg_base: Option<[u8; 4]>,
    pub bg_deep: Option<[u8; 4]>,
    pub layer_01: Option<[u8; 4]>,
    pub layer_02: Option<[u8; 4]>,
    pub layer_03: Option<[u8; 4]>,
    pub text_base: Option<[u8; 4]>,
    pub text_muted: Option<[u8; 4]>,
    pub text_faint: Option<[u8; 4]>,
    pub border_base: Option<[u8; 4]>,
    pub border_strong: Option<[u8; 4]>,
    pub border_focus: Option<[u8; 4]>,
    pub accent: Option<[u8; 4]>,
    pub accent_fg: Option<[u8; 4]>,
}

/// Const-friendly semantic palette colors for a built-in theme variant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BuiltinVariant {
    pub bg_base: Option<[u8; 4]>,
    pub bg_deep: Option<[u8; 4]>,
    pub layer_01: Option<[u8; 4]>,
    pub layer_02: Option<[u8; 4]>,
    pub layer_03: Option<[u8; 4]>,
    pub text_base: Option<[u8; 4]>,
    pub text_muted: Option<[u8; 4]>,
    pub border_base: Option<[u8; 4]>,
    pub accent: Option<[u8; 4]>,
}

impl BuiltinVariant {
    pub const EMPTY: Self = Self {
        bg_base: None,
        bg_deep: None,
        layer_01: None,
        layer_02: None,
        layer_03: None,
        text_base: None,
        text_muted: None,
        border_base: None,
        accent: None,
    };
}

/// A built-in named theme preset containing both light and dark variants.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub light: BuiltinVariant,
    pub dark: BuiltinVariant,
}

impl BuiltinTheme {
    /// Return the palette colors matching the resolved `is_dark` polarity.
    pub const fn variant(&self, is_dark: bool) -> &BuiltinVariant {
        if is_dark { &self.dark } else { &self.light }
    }
}

/// Canonical built-in theme presets shared across Settings and `ruka-ui::theme`.
/// Every entry provides both a light and dark variant controlled by `ThemeMode` (`Auto`/`Light`/`Dark`).
pub const BUILTIN_THEMES: &[BuiltinTheme] = &[
    BuiltinTheme {
        id: "neutral",
        name: "Neutral",
        light: BuiltinVariant::EMPTY,
        dark: BuiltinVariant::EMPTY,
    },
    BuiltinTheme {
        id: "tokyo-night",
        name: "Tokyo Night",
        light: BuiltinVariant {
            bg_base: Some([0xe1, 0xe2, 0xe7, 0xff]),
            bg_deep: Some([0xd0, 0xd5, 0xe3, 0xff]),
            layer_01: Some([0xe9, 0xe9, 0xed, 0xff]),
            layer_02: Some([0xd5, 0xd6, 0xdb, 0xff]),
            layer_03: Some([0xc4, 0xc8, 0xda, 0xff]),
            text_base: Some([0x34, 0x3b, 0x58, 0xff]),
            text_muted: Some([0x56, 0x5f, 0x89, 0xff]),
            border_base: Some([0xbb, 0xc2, 0xd4, 0xff]),
            accent: Some([0x2e, 0x7d, 0xe9, 0xff]),
        },
        dark: BuiltinVariant {
            bg_base: Some([0x1a, 0x1b, 0x26, 0xff]),
            bg_deep: Some([0x16, 0x16, 0x1e, 0xff]),
            layer_01: Some([0x1f, 0x23, 0x35, 0xff]),
            layer_02: Some([0x24, 0x28, 0x3b, 0xff]),
            layer_03: Some([0x29, 0x2e, 0x42, 0xff]),
            text_base: Some([0xc0, 0xca, 0xf5, 0xff]),
            text_muted: Some([0x79, 0x82, 0xa9, 0xff]),
            border_base: Some([0x29, 0x2e, 0x42, 0xff]),
            accent: Some([0x7a, 0xa2, 0xf7, 0xff]),
        },
    },
    BuiltinTheme {
        id: "catppuccin",
        name: "Catppuccin",
        light: BuiltinVariant {
            bg_base: Some([0xef, 0xf1, 0xf5, 0xff]),
            bg_deep: Some([0xe6, 0xe9, 0xef, 0xff]),
            layer_01: Some([0xf4, 0xf6, 0xf9, 0xff]),
            layer_02: Some([0xe6, 0xe9, 0xef, 0xff]),
            layer_03: Some([0xdc, 0xe0, 0xe8, 0xff]),
            text_base: Some([0x4c, 0x4f, 0x69, 0xff]),
            text_muted: Some([0x6c, 0x6f, 0x85, 0xff]),
            border_base: Some([0xcc, 0xd0, 0xda, 0xff]),
            accent: Some([0x1e, 0x66, 0xf5, 0xff]),
        },
        dark: BuiltinVariant {
            bg_base: Some([0x1e, 0x1e, 0x2e, 0xff]),
            bg_deep: Some([0x18, 0x18, 0x25, 0xff]),
            layer_01: Some([0x24, 0x27, 0x3a, 0xff]),
            layer_02: Some([0x31, 0x32, 0x44, 0xff]),
            layer_03: Some([0x45, 0x47, 0x5a, 0xff]),
            text_base: Some([0xcd, 0xd6, 0xf4, 0xff]),
            text_muted: Some([0x93, 0x99, 0xb2, 0xff]),
            border_base: Some([0x31, 0x32, 0x44, 0xff]),
            accent: Some([0x89, 0xb4, 0xfa, 0xff]),
        },
    },
    BuiltinTheme {
        id: "nord",
        name: "Nord",
        light: BuiltinVariant {
            bg_base: Some([0xec, 0xef, 0xf4, 0xff]),
            bg_deep: Some([0xe5, 0xe9, 0xf0, 0xff]),
            layer_01: Some([0xf4, 0xf6, 0xf9, 0xff]),
            layer_02: Some([0xe5, 0xe9, 0xf0, 0xff]),
            layer_03: Some([0xd8, 0xde, 0xe9, 0xff]),
            text_base: Some([0x2e, 0x34, 0x40, 0xff]),
            text_muted: Some([0x4c, 0x56, 0x6a, 0xff]),
            border_base: Some([0xcb, 0xd2, 0xdf, 0xff]),
            accent: Some([0x5e, 0x81, 0xac, 0xff]),
        },
        dark: BuiltinVariant {
            bg_base: Some([0x2e, 0x34, 0x40, 0xff]),
            bg_deep: Some([0x27, 0x2c, 0x36, 0xff]),
            layer_01: Some([0x34, 0x3b, 0x48, 0xff]),
            layer_02: Some([0x3b, 0x42, 0x52, 0xff]),
            layer_03: Some([0x43, 0x4c, 0x5e, 0xff]),
            text_base: Some([0xec, 0xef, 0xf4, 0xff]),
            text_muted: Some([0xa3, 0xb0, 0xc7, 0xff]),
            border_base: Some([0x43, 0x4c, 0x5e, 0xff]),
            accent: Some([0x88, 0xc0, 0xd0, 0xff]),
        },
    },
    BuiltinTheme {
        id: "gruvbox-material",
        name: "Gruvbox Material",
        light: BuiltinVariant {
            bg_base: Some([0xfb, 0xf1, 0xc7, 0xff]),
            bg_deep: Some([0xf2, 0xe5, 0xbc, 0xff]),
            layer_01: Some([0xf4, 0xe8, 0xbe, 0xff]),
            layer_02: Some([0xee, 0xe0, 0xb7, 0xff]),
            layer_03: Some([0xe5, 0xd5, 0xad, 0xff]),
            text_base: Some([0x65, 0x47, 0x35, 0xff]),
            text_muted: Some([0x7c, 0x6f, 0x64, 0xff]),
            border_base: Some([0xd5, 0xc4, 0xa1, 0xff]),
            accent: Some([0xc3, 0x5e, 0x0a, 0xff]),
        },
        dark: BuiltinVariant {
            bg_base: Some([0x28, 0x28, 0x28, 0xff]),
            bg_deep: Some([0x1d, 0x20, 0x21, 0xff]),
            layer_01: Some([0x32, 0x30, 0x2f, 0xff]),
            layer_02: Some([0x3c, 0x38, 0x36, 0xff]),
            layer_03: Some([0x50, 0x49, 0x45, 0xff]),
            text_base: Some([0xd4, 0xbe, 0x98, 0xff]),
            text_muted: Some([0xa8, 0x99, 0x84, 0xff]),
            border_base: Some([0x50, 0x49, 0x45, 0xff]),
            accent: Some([0xe7, 0x8a, 0x4e, 0xff]),
        },
    },
];

/// Look up a built-in theme by id (falling back to the first entry, Neutral).
pub fn find_builtin_theme(id: &str) -> &'static BuiltinTheme {
    BUILTIN_THEMES
        .iter()
        .find(|t| t.id == id)
        .unwrap_or(&BUILTIN_THEMES[0])
}

/// Custom theme loaded from `$XDG_CONFIG_HOME/ruka/themes.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomTheme {
    pub name: String,
    pub dark: bool,
    pub colors: ThemePalette,
}

/// Errors produced when reading or validating `themes.toml`.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ThemeError {
    #[error("failed to parse themes.toml: {0}")]
    Parse(String),
    #[error("invalid theme definition: {0}")]
    Validation(String),
}

/// Starter `themes.toml` written on first launch (also compatible with Noctalia output).
pub const STARTER_THEMES_TOML: &str = r##"# Ruka custom themes ($XDG_CONFIG_HOME/ruka/themes.toml)
# Colors accept #RRGGBB or #RRGGBBAA hex strings.
# Select "Reload custom themes" in Settings -> Appearance after editing.

[[themes]]
name = "Tokyo Night Custom"
mode = "dark"

[themes.colors]
background = "#1a1b26"
"popover.background" = "#16161e"
foreground = "#c0caf5"
"muted.foreground" = "#7982a9"
"secondary.background" = "#24283b"
border = "#292e42"
"primary.background" = "#7aa2f7"
"primary.foreground" = "#15161e"
ring = "#7aa2f7"
"##;

/// Resolve Ruka's config directory (`$RUKA_CONFIG_DIR`, or native platform directory via `rune_core::dirs::AppDirs`).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RUKA_CONFIG_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dirs) = rune_core::dirs::AppDirs::new("ruka") {
        return dirs.config().to_path_buf();
    }
    std::env::temp_dir().join("ruka")
}

/// Default path for custom user themes (`$XDG_CONFIG_HOME/ruka/themes.toml`).
pub fn themes_toml_path() -> PathBuf {
    config_dir().join("themes.toml")
}

/// Ensure a starter `themes.toml` exists without overwriting user edits.
pub fn ensure_starter_themes_file(path: &Path) {
    if path.exists() {
        return;
    }
    let _ = rune_core::fs::write_atomic(path, STARTER_THEMES_TOML.as_bytes());
}

/// Parse `#RRGGBB` or `#RRGGBBAA` into `[r, g, b, a]`.
pub fn parse_hex_rgba(raw: &str) -> Result<[u8; 4], ThemeError> {
    let hex = raw.trim().strip_prefix('#').ok_or_else(|| {
        ThemeError::Validation(format!("color '{raw}' must start with '#'"))
    })?;
    if !hex.is_ascii() {
        return Err(ThemeError::Validation(format!(
            "color '{raw}' must contain only ASCII hex digits"
        )));
    }
    let parse_byte = |slice: &str| {
        u8::from_str_radix(slice, 16)
            .map_err(|_| ThemeError::Validation(format!("invalid hex color '{raw}'")))
    };
    match hex.len() {
        6 => Ok([
            parse_byte(&hex[0..2])?,
            parse_byte(&hex[2..4])?,
            parse_byte(&hex[4..6])?,
            0xff,
        ]),
        8 => Ok([
            parse_byte(&hex[0..2])?,
            parse_byte(&hex[2..4])?,
            parse_byte(&hex[4..6])?,
            parse_byte(&hex[6..8])?,
        ]),
        _ => Err(ThemeError::Validation(format!(
            "color '{raw}' must be #RRGGBB or #RRGGBBAA"
        ))),
    }
}

/// Parse custom themes from TOML text using native `rune-toml`.
pub fn parse_themes_toml(input: &str) -> Result<Vec<CustomTheme>, ThemeError> {
    let doc = rune_toml::parse(input).map_err(|e| ThemeError::Parse(e.to_string()))?;
    let Some(themes_val) = doc.get("themes") else {
        return Ok(Vec::new());
    };
    let Some(items) = themes_val.as_array() else {
        return Err(ThemeError::Validation(
            "`themes` must be an array of [[themes]] tables".into(),
        ));
    };

    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        if item.as_table().is_none() {
            return Err(ThemeError::Validation(format!(
                "themes[{idx}] must be a table"
            )));
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ThemeError::Validation(format!("themes[{idx}] missing non-empty name")))?
            .to_owned();

        let dark = match item.get("mode").and_then(Value::as_str) {
            Some(m) if m.eq_ignore_ascii_case("light") => false,
            Some(m) if m.eq_ignore_ascii_case("dark") => true,
            None => true,
            Some(other) => {
                return Err(ThemeError::Validation(format!(
                    "theme '{name}' has invalid mode '{other}' (expected 'dark' or 'light')"
                )));
            }
        };

        let mut colors = ThemePalette::default();
        if let Some(color_table) = item.get("colors").and_then(Value::as_table) {
            for (key, val) in color_table {
                let Some(hex_str) = val.as_str() else {
                    return Err(ThemeError::Validation(format!(
                        "theme '{name}' color '{key}' must be a hex string"
                    )));
                };
                let rgba = parse_hex_rgba(hex_str)?;
                // Accept both Rune-style keys and Yomu/Noctalia-style keys.
                match key.as_str() {
                    "background" | "bg_base" => colors.bg_base = Some(rgba),
                    "popover.background" | "bg_deep" | "tab_bar.background" => {
                        colors.bg_deep = Some(rgba);
                    }
                    "layer_01" | "tab.background" => colors.layer_01 = Some(rgba),
                    "secondary.background" | "muted.background" | "layer_02"
                    | "button.background" => colors.layer_02 = Some(rgba),
                    "secondary.hover.background" | "accent.background" | "layer_03"
                    | "button.hover.background" => colors.layer_03 = Some(rgba),
                    "foreground" | "text_base" | "popover.foreground" => {
                        colors.text_base = Some(rgba);
                    }
                    "muted.foreground" | "text_muted" => colors.text_muted = Some(rgba),
                    "text_faint" => colors.text_faint = Some(rgba),
                    "border" | "border_base" | "input.border" => colors.border_base = Some(rgba),
                    "border_strong" => colors.border_strong = Some(rgba),
                    "ring" | "border_focus" => colors.border_focus = Some(rgba),
                    "primary.background" | "button.primary.background" | "accent" | "link" => {
                        colors.accent = Some(rgba);
                    }
                    "primary.foreground" | "button.primary.foreground" | "accent_fg" => {
                        colors.accent_fg = Some(rgba);
                    }
                    _ => {}
                }
            }
        }

        out.push(CustomTheme { name, dark, colors });
    }
    Ok(out)
}

/// Read and parse custom themes from `path`. Missing files yield an empty list without error.
pub fn load_custom_themes(path: &Path) -> Result<Vec<CustomTheme>, ThemeError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(ThemeError::Parse(e.to_string())),
    };
    let mut bytes = Vec::new();
    let mut limited = file.take(MAX_THEMES_TOML_BYTES + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| ThemeError::Parse(e.to_string()))?;
    if bytes.len() as u64 > MAX_THEMES_TOML_BYTES {
        return Err(ThemeError::Validation(
            "themes.toml exceeds 1 MiB limit".into(),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|e| ThemeError::Parse(e.to_string()))?;
    parse_themes_toml(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors_and_rejects_invalid() {
        assert_eq!(parse_hex_rgba("#1a1b26").ok(), Some([0x1a, 0x1b, 0x26, 0xff]));
        assert_eq!(
            parse_hex_rgba("#414868cc").ok(),
            Some([0x41, 0x48, 0x68, 0xcc])
        );
        assert!(parse_hex_rgba("1a1b26").is_err());
        assert!(parse_hex_rgba("#fff").is_err());
        assert!(parse_hex_rgba("#zzzzzz").is_err());
        assert!(parse_hex_rgba("#😀ab").is_err());
    }

    #[test]
    fn parses_starter_and_validates_modes() {
        let themes = parse_themes_toml(STARTER_THEMES_TOML);
        assert!(themes.is_ok());
        let list = themes.unwrap_or_default();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Tokyo Night Custom");
        assert!(list[0].dark);
        assert_eq!(list[0].colors.bg_base, Some([0x1a, 0x1b, 0x26, 0xff]));
        assert_eq!(list[0].colors.accent, Some([0x7a, 0xa2, 0xf7, 0xff]));

        let bad = r#"
[[themes]]
name = "Broken"
mode = "neon"
"#;
        assert!(parse_themes_toml(bad).is_err());
    }

    #[test]
    fn backdrop_round_trips_and_exposes_fixed_colors() {
        for b in ReaderBackdrop::ALL {
            assert_eq!(ReaderBackdrop::from_index(b.index()), b);
        }
        assert!(ReaderBackdrop::MatchTheme.rgba().is_none());
        assert_eq!(ReaderBackdrop::PureBlack.rgba(), Some([0, 0, 0, 255]));
    }
}
