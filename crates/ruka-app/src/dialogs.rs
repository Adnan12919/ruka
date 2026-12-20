//! Shared dialog and preferences UI: Settings, Help cheat sheet, Properties, and Confirm.

use ruka_core::cover_cache::{clear_cover_cache, cover_cache_dir};
use ruka_core::input::{Action, InputMode, KEYBINDINGS, KeybindingEntry};
use ruka_core::library::{LibraryEntry, LibraryFilter, LibraryIndex, SortBy, format_utc_timestamp};
use ruka_core::memory::{gpu_budget_tiers, system_memory_budget};
use ruka_core::persistence::{PersistedSettings, ThemeMode, default_state_path};
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_core::themes::{BUILTIN_THEMES, BuiltinTheme, ReaderBackdrop, themes_toml_path};
use ruka_ui::icons;
use ruka_ui::primitives::{apply_frost, apply_surface_material, scroll_view, scroll_x_strip};
use ruka_ui::theme::{CardRounding, surface_alpha};
use rune::{Color, El, FileDialogOptions, ScrollSpec, SystemMaterial, Tx, col, el, icon, row, text};
use rune_kit::shell::{Sidebar, SidebarRow, SidebarSection, SidebarToggle, SplitView, Toolbar};
use rune_kit::{
    Badge, Button, ButtonSkin, ButtonVariant, CopyButton, Dialog, Divider, IconButton, Keybind,
    Progress, SegmentedControl, Switch, TextInput,
};

use crate::desktop::{install_desktop_entry, install_desktop_icon};
use crate::state::{ConfirmAction, SettingsTab, State, WorkerOut};

/// Grouped preference card in Apple System Settings / GNOME Adwaita style.
pub fn pref_group(title: &str, rows: Vec<El>, k: &rune_kit::Kit) -> El {
    let mut group = col()
        .w_full()
        .min_w(0.0)
        .radius(k.radius.lg)
        .continuous_corners()
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base);

    let len = rows.len();
    for (idx, item) in rows.into_iter().enumerate() {
        group = group.child(item);
        if idx + 1 < len {
            group = group.child(Divider::horizontal().build(k));
        }
    }

    col()
        .w_full()
        .gap(8.0)
        .child(
            text(title)
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .px(4.0),
        )
        .child(group)
}

/// Single preference row with optional leading icon, title, optional subtitle, and trailing control.
pub fn pref_row_icon(
    glyph: Option<&'static rune::Icon>,
    title: &str,
    subtitle: Option<&str>,
    control: El,
    k: &rune_kit::Kit,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_base));
    if let Some(sub) = subtitle {
        copy = copy.child(text(sub).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }
    let mut r = row()
        .w_full()
        .px(14.0)
        .py(11.0)
        .gap(12.0)
        .center_y();
    if let Some(g) = glyph {
        r = r.child(icon(g, 16.0).color(k.c.icon_muted));
    }
    r.child(copy).child(control)
}

/// Single preference row with title, optional subtitle, and trailing control.
pub fn pref_row(title: &str, subtitle: Option<&str>, control: El, k: &rune_kit::Kit) -> El {
    pref_row_icon(None, title, subtitle, control, k)
}

/// Return a frosted-glass copy of `k` for secondary surfaces (Settings, dialogs, modals, drawers)
/// using the canonical `surface_alpha` hierarchy when transparency/blur is enabled, or solid
/// surfaces when reduced transparency is active.
/// IMPORTANT: leave `layer_02`/`layer_03` untouched because `Kit::neutral` defines them as
/// low-alpha overlay tints (`control_track`/`control_off`); forcing them to `alpha(1.0)` turns
/// Light-mode cards solid dark and Dark-mode cards solid white!
fn glass_modal_kit(k: &rune_kit::Kit) -> rune_kit::Kit {
    let mut out = k.clone();
    if k.metrics.popup_backdrop.is_some() {
        let dark = k.c.bg_base.r < 0.5 && k.c.bg_base.g < 0.5 && k.c.bg_base.b < 0.5;
        let a = surface_alpha(dark);
        let float_base = out.c.layer_01;
        out.c.bg_deep = out.c.bg_deep.alpha(a.sidebar);
        out.c.bg_base = out.c.bg_base.alpha(a.content);
        out.c.page = out.c.page.alpha(a.content);
        out.c.layer_01 = out.c.layer_01.alpha(a.modal);
        out.c.surface_float = float_base.alpha(a.float);
    } else {
        out.c.bg_base = out.c.bg_base.alpha(1.0);
        out.c.bg_deep = out.c.bg_deep.alpha(1.0);
        out.c.page = out.c.page.alpha(1.0);
        out.c.layer_01 = out.c.layer_01.alpha(1.0);
        out.c.surface_float = out.c.layer_01;
    }
    out
}

fn danger_button_skin(k: &rune_kit::Kit) -> ButtonSkin {
    ButtonSkin {
        fill: k.c.danger.bg,
        hover: k.c.danger.bg.alpha((k.c.danger.bg.a + 0.14).min(1.0)),
        ring: Some((1.0, k.c.danger.border)),
        ink: k.c.danger.fg,
        icon: k.c.danger.fg,
        ..ButtonSkin::for_variant(k, ButtonVariant::Ghost)
    }
}

fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

fn swatch_color(rgba: Option<[u8; 4]>, fallback: Color) -> Color {
    rgba.map_or(fallback, |[r, g, b, a]| Color::srgba_u8(r, g, b, a))
}

fn theme_preset_card(
    preset: &'static BuiltinTheme,
    is_dark: bool,
    selected: bool,
    k: &rune_kit::Kit,
) -> El {
    let variant = preset.variant(is_dark);
    let bg = swatch_color(
        variant.bg_base,
        if is_dark {
            Color::srgba_u8(0x18, 0x18, 0x1b, 0xff)
        } else {
            Color::srgba_u8(0xf4, 0xf4, 0xf5, 0xff)
        },
    );
    let surface = swatch_color(
        variant.layer_02,
        if is_dark {
            Color::srgba_u8(0x27, 0x27, 0x2a, 0xff)
        } else {
            Color::srgba_u8(0xe4, 0xe4, 0xe7, 0xff)
        },
    );
    let accent = swatch_color(variant.accent, k.c.bg_accent);
    let border_color = if selected {
        k.c.border_focus
    } else {
        k.c.border_base
    };
    let id = preset.id;
    let name = preset.name;

    let swatch = row()
        .w_full()
        .h(34.0)
        .radius(k.radius.sm)
        .clip_rounded(k.radius.sm)
        .border(1.0, k.c.border_base)
        .child(el().grow(2.0).h_full().fill(bg))
        .child(el().grow(1.0).h_full().fill(surface))
        .child(el().w(14.0).h_full().fill(accent));

    let label_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(name)
                .font(k.ty.small_medium)
                .color(k.c.text_base)
                .grow(1.0)
                .max_lines(1),
        )
        .child(if selected {
            icon(&icons::CHECK, 13.0).color(k.c.border_focus)
        } else {
            el()
        });

    k.apply_interaction_motion(
        col()
            .key(format!("settings-theme-{id}"))
            .w(128.0)
            .min_w(0.0)
            .padding(8.0)
            .gap(6.0)
            .radius(k.radius.md)
            .continuous_corners()
            .fill(if selected { k.c.layer_03 } else { k.c.layer_01 })
            .border(if selected { 1.5 } else { 1.0 }, border_color)
            .hover_fill(k.c.layer_03)
            .on_press(move |st: &mut State| {
                st.custom_theme = None;
                st.builtin_theme = id.to_owned();
                st.show_toast(format!("Theme: {name}"));
                st.schedule_save();
            })
            .child(swatch)
            .child(label_row),
    )
}

fn backdrop_swatch(backdrop: ReaderBackdrop, k: &rune_kit::Kit) -> El {
    let chip_color = backdrop.rgba().map_or(k.c.bg_deep, |[r, g, b, a]| {
        Color::srgba_u8(r, g, b, a)
    });
    el().size(12.0, 12.0)
        .radius(6.0)
        .fill(chip_color)
        .border(1.0, k.c.border_strong)
}

fn shortcut_group_entries(group: &str) -> Vec<&'static KeybindingEntry> {
    KEYBINDINGS
        .iter()
        .filter(|e| match group {
            "navigation" => matches!(
                e.action,
                Action::NextPage
                    | Action::PrevPage
                    | Action::ScrollDown
                    | Action::ScrollUp
                    | Action::FirstPage
                    | Action::LastPage
                    | Action::PrevVolume
                    | Action::NextVolume
            ),
            "view" => matches!(
                e.action,
                Action::FitPage
                    | Action::FitWidth
                    | Action::FitHeight
                    | Action::FitOriginal
                    | Action::CycleFit
                    | Action::ZoomIn
                    | Action::ZoomOut
                    | Action::ZoomReset
                    | Action::ToggleFullscreen
            ),
            "reader" => matches!(
                e.action,
                Action::ToggleDoubleSpread
                    | Action::ToggleWebtoon
                    | Action::CycleSpreadOverride
                    | Action::ToggleBookmark
                    | Action::ToggleBookmarksDrawer
                    | Action::ToggleIncognito
                    | Action::ShowReaderInfo
            ),
            _ => matches!(
                e.action,
                Action::FocusSearch
                    | Action::OpenSettings
                    | Action::OpenArchive
                    | Action::ToggleSidebar
                    | Action::ToggleHelp
                    | Action::ExitOrClose
            ),
        })
        .collect()
}

fn add_folder_button(label: &str, k: &rune_kit::Kit) -> El {
    Button::new(label)
        .icon(&icons::PLUS)
        .on_press(|_: &mut State, tx: &mut Tx| {
            let opts = FileDialogOptions {
                title: "Select Manga/Comic Folder".into(),
                ..Default::default()
            };
            tx.open_folder(opts, |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.scan_folder(path);
                }
            });
        })
        .build(k)
}

fn reveal_button(path: std::path::PathBuf, help: &str, k: &rune_kit::Kit) -> El {
    IconButton::new(&icons::FOLDER_OPEN)
        .help(help)
        .on_press(move |_: &mut State, tx: &mut Tx| {
            let _ = tx.reveal_path(&path);
        })
        .build(k)
}

fn settings_pane_content(s: &State, out: Option<&WorkerOut>, k: &rune_kit::Kit) -> El {
    let vim_on = s.input_mode == InputMode::Vim;
    let heading = col()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(icon(s.settings_tab.icon(), 18.0).color(k.c.text_accent))
                .child(
                    text(s.settings_tab.label())
                        .font(k.ty.body_medium)
                        .color(k.c.text_base),
                ),
        )
        .child(
            text(s.settings_tab.subtitle())
                .font(k.ty.caption())
                .color(k.c.text_muted),
        )
        .child(Divider::horizontal().build(k));

    let body = match s.settings_tab {
        SettingsTab::Appearance => {
            let theme_control = SegmentedControl::new(
                &ThemeMode::LABELS,
                Some(s.theme_mode.index()),
            )
            .fit()
            .label("Theme Mode")
            .icons(&[Some(&icons::THEME_AUTO), Some(&icons::SUN), Some(&icons::MOON)])
            .on_pick(|st: &mut State, idx, _| {
                st.theme_mode = ThemeMode::from_index(idx);
                st.schedule_save();
            })
            .build(k);

            let is_dark = matches!(s.theme_mode, ThemeMode::Dark)
                || (matches!(s.theme_mode, ThemeMode::System)
                    && (0.299 * k.c.bg_base.r + 0.587 * k.c.bg_base.g + 0.114 * k.c.bg_base.b)
                        < 0.5);
            let preset_grid = scroll_x_strip(
                "settings-theme-strip",
                20.0,
                BUILTIN_THEMES.iter().fold(
                    row().gap(8.0).px(14.0).py(12.0),
                    |acc, preset| {
                        let selected = s.custom_theme.is_none() && s.builtin_theme == preset.id;
                        acc.child(theme_preset_card(preset, is_dark, selected, k))
                    },
                ),
                k,
            );

            let mut backdrop_seg = SegmentedControl::new(
                &ReaderBackdrop::LABELS,
                Some(s.reader_backdrop.index()),
            )
            .fit()
            .scrolls(true)
            .label("Reader Backdrop")
            .on_pick(|st: &mut State, idx, _| {
                st.reader_backdrop = ReaderBackdrop::from_index(idx);
                st.show_toast(format!("Backdrop: {}", st.reader_backdrop.label()));
                st.schedule_save();
            });
            for (i, b) in ReaderBackdrop::ALL.into_iter().enumerate() {
                backdrop_seg = backdrop_seg.icon_el(i, backdrop_swatch(b, k));
            }
            let backdrop_grid = scroll_x_strip(
                "settings-backdrop-strip",
                18.0,
                row().px(14.0).py(12.0).child(backdrop_seg.build(k)),
                k,
            );

            let rounding_control = SegmentedControl::new(
                &CardRounding::LABELS,
                Some(s.card_rounding.index()),
            )
            .fit()
            .label("Card Corner Rounding")
            .on_pick(|st: &mut State, idx, _| {
                st.card_rounding = CardRounding::from_index(idx);
                st.schedule_save();
            })
            .build(k);

            let preview_tile = col()
                .w(68.0)
                .radius(k.radius.md)
                .continuous_corners()
                .clip_rounded(k.radius.md)
                .fill(k.c.layer_03)
                .border(1.0, k.c.border_strong)
                .child(el().w_full().h(46.0).fill(k.c.bg_deep))
                .child(
                    col()
                        .w_full()
                        .px(6.0)
                        .py(6.0)
                        .gap(4.0)
                        .child(el().w_full().h(4.0).radius(2.0).fill(k.c.text_muted))
                        .child(el().w(34.0).h(3.0).radius(2.0).fill(k.c.bg_accent)),
                );

            let blur_switch = Switch::new(s.transparency_blur)
                .on_toggle(|st: &mut State| {
                    st.transparency_blur = !st.transparency_blur;
                    st.schedule_save();
                })
                .build(k);

            let themes_path = themes_toml_path();
            let mut custom_rows = vec![pref_row(
                "Custom Themes File",
                Some(&themes_path.to_string_lossy()),
                row()
                    .gap(6.0)
                    .center_y()
                    .child(Badge::new(format!("{}", s.custom_themes.len())).build(k))
                    .child(CopyButton::new(themes_path.to_string_lossy().into_owned()).build(k))
                    .child(reveal_button(themes_path.clone(), "Reveal themes.toml", k))
                    .child(
                        Button::new("Reload")
                            .icon(&icons::REFRESH)
                            .on_press(|st: &mut State| st.reload_custom_themes())
                            .build(k),
                    ),
                k,
            )];
            if !s.custom_themes.is_empty() {
                let mut pills = row().gap(8.0).px(14.0).py(12.0);
                for theme in &s.custom_themes {
                    let selected = s.custom_theme.as_deref() == Some(theme.name.as_str());
                    let name = theme.name.clone();
                    let accent = swatch_color(theme.colors.accent, k.c.bg_accent);
                    let border = if selected {
                        k.c.border_focus
                    } else {
                        k.c.border_base
                    };
                    pills = pills.child(
                        row()
                            .px(10.0)
                            .py(6.0)
                            .gap(7.0)
                            .center_y()
                            .radius(k.radius.md)
                            .continuous_corners()
                            .fill(if selected { k.c.layer_03 } else { k.c.layer_01 })
                            .border(if selected { 1.5 } else { 1.0 }, border)
                            .hover_fill(k.c.layer_03)
                            .on_press(move |st: &mut State| {
                                st.custom_theme = Some(name.clone());
                                st.show_toast(format!("Custom Theme: {name}"));
                                st.schedule_save();
                            })
                            .child(el().size(12.0, 12.0).radius(6.0).fill(accent))
                            .child(
                                text(&theme.name)
                                    .font(k.ty.small_medium)
                                    .color(k.c.text_base),
                            ),
                    );
                }
                custom_rows.push(scroll_x_strip("settings-custom-theme-strip", 18.0, pills, k));
            }
            if let Some(err) = s.custom_themes_error.as_deref() {
                custom_rows.push(
                    col()
                        .w_full()
                        .px(14.0)
                        .py(10.0)
                        .child(text(err).font(k.ty.caption()).color(k.c.danger.fg).wrap()),
                );
            }

            let is_default = s.settings_are_default();
            let reset_btn = Button::new("Reset to Defaults")
                .disabled(is_default)
                .on_press(|st: &mut State| st.confirm_action = Some(ConfirmAction::ResetSettings))
                .build(k);

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Theme",
                    vec![
                        pref_row_icon(Some(&icons::PALETTE), "Mode", None, theme_control, k),
                        col()
                            .w_full()
                            .min_w(0.0)
                            .child(
                                text("Presets")
                                    .font(k.ty.ui_medium)
                                    .color(k.c.text_base)
                                    .px(14.0)
                                    .pt(12.0),
                            )
                            .child(preset_grid),
                    ],
                    k,
                ))
                .child(pref_group("Reader Backdrop", vec![backdrop_grid], k))
                .child(pref_group(
                    "Surfaces",
                    vec![
                        pref_row_icon(
                            Some(&icons::EYE),
                            "Transparency & Blur",
                            None,
                            blur_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::GRID),
                            "Corner Rounding",
                            None,
                            rounding_control,
                            k,
                        ),
                        pref_row_icon(Some(&icons::FIT), "Preview", None, preview_tile, k),
                    ],
                    k,
                ))
                .child(pref_group("Custom Themes", custom_rows, k))
                .child(pref_group(
                    "Defaults",
                    vec![pref_row_icon(
                        Some(&icons::REFRESH),
                        "Reset Preferences",
                        None,
                        reset_btn,
                        k,
                    )],
                    k,
                ))
        }
        SettingsTab::Reader => {
            let dir_idx = match s.direction {
                ReadingDirection::RightToLeft => 0,
                ReadingDirection::LeftToRight => 1,
                ReadingDirection::VerticalScroll => 2,
            };
            let dir_control =
                SegmentedControl::new(&["Manga (RTL)", "Comic (LTR)", "Webtoon"], Some(dir_idx))
                    .fit()
                    .label("Reading Direction")
                    .on_pick(|st: &mut State, idx, _| {
                        st.direction = match idx {
                            1 => ReadingDirection::LeftToRight,
                            2 => ReadingDirection::VerticalScroll,
                            _ => ReadingDirection::RightToLeft,
                        };
                        if st.direction != ReadingDirection::VerticalScroll {
                            st.prev_non_webtoon_dir = st.direction;
                        }
                        st.show_toast(st.direction.label());
                        st.schedule_save();
                    })
                    .build(k);

            let fit_idx = FitMode::ALL
                .iter()
                .position(|&m| m == s.fit)
                .unwrap_or(0);
            let fit_control = SegmentedControl::new(
                &["Fit Page", "Fit Width", "Original", "Fit Height"],
                Some(fit_idx),
            )
            .fit()
            .label("Default Fit Mode")
            .on_pick(|st: &mut State, idx, tx| {
                let mode = FitMode::ALL.get(idx).copied().unwrap_or(FitMode::FitPage);
                st.apply_fit_mode(mode, tx);
                st.show_toast(mode.label());
                st.schedule_save();
            })
            .build(k);

            let spread_switch = Switch::new(s.double_spread)
                .on_toggle(|st: &mut State| {
                    st.double_spread = !st.double_spread;
                    st.show_toast(if st.double_spread {
                        "Double-Page Spread: On"
                    } else {
                        "Double-Page Spread: Off"
                    });
                    st.schedule_save();
                })
                .build(k);

            let cover_switch = Switch::new(s.first_page_is_cover)
                .on_toggle(|st: &mut State| {
                    st.first_page_is_cover = !st.first_page_is_cover;
                    st.schedule_save();
                })
                .build(k);

            let ratio_idx = if s.spread_ratio_threshold < 1.20 {
                0
            } else if s.spread_ratio_threshold < 1.30 {
                1
            } else if s.spread_ratio_threshold < 1.42 {
                2
            } else {
                3
            };
            let ratio_control =
                SegmentedControl::new(&["1.15", "1.25", "1.35", "1.50"], Some(ratio_idx))
                    .fit()
                    .label("Wide Spread Ratio")
                    .on_pick(|st: &mut State, idx, _| {
                        st.spread_ratio_threshold = match idx {
                            0 => 1.15,
                            2 => 1.35,
                            3 => 1.50,
                            _ => 1.25,
                        };
                        st.schedule_save();
                    })
                    .build(k);

            let webtoon_gapless_switch = Switch::new(s.webtoon_gapless)
                .on_toggle(|st: &mut State| {
                    st.webtoon_gapless = !st.webtoon_gapless;
                    st.schedule_save();
                })
                .build(k);

            let webtoon_pad_idx = match s.webtoon_padding as i32 {
                40 => 1,
                80 => 2,
                140 => 3,
                _ => 0,
            };
            let webtoon_pad_control =
                SegmentedControl::new(&["0 px", "40 px", "80 px", "140 px"], Some(webtoon_pad_idx))
                    .fit()
                    .label("Webtoon Side Padding")
                    .on_pick(|st: &mut State, idx, _| {
                        st.webtoon_padding = match idx {
                            1 => 40.0,
                            2 => 80.0,
                            3 => 140.0,
                            _ => 0.0,
                        };
                        st.schedule_save();
                    })
                    .build(k);

            let remember_zoom_switch = row()
                .gap(8.0)
                .center_y()
                .child(Badge::new(format!("{}%", (s.zoom_level * 100.0).round() as u32)).build(k))
                .child(
                    IconButton::new(&icons::REFRESH)
                        .help("Reset Saved Zoom to 100%")
                        .disabled((s.zoom_level - 1.0).abs() < 0.01)
                        .on_press(|st: &mut State, tx: &mut Tx| {
                            st.zoom_level = 1.0;
                            st.pending_zoom_restore = None;
                            st.zoom_pan.fit(tx);
                            st.show_toast("Zoom reset to 100%");
                            st.schedule_save();
                        })
                        .build(k),
                )
                .child(
                    Switch::new(s.remember_zoom)
                        .on_toggle(|st: &mut State| {
                            st.remember_zoom = !st.remember_zoom;
                            if st.remember_zoom {
                                st.sync_zoom_level();
                            }
                            st.schedule_save();
                        })
                        .build(k),
                );

            let incognito_switch = Switch::new(s.incognito)
                .on_toggle(|st: &mut State| st.toggle_incognito())
                .build(k);

            let vim_switch = Switch::new(vim_on)
                .on_toggle(|st: &mut State| {
                    st.input_mode = if st.input_mode == InputMode::Vim {
                        InputMode::Standard
                    } else {
                        InputMode::Vim
                    };
                    st.vim.clear_pending();
                    st.schedule_save();
                })
                .build(k);

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Layout",
                    vec![
                        pref_row_icon(
                            Some(&icons::DIR_RTL),
                            "Reading Direction",
                            None,
                            dir_control,
                            k,
                        ),
                        pref_row_icon(Some(&icons::FIT), "Default Fit", None, fit_control, k),
                        pref_row_icon(
                            Some(&icons::SPREAD),
                            "Double-Page Spread",
                            None,
                            spread_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SINGLE_PAGE),
                            "First Page as Cover",
                            None,
                            cover_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::GRID),
                            "Wide Spread Ratio",
                            Some("Width/height threshold for solo spreads"),
                            ratio_control,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Webtoon",
                    vec![
                        pref_row_icon(
                            Some(&icons::VERTICAL_SCROLL),
                            "Gapless Strip",
                            None,
                            webtoon_gapless_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::FIT),
                            "Side Padding",
                            None,
                            webtoon_pad_control,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Behavior",
                    vec![
                        pref_row_icon(
                            Some(&icons::SEARCH),
                            "Remember Zoom",
                            None,
                            remember_zoom_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::EYE_OFF),
                            "Incognito Mode",
                            Some("Pause history, bookmarks, and marks"),
                            incognito_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::KEYBOARD),
                            "Vim Mode",
                            Some("h/j/k/l, counts, marks, and :commands"),
                            vim_switch,
                            k,
                        ),
                    ],
                    k,
                ))
        }
        SettingsTab::Shortcuts => {
            let mode_control = SegmentedControl::new(
                &["Standard", "Vim"],
                Some(if vim_on { 1 } else { 0 }),
            )
            .fit()
            .label("Keymap Mode")
            .on_pick(|st: &mut State, idx, _| {
                st.input_mode = if idx == 1 {
                    InputMode::Vim
                } else {
                    InputMode::Standard
                };
                st.vim.clear_pending();
                st.schedule_save();
            })
            .build(k);

            let build_group = |title: &str, group_id: &str| {
                let rows = shortcut_group_entries(group_id)
                    .into_iter()
                    .map(|entry| {
                        let cap = Keybind::new(&[entry.hint(s.input_mode)])
                            .keep_case()
                            .build(k);
                        pref_row(entry.label, None, cap, k)
                    })
                    .collect();
                pref_group(title, rows, k)
            };

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Active Keymap",
                    vec![pref_row(
                        "Input Mode",
                        Some("All shortcuts, help overlays, tooltips, and menus update live"),
                        mode_control,
                        k,
                    )],
                    k,
                ))
                .child(build_group("Page & Volume Navigation", "navigation"))
                .child(build_group("View, Fit & Zoom", "view"))
                .child(build_group("Reader Modes & Bookmarks", "reader"))
                .child(build_group("Library & Window", "app"))
        }
        SettingsTab::Libraries => {
            let group_switch = Switch::new(s.group_series)
                .on_toggle(|st: &mut State| {
                    st.group_series = !st.group_series;
                    st.selected_series = None;
                    st.schedule_save();
                })
                .build(k);

            let card_size_control = SegmentedControl::new(
                &ruka_core::library::CardSize::LABELS,
                Some(s.card_size.index()),
            )
            .fit()
            .label("Card Size")
            .on_pick(|st: &mut State, idx, _| {
                st.card_size = ruka_core::library::CardSize::from_index(idx);
                st.schedule_save();
            })
            .build(k);

            let sort_idx = match s.sort_by {
                SortBy::Title => 0,
                SortBy::LastRead => 1,
                SortBy::Progress => 2,
                SortBy::DateAdded => 3,
            };
            let sort_control = SegmentedControl::new(
                &["Title", "Last Read", "Progress", "Date Added"],
                Some(sort_idx),
            )
            .fit()
            .label("Default Sort")
            .on_pick(|st: &mut State, idx, _| {
                st.sort_by = match idx {
                    1 => SortBy::LastRead,
                    2 => SortBy::Progress,
                    3 => SortBy::DateAdded,
                    _ => SortBy::Title,
                };
                st.schedule_save();
            })
            .build(k);

            let order_control = SegmentedControl::new(
                &["Ascending", "Descending"],
                Some(if s.sort_asc { 0 } else { 1 }),
            )
            .fit()
            .label("Sort Order")
            .on_pick(|st: &mut State, idx, _| {
                st.sort_asc = idx == 0;
                st.schedule_save();
            })
            .build(k);

            let filter_idx = match s.library_filter {
                LibraryFilter::All => 0,
                LibraryFilter::Unread => 1,
                LibraryFilter::Reading => 2,
                LibraryFilter::Completed => 3,
            };
            let filter_control = SegmentedControl::new(
                &["All", "Unread", "Reading", "Completed"],
                Some(filter_idx),
            )
            .fit()
            .label("Default Filter")
            .on_pick(|st: &mut State, idx, _| {
                st.library_filter = match idx {
                    1 => LibraryFilter::Unread,
                    2 => LibraryFilter::Reading,
                    3 => LibraryFilter::Completed,
                    _ => LibraryFilter::All,
                };
                st.schedule_save();
            })
            .build(k);

            let mut folder_rows: Vec<El> = vec![
                pref_row(
                    "Auto-Watch Folders",
                    Some("Automatically detect added or removed CBZ files via native filesystem events"),
                    Switch::new(s.watch_folders)
                        .on_toggle(|st: &mut State| {
                            st.watch_folders = !st.watch_folders;
                            st.sync_watcher();
                            st.show_toast(if st.watch_folders {
                                "Auto-watch enabled"
                            } else {
                                "Auto-watch disabled"
                            });
                            st.schedule_save();
                        })
                        .build(k),
                    k,
                ),
                pref_row(
                    "Add Library Folder",
                    Some("Scan a directory recursively for .cbz archives"),
                    add_folder_button("Add Folder", k),
                    k,
                ),
            ];
            for folder in &s.library_folders {
                let rescan_path = folder.clone();
                let remove_path = folder.clone();
                let reveal_path = folder.clone();
                let label = folder.to_string_lossy().into_owned();
                let actions = row()
                    .gap(4.0)
                    .child(reveal_button(reveal_path, "Reveal in File Manager", k))
                    .child(
                        IconButton::new(&icons::REFRESH)
                            .help("Rescan Folder")
                            .on_press(move |st: &mut State| st.scan_folder(rescan_path.clone()))
                            .build(k),
                    )
                    .child(
                        IconButton::new(&icons::TRASH)
                            .help("Remove Folder")
                            .on_press(move |st: &mut State| {
                                st.library_folders.retain(|p| p != &remove_path);
                                st.sync_watcher();
                                st.schedule_save();
                            })
                            .build(k),
                    );
                folder_rows.push(pref_row(&label, None, actions, k));
            }
            if s.library_folders.is_empty() {
                folder_rows.push(
                    col().w_full().px(14.0).py(10.0).child(
                        text("No folders configured yet.")
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    ),
                );
            }

            let cache_bytes = out.map_or(0, |o| o.cover_cache_bytes);
            let total_budget = system_memory_budget();
            let (resident, volatile) = gpu_budget_tiers(total_budget);

            let data_group = pref_group(
                "Data & Cache",
                vec![
                    pref_row(
                        "Disk Cover Cache",
                        Some("Cached cover thumbnails for instant library startup"),
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(Badge::new(format_bytes(cache_bytes)).build(k))
                            .child(
                                IconButton::new(&icons::TRASH)
                                    .help("Clear Cover Cache")
                                    .on_press(|st: &mut State| {
                                        let _ = clear_cover_cache(&cover_cache_dir());
                                        if let Ok(mut guard) = st.out.lock() {
                                            guard.cover_cache_bytes = 0;
                                        }
                                        if let Some(tx) = &st.import_tx {
                                            let _ = tx.send(crate::state::ImportCmd::RefreshStats);
                                        }
                                        st.show_toast("Cover cache cleared");
                                    })
                                    .build(k),
                            ),
                        k,
                    ),
                    pref_row(
                        "GPU Page Cache Budget",
                        Some(&format!(
                            "Resident {} · Volatile {} (adaptive from host RAM)",
                            format_bytes(resident),
                            format_bytes(volatile),
                        )),
                        Badge::new(format_bytes(total_budget)).build(k),
                        k,
                    ),
                    pref_row(
                        "Reading Progress",
                        Some("Reset last-read pages, bookmarks, and Vim marks for all volumes"),
                        IconButton::new(&icons::REFRESH)
                            .help("Reset Reading Progress")
                            .on_press(|st: &mut State| {
                                st.confirm_action = Some(ConfirmAction::ResetProgress);
                            })
                            .build(k),
                        k,
                    ),
                    pref_row(
                        "Library Index",
                        Some("Remove all indexed CBZ entries and metadata (files stay on disk)"),
                        IconButton::new(&icons::TRASH)
                            .help("Clear Library Index")
                            .on_press(|st: &mut State| {
                                st.confirm_action = Some(ConfirmAction::ClearLibrary);
                            })
                            .build(k),
                        k,
                    ),
                ],
                k,
            );

            let count_badge = Badge::new(format!("{}", s.remote_sources.len())).build(k);
            let remote_sub = if s.remote_sources.is_empty() {
                "No Komga, OPDS, or WebDAV sources configured (Phase 5)"
            } else {
                "Configured remote sources sync progress and chapters"
            };

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Library Display",
                    vec![
                        pref_row(
                            "Group by Series",
                            Some("Group volumes by ComicInfo series, override, or parent folder"),
                            group_switch,
                            k,
                        ),
                        pref_row(
                            "Card Size",
                            Some("Adjust manga cover card dimensions across library views"),
                            card_size_control,
                            k,
                        ),
                        pref_row(
                            "Default Sort",
                            Some("Choose how library entries are ordered"),
                            sort_control,
                            k,
                        ),
                        pref_row(
                            "Sort Direction",
                            Some("Ascending or descending sort order"),
                            order_control,
                            k,
                        ),
                        pref_row(
                            "Default Filter",
                            Some("Filter library by reading completion state"),
                            filter_control,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group("Local Folders", folder_rows, k))
                .child(data_group)
                .child(pref_group(
                    "Remote Sources",
                    vec![pref_row(
                        "Komga, OPDS & WebDAV",
                        Some(remote_sub),
                        count_badge,
                        k,
                    )],
                    k,
                ))
        }
        SettingsTab::About => {
            let state_path = default_state_path();
            let themes_path = themes_toml_path();
            let lib_count = out.map_or(0, |o| o.library.len());
            let total_budget = system_memory_budget();
            let (resident, volatile) = gpu_budget_tiers(total_budget);

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Application",
                    vec![
                        pref_row(
                            "Ruka",
                            Some("Native GPU-accelerated CBZ manga and comic book reader built on Rune"),
                            Badge::new(format!("v{}", env!("CARGO_PKG_VERSION"))).build(k),
                            k,
                        ),
                        pref_row(
                            "Supported Formats",
                            Some("Zero-extraction streaming .cbz archives"),
                            Badge::new("JPEG · PNG · AVIF · JXL").build(k),
                            k,
                        ),
                        pref_row(
                            "Indexed Library",
                            Some("Volumes and configured watch folders"),
                            Badge::new(format!(
                                "{lib_count} volumes · {} folders",
                                s.library_folders.len()
                            ))
                            .build(k),
                            k,
                        ),
                        pref_row(
                            "Memory Budget",
                            Some("Adaptive host RAM cache split into GPU tiers"),
                            Badge::new(format!(
                                "{} ({} / {})",
                                format_bytes(total_budget),
                                format_bytes(resident),
                                format_bytes(volatile),
                            ))
                            .build(k),
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Files & Config",
                    vec![
                        pref_row(
                            "State File",
                            Some(&state_path.to_string_lossy()),
                            row()
                                .gap(4.0)
                                .center_y()
                                .child(CopyButton::new(state_path.to_string_lossy().into_owned()).build(k))
                                .child(reveal_button(state_path.clone(), "Reveal state.json", k)),
                            k,
                        ),
                        pref_row(
                            "Themes File",
                            Some(&themes_path.to_string_lossy()),
                            row()
                                .gap(4.0)
                                .center_y()
                                .child(CopyButton::new(themes_path.to_string_lossy().into_owned()).build(k))
                                .child(reveal_button(themes_path.clone(), "Reveal themes.toml", k)),
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Desktop Integration",
                    vec![
                        pref_row(
                            "Linux Desktop Entry",
                            Some("Install ~/.local/share/applications/ruka.desktop for .cbz file associations"),
                            Button::new("Install Entry")
                                .icon(&icons::DOWNLOAD)
                                .on_press(|st: &mut State| {
                                    if let Ok(exe) = std::env::current_exe() {
                                        match install_desktop_entry(&exe) {
                                            Ok(path) => st.show_toast(format!(
                                                "Installed {}",
                                                path.to_string_lossy()
                                            )),
                                            Err(err) => st.show_toast(format!("Install failed: {err}")),
                                        }
                                    } else {
                                        st.show_toast("Could not locate executable path");
                                    }
                                })
                                .build(k),
                            k,
                        ),
                        pref_row(
                            "Application Icon",
                            Some("Install scalable SVG icon to ~/.local/share/icons/hicolor/scalable/apps/ruka.svg"),
                            Button::new("Install Icon")
                                .icon(&icons::DOWNLOAD)
                                .on_press(|st: &mut State| match install_desktop_icon() {
                                    Ok(path) => st.show_toast(format!(
                                        "Installed {}",
                                        path.to_string_lossy()
                                    )),
                                    Err(err) => st.show_toast(format!("Install failed: {err}")),
                                })
                                .build(k),
                            k,
                        ),
                    ],
                    k,
                ))
        }
    };

    scroll_view(
        ScrollSpec::default(),
        col()
            .w_full()
            .px(28.0)
            .py(22.0)
            .gap(18.0)
            .child(heading)
            .child(body),
        k,
    )
}

pub fn settings_modal(
    s: &State,
    out: Option<&WorkerOut>,
    viewport: [f32; 2],
    reduced_motion: bool,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) {
    if !s.settings_open {
        return;
    }
    let ks = glass_modal_kit(k);
    let dialog_w = (viewport[0] - 48.0).clamp(520.0, 1080.0);
    let dialog_h = (viewport[1] - 48.0).clamp(400.0, 740.0);

    let pref_section = SidebarSection::new("Preferences")
        .row(
            SidebarRow::new(SettingsTab::Appearance.label())
                .icon(SettingsTab::Appearance.icon())
                .selected(s.settings_tab == SettingsTab::Appearance)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Appearance)
                .build(&ks),
        )
        .row(
            SidebarRow::new(SettingsTab::Reader.label())
                .icon(SettingsTab::Reader.icon())
                .selected(s.settings_tab == SettingsTab::Reader)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Reader)
                .build(&ks),
        )
        .row(
            SidebarRow::new(SettingsTab::Libraries.label())
                .icon(SettingsTab::Libraries.icon())
                .selected(s.settings_tab == SettingsTab::Libraries)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Libraries)
                .build(&ks),
        );

    let system_section = SidebarSection::new("Input & System")
        .row(
            SidebarRow::new(SettingsTab::Shortcuts.label())
                .icon(SettingsTab::Shortcuts.icon())
                .selected(s.settings_tab == SettingsTab::Shortcuts)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Shortcuts)
                .build(&ks),
        )
        .row(
            SidebarRow::new(SettingsTab::About.label())
                .icon(SettingsTab::About.icon())
                .selected(s.settings_tab == SettingsTab::About)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::About)
                .build(&ks),
        );

    // `SplitView` paints `ks.c.bg_deep` once behind the entire Settings shell (including the
    // sidebar header band, toolbar strip, and sidebar body), and `clipped_shell` attaches one
    // compositor blur region (`ext_background_effect_v1`) covering the entire dialog seamlessly.
    let sidebar_el = Sidebar::new()
        .section(pref_section)
        .section(system_section)
        .build(&ks);

    let close_btn = IconButton::new(&icons::CLOSE)
        .help("Close Preferences")
        .shortcut("Esc")
        .on_press(|st: &mut State| st.settings_open = false)
        .build(&ks);

    let toolbar = Toolbar::new()
        .title("Preferences")
        .trailing(close_btn);

    let main_pane = col()
        .w_full()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(settings_pane_content(s, out, &ks));

    let split = SplitView::new(main_pane)
        .background(Some(ks.c.bg_deep))
        .sidebar(
            &s.settings_sidebar,
            |st: &mut State| &mut st.settings_sidebar,
            sidebar_el,
        )
        .toolbar(toolbar)
        .titlebar_inset(0.0)
        .window_drag(false)
        .reduced_motion(reduced_motion)
        .main_min_width(320.0)
        .sidebar_toggle(
            SidebarToggle::new()
                .in_header()
                .labels("Show settings sidebar", "Hide settings sidebar"),
        )
        .sidebar_toggle_key("settings-sidebar-toggle")
        .pane_keys(
            "settings-sidebar-pane",
            "settings-main-pane",
            "settings-inspector-pane",
        )
        .region_labels("Settings categories", "Settings options")
        .build(&ks);

    // Apply BOTH in-window `backdrop_blur` (to blur Ruka's own sidebar/covers behind the modal)
    // and compositor `system_material` (to blur the desktop behind the window via Wayland).
    let clipped_shell = apply_surface_material(
        apply_frost(
            el().w_full()
                .h_full()
                .radius(ks.radius.lg)
                .continuous_corners()
                .clip_rounded(ks.radius.lg)
                .child(split),
            &ks,
        ),
        &ks,
        SystemMaterial::Popover,
    );

    // Clear the outer Dialog wrapper fill so `SplitView`'s sidebar (`bg_deep`) and main pane
    // (`bg_base`) paint directly over compositor blur without a 3rd stacked background layer.
    let mut dialog_kit = ks.clone();
    dialog_kit.c.layer_01 = Color::TRANSPARENT;

    Dialog::new("settings-modal", "Preferences")
        .open(true)
        .modal(true)
        .header(false)
        .body_padded(false)
        .body_scrollable(false)
        .click_outside(false)
        .width(dialog_w)
        .height(dialog_h)
        .on_close(|st: &mut State| st.settings_open = false)
        .child(clipped_shell)
        .build(&dialog_kit, overlays);
}

/// Help / shortcut cheat sheet driven directly from `ruka_core::input::KEYBINDINGS`.
pub fn help_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    if !s.help_open {
        return;
    }
    let vim_on = s.input_mode == InputMode::Vim;
    let mode_badge = Badge::new(if vim_on { "Vim Mode" } else { "Standard Mode" }).build(k);
    let mut rows = Vec::with_capacity(KEYBINDINGS.len() + 1);
    rows.push(pref_row(
        "Active Input Mode",
        Some("Toggle Standard / Vim mode in Preferences -> Reader"),
        mode_badge,
        k,
    ));
    for entry in KEYBINDINGS {
        let cap = Keybind::new(&[entry.hint(s.input_mode)])
            .keep_case()
            .build(k);
        rows.push(pref_row(entry.label, None, cap, k));
    }
    let body = col()
        .w_full()
        .px(18.0)
        .py(16.0)
        .child(pref_group("Shortcuts", rows, k));

    let k = &glass_modal_kit(k);
    Dialog::new("help-dialog", "Keyboard Shortcuts")
        .open(true)
        .width(520.0)
        .height(500.0)
        .on_close(|st: &mut State| st.help_open = false)
        .child(apply_surface_material(
            apply_frost(scroll_view(ScrollSpec::default(), body, k), k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}

/// Book details modal matching Yomu's rich volume inspector (cover, progress, metadata, actions).
pub fn details_modal(
    s: &State,
    out: Option<&WorkerOut>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) {
    let Some(path) = s.details_path.as_deref() else {
        return;
    };
    let Some(out) = out else {
        return;
    };
    let Some(entry) = out.library.get_by_path(path) else {
        return;
    };
    let k = &glass_modal_kit(k);
    let exists = !out.missing_paths.contains(path);
    let open_path = path.to_path_buf();
    let restart_path = path.to_path_buf();
    let reveal_path = path.to_path_buf();
    let prop_path = path.to_path_buf();
    let remove_path = path.to_path_buf();

    let cover_box = el()
        .size(144.0, 204.0)
        .radius(k.radius.lg)
        .continuous_corners()
        .clip_rounded(k.radius.lg)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base)
        .child(match out.covers.get(path) {
            Some(img) => ruka_ui::image_pipeline::cover_el(img),
            None => el()
                .w_full()
                .h_full()
                .center()
                .child(icon(&icons::READER, 32.0).color(k.c.icon_faint)),
        });

    let progress_frac = if entry.page_count > 0 && entry.last_page > 0 {
        ((entry.last_page + 1) as f32 / entry.page_count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let status_label = if !exists {
        "Missing file".to_owned()
    } else if entry.page_count == 0 {
        "Empty archive".to_owned()
    } else if entry.last_page > 0 {
        format!("Page {} of {}", entry.last_page + 1, entry.page_count)
    } else {
        format!("{} pages · Unread", entry.page_count)
    };

    let mut badges = row().gap(6.0).wrap();
    if let Some(series) = entry.series.as_deref() {
        badges = badges.child(Badge::new(series).build(k));
    }
    if let Some(num) = entry.meta.number.as_deref() {
        badges = badges.child(Badge::new(format!("#{num}")).build(k));
    }
    if let Some(writer) = entry.meta.writer.as_deref() {
        badges = badges.child(Badge::new(writer).build(k));
    }
    if let Some(year) = entry.meta.year {
        badges = badges.child(Badge::new(format!("{year}")).build(k));
    }
    if let Some(genre) = entry.meta.genre.as_deref() {
        badges = badges.child(Badge::new(genre).build(k));
    }

    let mut info_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .child(
            text(&entry.title)
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(text(status_label).font(k.ty.caption()).color(k.c.text_muted))
        .child(Progress::new(Some(progress_frac)).build(k))
        .child(badges);

    let actions = row()
        .gap(8.0)
        .wrap()
        .child(
            Button::new(if entry.last_page > 0 {
                "Continue"
            } else {
                "Read"
            })
            .icon(&icons::READER)
            .disabled(!exists)
            .on_press(move |st: &mut State| {
                st.details_path = None;
                st.open_cbz(open_path.clone());
            })
            .build(k),
        )
        .child(
            IconButton::new(&icons::REFRESH)
                .help("Start from Beginning")
                .disabled(!exists)
                .on_press(move |st: &mut State| {
                    st.details_path = None;
                    st.reset_book_progress(&restart_path);
                    st.open_cbz(restart_path.clone());
                })
                .build(k),
        )
        .child(
            IconButton::new(&icons::FOLDER_OPEN)
                .help("Reveal in File Manager")
                .disabled(!exists)
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    let _ = tx.reveal_path(&reveal_path);
                })
                .build(k),
        )
        .child(
            IconButton::new(&icons::INFO)
                .help("Properties…")
                .on_press(move |st: &mut State| {
                    st.details_path = None;
                    st.properties_path = Some(prop_path.clone());
                })
                .build(k),
        )
        .child(
            IconButton::new(&icons::TRASH)
                .variant(rune_kit::IconButtonVariant::GhostDanger)
                .help("Remove from Library…")
                .on_press(move |st: &mut State| {
                    st.details_path = None;
                    st.confirm_action = Some(ConfirmAction::RemoveBooks(vec![remove_path.clone()]));
                })
                .build(k),
        );
    info_col = info_col.child(actions);

    let mut body_col = col()
        .w_full()
        .px(20.0)
        .py(18.0)
        .gap(16.0)
        .child(row().w_full().gap(18.0).child(cover_box).child(info_col));

    if let Some(summary) = entry.meta.summary.as_deref() {
        body_col = body_col.child(pref_group(
            "Summary",
            vec![
                col()
                    .w_full()
                    .px(14.0)
                    .py(12.0)
                    .child(text(summary).font(k.ty.body).color(k.c.text_muted).wrap()),
            ],
            k,
        ));
    }

    Dialog::new("details-dialog", "Details")
        .open(true)
        .width(560.0)
        .height(420.0)
        .on_close(|st: &mut State| st.details_path = None)
        .child(apply_surface_material(
            apply_frost(scroll_view(ScrollSpec::default(), body_col, k), k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}

pub fn properties_modal(
    s: &State,
    out: Option<&WorkerOut>,
    k: &rune_kit::Kit,
    overlays: &mut Vec<El>,
) {
    let Some(path) = s.properties_path.as_deref() else {
        return;
    };
    let Some(entry) = out.and_then(|o| o.library.get_by_path(path)) else {
        return;
    };
    let page_summary = if entry.page_count == 0 {
        "0 (empty archive)".to_owned()
    } else {
        format!("{} (at p.{})", entry.page_count, entry.last_page + 1)
    };
    let mut rows = vec![
        pref_row(
            "Title",
            None,
            text(&entry.title).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ),
        pref_row(
            "Pages",
            None,
            text(page_summary)
                .font(k.ty.small_medium)
                .color(k.c.text_base),
            k,
        ),
    ];
    if let Some(series) = entry.series.as_deref() {
        rows.push(pref_row(
            "Series",
            None,
            text(series).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if let Some(num) = entry.meta.number.as_deref() {
        rows.push(pref_row(
            "Number",
            None,
            text(num).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if let Some(writer) = entry.meta.writer.as_deref() {
        rows.push(pref_row(
            "Writer",
            None,
            text(writer).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if let Some(penciller) = entry.meta.penciller.as_deref() {
        rows.push(pref_row(
            "Penciller",
            None,
            text(penciller).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if let Some(publisher) = entry.meta.publisher.as_deref() {
        rows.push(pref_row(
            "Publisher",
            None,
            text(publisher).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if let Some(year) = entry.meta.year {
        rows.push(pref_row(
            "Year",
            None,
            text(format!("{year}"))
                .font(k.ty.small_medium)
                .color(k.c.text_base),
            k,
        ));
    }
    if let Some(genre) = entry.meta.genre.as_deref() {
        rows.push(pref_row(
            "Genre",
            None,
            text(genre).font(k.ty.small_medium).color(k.c.text_base),
            k,
        ));
    }
    if s.series_overrides_by_path.contains_key(path) {
        rows.push(pref_row(
            "Series Source",
            None,
            Badge::new("Custom Override").build(k),
            k,
        ));
    }
    if let Some(prog) = s.progress_meta.get(path) {
        rows.push(pref_row(
            "Date Added",
            None,
            text(format_utc_timestamp(prog.date_added_epoch_secs))
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
            k,
        ));
        rows.push(pref_row(
            "Last Read",
            None,
            text(format_utc_timestamp(prog.last_read_epoch_secs))
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
            k,
        ));
    }
    let mut body_col = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .child(pref_group("ComicInfo & File", rows, k));
    if let Some(summary) = entry.meta.summary.as_deref() {
        body_col = body_col.child(pref_group(
            "Summary",
            vec![
                col()
                    .w_full()
                    .px(14.0)
                    .py(12.0)
                    .child(text(summary).font(k.ty.body).color(k.c.text_muted).wrap()),
            ],
            k,
        ));
    }
    body_col = body_col.child(pref_group(
        "File Path",
        vec![col().w_full().px(14.0).py(12.0).child(
            text(entry.path.to_string_lossy().into_owned())
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap(),
        )],
        k,
    ));

    let k = &glass_modal_kit(k);
    Dialog::new("properties-dialog", "Properties")
        .open(true)
        .width(500.0)
        .height(460.0)
        .on_close(|st: &mut State| st.properties_path = None)
        .child(apply_surface_material(
            apply_frost(scroll_view(ScrollSpec::default(), body_col, k), k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}

pub fn bookmarks_drawer_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    if !s.bookmarks_drawer_open {
        return;
    }
    let mut pages: Vec<usize> = s.bookmarks.iter().copied().collect();
    pages.sort_unstable();

    let body = if pages.is_empty() {
        col()
            .w_full()
            .px(20.0)
            .py(32.0)
            .center()
            .child(
                text("No bookmarks yet")
                    .font(k.ty.body)
                    .color(k.c.text_muted),
            )
    } else {
        let mut rows = Vec::with_capacity(pages.len());
        for page in pages {
            let controls = row()
                .gap(6.0)
                .child(
                    Button::new("Jump")
                        .on_press(move |st: &mut State| {
                            st.bookmarks_drawer_open = false;
                            st.jump_to_page(page);
                        })
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::TRASH)
                        .help("Remove Bookmark")
                        .on_press(move |st: &mut State| st.remove_bookmark(page))
                        .build(k),
                );
            rows.push(pref_row(&format!("Page {}", page + 1), None, controls, k));
        }
        col()
            .w_full()
            .px(16.0)
            .py(14.0)
            .gap(12.0)
            .child(pref_group("Saved Pages", rows, k))
            .child(
                row().w_full().justify_end().child(
                    Button::new("Clear All")
                        .on_press(|st: &mut State| st.clear_bookmarks())
                        .build(k),
                ),
            )
    };

    let k = &glass_modal_kit(k);
    Dialog::new("bookmarks-drawer", "Bookmarks")
        .open(true)
        .width(420.0)
        .height(420.0)
        .on_close(|st: &mut State| st.bookmarks_drawer_open = false)
        .child(apply_surface_material(
            apply_frost(scroll_view(ScrollSpec::default(), body, k), k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}

pub fn vim_command_bar(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    if !s.vim.command_open {
        return;
    }
    let bar = row()
        .key("vim-command-bar")
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .continuous_corners()
        .fill(k.c.surface_float)
        .border(1.0, k.c.border_focus)
        .child(
            text(format!(":{}", s.vim.command_buf))
                .font(k.ty.small_medium)
                .color(k.c.text_base),
        );
    overlays.push(
        col()
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .justify_end()
            .px(16.0)
            .pb(14.0)
            .child(bar),
    );
}

pub fn series_dialog_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    let Some(paths) = s.series_dialog_paths.as_ref() else {
        return;
    };
    let title = if paths.len() > 1 {
        format!("Set Series for {} Books", paths.len())
    } else {
        "Set Series".to_owned()
    };
    let input = TextInput::new(&s.series_edit)
        .placeholder("Series name (leave blank to clear)")
        .on_edit(|st: &mut State| &mut st.series_edit)
        .build(k);
    let content = col()
        .w_full()
        .px(20.0)
        .py(18.0)
        .gap(14.0)
        .child(
            text("Manual series names override ComicInfo and directory grouping. Leave blank to revert.")
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(input)
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .on_press(|st: &mut State| st.series_dialog_paths = None)
                        .build(k),
                )
                .child(
                    Button::new("Save")
                        .on_press(|st: &mut State| st.apply_series_dialog())
                        .build(k),
                ),
        );

    let k = &glass_modal_kit(k);
    Dialog::new("series-dialog", title)
        .open(true)
        .width(420.0)
        .height(210.0)
        .on_close(|st: &mut State| st.series_dialog_paths = None)
        .child(apply_surface_material(
            apply_frost(content, k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}

pub fn confirm_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    let Some(action) = s.confirm_action.clone() else {
        return;
    };
    let k = &glass_modal_kit(k);
    let (title, body, confirm_label, is_danger): (String, String, &'static str, bool) =
        match &action {
            ConfirmAction::ResetProgress => (
                "Reset Reading Progress?".to_owned(),
                "This will reset the last-read page, bookmarks, and marks for all volumes.".to_owned(),
                "Reset Progress",
                true,
            ),
            ConfirmAction::ClearLibrary => (
                "Clear Library Index?".to_owned(),
                "This removes all entries from Ruka. Your CBZ files on disk are not deleted.".to_owned(),
                "Clear Library",
                true,
            ),
            ConfirmAction::ResetSettings => (
                "Reset Preferences?".to_owned(),
                "This restores all appearance, reader, and library preferences to their defaults.".to_owned(),
                "Reset to Defaults",
                true,
            ),
            ConfirmAction::RemoveBooks(paths) => {
                if paths.len() == 1 {
                    let name = paths[0]
                        .file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("this book");
                    (
                        format!("Remove \"{name}\"?"),
                        "Removes this entry from Ruka. Your CBZ file on disk is not deleted."
                            .to_owned(),
                        "Remove",
                        true,
                    )
                } else {
                    (
                        format!("Remove {} Books?", paths.len()),
                        "Removes these entries from Ruka. Your CBZ files on disk are not deleted."
                            .to_owned(),
                        "Remove All",
                        true,
                    )
                }
            }
        };
    let confirm_btn = {
        let mut b = Button::new(confirm_label);
        if is_danger {
            b = b.skin(danger_button_skin(k));
        }
        b.on_press(move |st: &mut State| {
            st.confirm_action = None;
            match action.clone() {
                ConfirmAction::ResetProgress => {
                    st.progress_meta.clear();
                    st.bookmarks.clear();
                    st.bookmarks_by_path.clear();
                    st.marks_by_path.clear();
                    st.jump_history = None;
                    if let Ok(mut out) = st.out.lock() {
                        let entries: Vec<LibraryEntry> = out
                            .library
                            .entries()
                            .iter()
                            .cloned()
                            .map(|mut e| {
                                e.last_page = 0;
                                e
                            })
                            .collect();
                        out.library = LibraryIndex::from_entries(entries);
                    }
                    st.show_toast("Reading progress reset");
                }
                ConfirmAction::ClearLibrary => {
                    st.selected_paths.clear();
                    st.selected_series = None;
                    st.progress_meta.clear();
                    st.bookmarks.clear();
                    st.bookmarks_by_path.clear();
                    st.marks_by_path.clear();
                    st.spread_overrides_by_path.clear();
                    st.series_overrides_by_path.clear();
                    st.jump_history = None;
                    if let Ok(mut out) = st.out.lock() {
                        out.library = LibraryIndex::default();
                        out.covers.clear();
                        out.missing_paths.clear();
                        out.series_overrides.clear();
                    }
                    st.show_toast("Library cleared");
                }
                ConfirmAction::ResetSettings => {
                    st.apply_settings(PersistedSettings::default());
                    st.show_toast("Preferences reset to defaults");
                }
                ConfirmAction::RemoveBooks(paths) => {
                    let count = paths.len();
                    for p in &paths {
                        st.remove_from_library(p);
                    }
                    st.show_toast(if count == 1 {
                        "Removed from library".to_owned()
                    } else {
                        format!("Removed {count} books from library")
                    });
                }
            }
            st.schedule_save();
        })
        .build(k)
    };
    let content = col()
        .w_full()
        .px(20.0)
        .py(20.0)
        .gap(16.0)
        .child(text(body).font(k.ty.body).color(k.c.text_muted).wrap())
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .on_press(|st: &mut State| st.confirm_action = None)
                        .build(k),
                )
                .child(confirm_btn),
        );

    Dialog::new("confirm-dialog", title)
        .open(true)
        .width(420.0)
        .height(190.0)
        .on_close(|st: &mut State| st.confirm_action = None)
        .child(apply_surface_material(
            apply_frost(content, k),
            k,
            SystemMaterial::Popover,
        ))
        .build(k, overlays);
}
