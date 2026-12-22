//! Explicit CLI argument parsing and opt-in XDG desktop entry installation.
//! No desktop or icon files are ever written unsolicited on normal app launch.

use std::path::{Path, PathBuf};

/// Parsed command-line options for Ruka.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CliArgs {
    pub open_path: Option<PathBuf>,
    pub force_vim: bool,
    pub install_desktop: bool,
    pub install_icons: bool,
}

/// Scalable SVG emblem installed by `--install-icons` or Settings -> About & System.
pub const RUKA_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" fill="none">
  <rect width="64" height="64" rx="14" fill="#18181b"/>
  <path d="M12 18c6.5-2.2 14.5-2.2 20 1.8 5.5-4 13.5-4 20-1.8v30c-6.5-2.2-14.5-2.2-20 1.8-5.5-4-13.5-4-20-1.8V18Z" stroke="#fafafa" stroke-width="3.2" stroke-linejoin="round"/>
  <path d="M32 20v29" stroke="#7aa2f7" stroke-width="3.2" stroke-linecap="round"/>
</svg>
"##;

/// Parse CLI flags cleanly (`--vim`, `--vim-mode`, `--install-desktop`, `--install-icons`, or a `.cbz` path).
pub fn parse_cli_args(args: impl IntoIterator<Item = String>) -> CliArgs {
    let mut out = CliArgs::default();
    for arg in args.into_iter().skip(1) {
        match arg.as_str() {
            "--vim" | "--vim-mode" => out.force_vim = true,
            "--install-desktop" => out.install_desktop = true,
            "--install-icons" => out.install_icons = true,
            other if !other.starts_with('-') && out.open_path.is_none() => {
                out.open_path = Some(PathBuf::from(other));
            }
            _ => {}
        }
    }
    out
}

fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("ruka-share"))
}

/// Escape a path for use inside a quoted freedesktop Desktop Entry `Exec=` value.
fn escape_desktop_exec_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out
}

/// Build the freedesktop `.desktop` entry contents pointing to `exec_path`.
pub fn desktop_entry_content(exec_path: &Path) -> String {
    let exec = escape_desktop_exec_arg(&exec_path.to_string_lossy());
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=Ruka\n\
Comment=Native GPU-accelerated CBZ manga and comic book reader\n\
Exec=\"{exec}\" %f\n\
Icon=ruka\n\
Terminal=false\n\
Categories=Graphics;Viewer;\n\
MimeType=application/vnd.comicbook+zip;application/x-cbz;\n"
    )
}

/// Install Ruka's `.desktop` entry explicitly into `$XDG_DATA_HOME/applications/ruka.desktop`.
pub fn install_desktop_entry(exec_path: &Path) -> std::io::Result<PathBuf> {
    let apps_dir = xdg_data_home().join("applications");
    let target = apps_dir.join("ruka.desktop");
    rune_core::fs::write_atomic(&target, desktop_entry_content(exec_path).as_bytes())?;
    Ok(target)
}

/// Install Ruka's scalable SVG icon explicitly into `$XDG_DATA_HOME/icons/hicolor/scalable/apps/ruka.svg`.
pub fn install_desktop_icon() -> std::io::Result<PathBuf> {
    let icon_dir = xdg_data_home().join("icons/hicolor/scalable/apps");
    let target = icon_dir.join("ruka.svg");
    rune_core::fs::write_atomic(&target, RUKA_ICON_SVG.as_bytes())?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vim_install_and_path_flags() {
        let parsed = parse_cli_args([
            "ruka".into(),
            "--vim".into(),
            "--install-desktop".into(),
            "--install-icons".into(),
            "/comics/vol1.cbz".into(),
        ]);
        assert!(parsed.force_vim);
        assert!(parsed.install_desktop);
        assert!(parsed.install_icons);
        assert_eq!(parsed.open_path, Some(PathBuf::from("/comics/vol1.cbz")));
    }

    #[test]
    fn desktop_entry_references_exec_icon_and_cbz_mime() {
        let content = desktop_entry_content(Path::new("/usr/bin/ruka-app"));
        assert!(content.contains("Exec=\"/usr/bin/ruka-app\" %f"));
        assert!(content.contains("Icon=ruka"));
        assert!(content.contains("application/vnd.comicbook+zip"));
        assert!(RUKA_ICON_SVG.contains("<svg"));
    }
}
