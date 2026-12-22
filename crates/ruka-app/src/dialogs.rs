//! Shared dialog and preferences UI: Settings, Help cheat sheet, Properties, and Confirm.

use ruka_core::input::{Action, InputMode, KEYBINDINGS, KeybindingEntry};
use ruka_core::library::{LibraryEntry, LibraryFilter, LibraryIndex, SortBy, format_utc_timestamp};
use ruka_core::persistence::{PersistedSettings, ThemeMode, default_state_path};
use ruka_core::reader::{FitMode, ReadingDirection};
use ruka_core::themes::{BUILTIN_THEMES, BuiltinTheme, ReaderBackdrop, themes_toml_path};
use ruka_core::tracker::{SyncUnit, TrackerProviderKind};
use ruka_ui::icons;
use ruka_ui::primitives::{
    add_folder_dialog_options, apply_frost, apply_surface_material, ghost_icon_button,
    modal_height, modal_width, scroll_view, scroll_x_strip,
};
use ruka_ui::shell::{RukaSidebarSection, build_sidebar_pane, ruka_sidebar_row, scaled_text_style};
use ruka_ui::theme::{CardRounding, is_color_dark};
use rune::Color;
use rune::{Cx, El, ScrollSpec, SwipeEdge, SystemMaterial, Transition, Tx, col, el, icon, row, text};
use rune_kit::shell::{SidebarToggle, SplitView, Toolbar};
use rune_kit::{
    Badge, Button, ButtonSkin, ButtonVariant, Callout, CopyButton, DescriptionList, Dialog,
    Divider, Drawer, IconButton, Keybind, ListRow, Progress, SegmentedControl, Spinner, Switch,
    TextInput,
};

use crate::desktop::{install_desktop_entry, install_desktop_icon};
use crate::state::{CachedKits, ConfirmAction, SettingsTab, State, WorkerOut};
use crate::tracker_worker::TrackerCmd;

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

    let header_size = if k.touch_controls() { 16.5 } else { 15.0 };
    col()
        .w_full()
        .gap(8.0)
        .child(
            text(title)
                .font(scaled_text_style(k.ty.body_medium, header_size, header_size + 5.0, k))
                .color(k.c.text_base)
                .px(4.0),
        )
        .child(group)
}

/// Single preference row backed directly by native `rune_kit::ListRow` for consistent
/// accessibility roles, RTL mirroring, truncation/wrapping, and control-size metrics.
pub fn pref_row_icon(
    glyph: Option<&'static rune::Icon>,
    title: &str,
    subtitle: Option<&str>,
    control: El,
    k: &rune_kit::Kit,
) -> El {
    let mut row_builder = ListRow::new(title).trailing(control);
    if let Some(sub) = subtitle {
        row_builder = row_builder.description(sub);
    }
    if let Some(g) = glyph {
        row_builder = row_builder.leading(icon(g, 16.0).color(k.c.icon_muted));
    }
    row_builder.build(k)
}

/// Single preference row with title, optional subtitle, and trailing control.
pub fn pref_row(title: &str, subtitle: Option<&str>, control: El, k: &rune_kit::Kit) -> El {
    pref_row_icon(None, title, subtitle, control, k)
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
    neutral_kit: &rune_kit::Kit,
    k: &rune_kit::Kit,
) -> El {
    let variant = preset.variant(is_dark);
    let bg = swatch_color(variant.bg_base, neutral_kit.c.bg_base);
    let surface = swatch_color(variant.layer_02, neutral_kit.c.layer_01);
    let accent = swatch_color(variant.accent, neutral_kit.c.bg_accent);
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
            tx.open_folder(add_folder_dialog_options(), |st: &mut State, res, _| {
                if let Ok(Some(path)) = res {
                    st.scan_folder(path);
                }
            });
        })
        .build(k)
}

fn reveal_button(path: std::path::PathBuf, help: &str, k: &rune_kit::Kit) -> El {
    ghost_icon_button(&icons::FOLDER_OPEN)
        .help(help)
        .on_press(move |_: &mut State, tx: &mut Tx| {
            let _ = tx.reveal_path(&path);
        })
        .build(k)
}

fn settings_pane_content(
    s: &State,
    out: Option<&WorkerOut>,
    k: &rune_kit::Kit,
    neutral_kit: &rune_kit::Kit,
) -> El {
    let vim_on = s.input_mode == InputMode::Vim;
    let title_size = if k.touch_controls() { 22.0 } else { 20.0 };
    let heading = col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(icon(s.settings_tab.icon(), 20.0).color(k.c.text_accent))
                .child(
                    text(s.settings_tab.label())
                        .font(scaled_text_style(k.ty.body_medium, title_size, title_size + 6.0, k))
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
                || (matches!(s.theme_mode, ThemeMode::System) && is_color_dark(k.c.bg_base));
            let preset_grid = scroll_x_strip(
                "settings-theme-strip",
                20.0,
                BUILTIN_THEMES.iter().fold(
                    row().gap(8.0).px(14.0).py(12.0),
                    |acc, preset| {
                        let selected = s.custom_theme.is_none() && s.builtin_theme == preset.id;
                        acc.child(theme_preset_card(
                            preset,
                            is_dark,
                            selected,
                            neutral_kit,
                            k,
                        ))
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
                        .child(el().w_full().h(4.0).radius(k.radius.xs).fill(k.c.text_muted))
                        .child(el().w(34.0).h(3.0).radius(k.radius.xs).fill(k.c.bg_accent)),
                );

            let blur_switch = Switch::new(s.transparency_blur)
                .on_toggle(|st: &mut State| {
                    st.transparency_blur = !st.transparency_blur;
                    st.schedule_save();
                })
                .build(k);

            let themes_path = themes_toml_path();
            let mut custom_rows = vec![pref_row_icon(
                Some(&icons::FILE_TEXT),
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
                    col().w_full().px(14.0).py(10.0).child(
                        Callout::danger()
                            .title("themes.toml error")
                            .description(err)
                            .wrap_anywhere()
                            .build(k),
                    ),
                );
            }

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
                            Some(&icons::LAYERS),
                            "Transparency & Blur",
                            Some("Frosted glass panels and dialogs."),
                            blur_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::CORNER_RADIUS),
                            "Corner Rounding",
                            Some("Card and dialog edge radius."),
                            rounding_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::PALETTE),
                            "Preview",
                            Some("Live surface and accent sample."),
                            preview_tile,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group("Custom Themes", custom_rows, k))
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
                        let dir = match idx {
                            1 => ReadingDirection::LeftToRight,
                            2 => ReadingDirection::VerticalScroll,
                            _ => ReadingDirection::RightToLeft,
                        };
                        st.set_direction(dir);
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
                    ghost_icon_button(&icons::REFRESH)
                        .help("Reset Saved Zoom to 100%")
                        .disabled((s.zoom_level - 1.0).abs() < 0.01 && (s.webtoon_zoom - 1.0).abs() < 0.01)
                        .on_press(|st: &mut State, tx: &mut Tx| {
                            st.zoom_level = 1.0;
                            st.webtoon_zoom = 1.0;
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

            let auto_hide_toolbar_switch = Switch::new(s.auto_hide_toolbar)
                .on_toggle(|st: &mut State| {
                    st.auto_hide_toolbar = !st.auto_hide_toolbar;
                    st.toolbar_hovered = false;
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
                            Some("Default page order for new books."),
                            dir_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::FIT),
                            "Default Fit",
                            Some("Initial scaling for paged reading."),
                            fit_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SPREAD),
                            "Double-Page Spread",
                            Some("Display two facing pages side by side."),
                            spread_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SINGLE_PAGE),
                            "First Page as Cover",
                            Some("Keep page 1 solo in spread mode."),
                            cover_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::ASPECT_RATIO),
                            "Wide Spread Ratio",
                            Some("Aspect ratio for solo wide pages."),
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
                            Some(&icons::STRIP_GAPLESS),
                            "Gapless Strip",
                            Some("Remove vertical spacing between pages."),
                            webtoon_gapless_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::PADDING_X),
                            "Side Padding",
                            Some("Horizontal margins around vertical pages."),
                            webtoon_pad_control,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Controls",
                    vec![
                        pref_row_icon(
                            Some(&icons::SEARCH),
                            "Remember Zoom",
                            Some("Restore your last zoom level on open."),
                            remember_zoom_switch,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SIDEBAR),
                            "Auto-Hide Toolbar",
                            Some("Hide the top bar while reading; hover to reveal."),
                            auto_hide_toolbar_switch,
                            k,
                        ),
                    ],
                    k,
                ))
        }
        SettingsTab::Trackers => {
            let provider_row = |provider: TrackerProviderKind, connected: bool| {
                let effective_client_id = match provider {
                    TrackerProviderKind::AniList => s.effective_anilist_client_id(),
                };
                let badge = Badge::new(if connected { "Connected" } else { "Not connected" }).build(k);
                let action_btn = if connected {
                    Button::new("Disconnect")
                        .skin(ButtonSkin::for_variant(k, ButtonVariant::Danger))
                        .on_press(move |st: &mut State| st.disconnect_tracker(provider))
                        .build(k)
                } else {
                    Button::new("Connect")
                        .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                        .on_press(move |st: &mut State| {
                            let client_id = match provider {
                                TrackerProviderKind::AniList => st.effective_anilist_client_id(),
                            };
                            if client_id.is_empty() {
                                st.show_toast(format!(
                                    "{} login isn't enabled in this build yet (missing app Client ID)",
                                    provider.label()
                                ));
                                return;
                            }
                            if let Some(tx) = &st.tracker_tx {
                                let _ = tx.send(TrackerCmd::StartOAuth {
                                    provider,
                                    client_id,
                                });
                            }
                        })
                        .build(k)
                };
                let subtitle = if connected {
                    "Syncs finished volumes and chapters automatically."
                } else if effective_client_id.is_empty() {
                    "Missing Client ID in this build."
                } else {
                    "Sign in through your browser to authorize Ruka."
                };
                pref_row_icon(
                    Some(&icons::ANILIST_BADGE),
                    provider.label(),
                    Some(subtitle),
                    row().gap(8.0).center_y().child(badge).child(action_btn),
                    k,
                )
            };

            let mut account_rows = vec![provider_row(TrackerProviderKind::AniList, s.anilist_connected)];
            if s.anilist_connected
                && let Some(viewer) = out.and_then(|o| o.anilist_viewer.as_ref())
            {
                let avatar_el = el()
                    .size(32.0, 32.0)
                    .shrink()
                    .radius(16.0)
                    .continuous_corners()
                    .clip_rounded(16.0)
                    .fill(k.c.layer_02)
                    .border(1.0, k.c.border_muted)
                    .child(match out.and_then(|o| o.anilist_avatar.as_ref()) {
                        Some(img) => ruka_ui::image_pipeline::cover_el(img),
                        None => el()
                            .w_full()
                            .h_full()
                            .center()
                            .child(icon(&icons::ANILIST_BADGE, 20.0)),
                    });
                let profile_row = row()
                    .w_full()
                    .px(14.0)
                    .py(10.0)
                    .gap(10.0)
                    .center_y()
                    .child(avatar_el)
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(&viewer.name)
                                    .font(k.ty.body_medium)
                                    .color(k.c.text_base),
                            )
                            .child(
                                text(format!("AniList ID #{}", viewer.id))
                                    .font(k.ty.caption())
                                    .color(k.c.text_muted),
                            ),
                    )
                    .child(
                        Button::new("Profile")
                            .on_press({
                                let url = format!("https://anilist.co/user/{}", viewer.id);
                                move |_: &mut State, tx: &mut Tx| {
                                    let _ = tx.open_url_redacted(&url);
                                }
                            })
                            .build(k),
                    );
                account_rows.push(profile_row);
            }
            let accounts_group = pref_group("Account", account_rows, k);

            let mut binding_rows: Vec<El> = Vec::new();
            let mut bindings: Vec<_> = s.tracker_bindings.iter().collect();
            bindings.sort_by(|a, b| a.0.cmp(b.0));
            for (series_key, binding) in bindings {
                let key_owned = series_key.clone();
                let desc = format!(
                    "{} #{} · Tracks by {}",
                    binding.provider.label(),
                    binding.media_id,
                    binding.sync_unit.label()
                );
                binding_rows.push(pref_row_icon(
                    Some(&icons::LINK),
                    &binding.title_snapshot,
                    Some(&desc),
                    Button::new("Unlink")
                        .on_press(move |st: &mut State| st.unlink_series_tracker(&key_owned))
                        .build(k),
                    k,
                ));
            }
            if binding_rows.is_empty() {
                binding_rows.push(
                    col().w_full().px(14.0).py(12.0).child(
                        text("No linked series. Open a series and choose Track on AniList.")
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    ),
                );
            }

            let queue_count = s.tracker_queue.len();
            let queue_badge = if queue_count == 0 && s.anilist_connected {
                "All caught up".to_owned()
            } else {
                format!("{queue_count} pending")
            };
            let mut sync_rows = vec![pref_row_icon(
                Some(&icons::CLOUD_UPLOAD),
                "Offline Queue",
                Some("Pending updates sync when you reconnect."),
                row()
                    .gap(8.0)
                    .center_y()
                    .child(Badge::new(queue_badge).build(k))
                    .child(
                        Button::new("Sync Now")
                            .disabled(!s.anilist_connected || queue_count == 0)
                            .on_press(|st: &mut State| st.flush_tracker_queue())
                            .build(k),
                    ),
                k,
            )];
            if let Some(status) = out.and_then(|o| o.tracker_status.as_deref()) {
                sync_rows.push(
                    col()
                        .w_full()
                        .px(14.0)
                        .py(8.0)
                        .child(Callout::info().description(status).build(k)),
                );
            }

            col()
                .w_full()
                .gap(16.0)
                .child(accounts_group)
                .child(pref_group("Sync", sync_rows, k))
                .child(pref_group("Linked Series", binding_rows, k))
        }
        SettingsTab::Privacy => {
            let lock_enabled = s.app_lock.is_some();
            let lock_input = TextInput::new(&s.lock_setup_input)
                .placeholder("Min. 4 characters")
                .width(Some(160.0))
                .on_edit(|st: &mut State| &mut st.lock_setup_input)
                .build(k);
            let mut lock_actions = row().gap(6.0).center_y().child(lock_input).child(
                Button::new(if lock_enabled { "Update" } else { "Enable" })
                    .on_press(|st: &mut State| st.enable_app_lock())
                    .build(k),
            );
            if lock_enabled {
                lock_actions = lock_actions.child(
                    Button::new("Lock Now")
                        .on_press(|st: &mut State| st.lock_app())
                        .build(k),
                );
            }
            let mut lock_rows = vec![pref_row_icon(
                Some(&icons::LOCK),
                "Passcode",
                Some("Require a passcode when Ruka opens."),
                lock_actions,
                k,
            )];
            if lock_enabled {
                lock_rows.push(pref_row_icon(
                    Some(&icons::CLOSE),
                    "Disable App Lock",
                    Some("Remove startup passcode protection."),
                    Button::new("Disable")
                        .skin(ButtonSkin::for_variant(k, ButtonVariant::Danger))
                        .on_press(|st: &mut State| st.disable_app_lock())
                        .build(k),
                    k,
                ));
            }
            if let Some(err) = s.lock_setup_error.as_deref() {
                lock_rows.push(
                    col()
                        .w_full()
                        .px(14.0)
                        .py(8.0)
                        .child(Callout::danger().description(err).build(k)),
                );
            }

            let incognito_switch = Switch::new(s.incognito)
                .on_toggle(|st: &mut State| st.toggle_incognito())
                .build(k);

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group("App Lock", lock_rows, k))
                .child(pref_group(
                    "Reading",
                    vec![pref_row_icon(
                        Some(&icons::EYE_OFF),
                        "Incognito Mode",
                        Some("Pause history, bookmarks, and reading marks."),
                        incognito_switch,
                        k,
                    )],
                    k,
                ))
        }
        SettingsTab::Storage => {
            let cache_bytes = out.map_or(0, |o| o.cover_cache_bytes);
            let is_default = s.settings_are_default();

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Cache",
                    vec![pref_row_icon(
                        Some(&icons::DATABASE),
                        "Cover Cache",
                        Some("Cached thumbnails for faster library startup."),
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(Badge::new(format_bytes(cache_bytes)).build(k))
                            .child(
                                ghost_icon_button(&icons::TRASH)
                                    .help("Clear Cover Cache")
                                    .disabled(cache_bytes == 0)
                                    .on_press(|st: &mut State| {
                                        if let Some(tx) = &st.import_tx {
                                            let _ = tx.send(crate::state::ImportCmd::ClearCoverCache);
                                        }
                                        st.show_toast("Clearing cover cache…");
                                    })
                                    .build(k),
                            ),
                        k,
                    )],
                    k,
                ))
                .child(pref_group(
                    "Reset",
                    vec![
                        pref_row_icon(
                            Some(&icons::REFRESH),
                            "Reading Progress",
                            Some("Clear last-read pages, bookmarks, and marks."),
                            ghost_icon_button(&icons::REFRESH)
                                .help("Reset Reading Progress")
                                .on_press(|st: &mut State| {
                                    st.confirm_action = Some(ConfirmAction::ResetProgress);
                                })
                                .build(k),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::TRASH),
                            "Library Index",
                            Some("Remove indexed entries; files stay on disk."),
                            IconButton::new(&icons::TRASH)
                                .variant(rune_kit::IconButtonVariant::GhostDanger)
                                .help("Clear Library Index")
                                .on_press(|st: &mut State| {
                                    st.confirm_action = Some(ConfirmAction::ClearLibrary);
                                })
                                .build(k),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SETTINGS),
                            "Preferences",
                            Some("Restore all settings to their default values."),
                            Button::new("Reset")
                                .disabled(is_default)
                                .on_press(|st: &mut State| {
                                    st.confirm_action = Some(ConfirmAction::ResetSettings);
                                })
                                .build(k),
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
                    "Keymap",
                    vec![pref_row_icon(
                        Some(&icons::KEYBOARD),
                        "Input Mode",
                        Some("Updates shortcuts, hints, and menus immediately."),
                        mode_control,
                        k,
                    )],
                    k,
                ))
                .child(build_group("Navigation", "navigation"))
                .child(build_group("View & Zoom", "view"))
                .child(build_group("Reader & Bookmarks", "reader"))
                .child(build_group("Library & Window", "app"))
        }
        SettingsTab::Libraries => {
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
                pref_row_icon(
                    Some(&icons::REFRESH),
                    "Auto-Watch Folders",
                    Some("Detect added or removed CBZ files automatically."),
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
                pref_row_icon(
                    Some(&icons::FOLDER_OPEN),
                    "Add Folder",
                    Some("Scan a directory recursively for CBZ archives."),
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
                        ghost_icon_button(&icons::REFRESH)
                            .help("Rescan Folder")
                            .on_press(move |st: &mut State| st.scan_folder(rescan_path.clone()))
                            .build(k),
                    )
                    .child(
                        IconButton::new(&icons::TRASH)
                            .variant(rune_kit::IconButtonVariant::GhostDanger)
                            .help("Remove Folder")
                            .on_press(move |st: &mut State| {
                                st.library_folders.retain(|p| p != &remove_path);
                                st.sync_watcher();
                                st.schedule_save();
                            })
                            .build(k),
                    );
                folder_rows.push(pref_row_icon(Some(&icons::FOLDER), &label, None, actions, k));
            }
            if s.library_folders.is_empty() {
                folder_rows.push(
                    col().w_full().px(14.0).py(12.0).child(
                        text("No folders added yet.")
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    ),
                );
            }

            let mut lib_col = col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Display",
                    vec![
                        pref_row_icon(
                            Some(&icons::GRID),
                            "Card Size",
                            Some("Cover dimensions across library grids."),
                            card_size_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SORT_ALPHA),
                            "Default Sort",
                            Some("How series and volumes are ordered."),
                            sort_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::SORT_ASC),
                            "Sort Direction",
                            Some("Ascending or descending order."),
                            order_control,
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::FILTER),
                            "Default Filter",
                            Some("Filter items by reading status."),
                            filter_control,
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group("Watched Folders", folder_rows, k));
            if !s.remote_sources.is_empty() {
                let count_badge = Badge::new(format!("{}", s.remote_sources.len())).build(k);
                lib_col = lib_col.child(pref_group(
                    "Remote Sources",
                    vec![pref_row_icon(
                        Some(&icons::CLOUD_UPLOAD),
                        "Komga, OPDS & WebDAV",
                        Some("Configured remote servers."),
                        count_badge,
                        k,
                    )],
                    k,
                ));
            }
            lib_col
        }
        SettingsTab::Updates => {
            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Current Version",
                    vec![pref_row_icon(
                        Some(&icons::INFO),
                        "Ruka",
                        Some("Installed version."),
                        Badge::new(format!("v{}", env!("CARGO_PKG_VERSION"))).build(k),
                        k,
                    )],
                    k,
                ))
                .child(pref_group(
                    "Software Updates",
                    vec![
                        pref_row_icon(
                            Some(&icons::REFRESH),
                            "Check for Updates",
                            Some("Checks the latest release on GitHub."),
                            Button::new("Check")
                                .icon(&icons::REFRESH)
                                .on_press(|st: &mut State| {
                                    st.show_toast("Automatic GitHub update checks are coming soon.");
                                })
                                .build(k),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::EXTERNAL_LINK),
                            "GitHub Releases",
                            Some("View release notes and download updates manually."),
                            Button::new("Open")
                                .icon(&icons::EXTERNAL_LINK)
                                .on_press(|_: &mut State, tx: &mut Tx| {
                                    let _ = tx.open_url_redacted(
                                        "https://github.com/sabisho/ruka/releases",
                                    );
                                })
                                .build(k),
                            k,
                        ),
                    ],
                    k,
                ))
        }
        SettingsTab::About => {
            let state_path = default_state_path();
            let themes_path = themes_toml_path();
            let lib_count = out.map_or(0, |o| o.library.len());

            col()
                .w_full()
                .gap(16.0)
                .child(pref_group(
                    "Application",
                    vec![
                        pref_row_icon(
                            Some(&icons::INFO),
                            "Ruka",
                            Some("GPU-accelerated CBZ manga and comic reader."),
                            Badge::new(format!("v{}", env!("CARGO_PKG_VERSION"))).build(k),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::FILE_TEXT),
                            "Supported Formats",
                            Some("Streaming CBZ archives without extraction."),
                            Badge::new("JPEG · PNG · AVIF · JXL").build(k),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::LIBRARY),
                            "Library",
                            Some("Indexed volumes and watched folders."),
                            Badge::new(format!(
                                "{lib_count} volumes · {} folders",
                                s.library_folders.len()
                            ))
                            .build(k),
                            k,
                        ),
                    ],
                    k,
                ))
                .child(pref_group(
                    "Configuration",
                    vec![
                        pref_row_icon(
                            Some(&icons::FILE_TEXT),
                            "State File",
                            Some(&state_path.to_string_lossy()),
                            row()
                                .gap(4.0)
                                .center_y()
                                .child(CopyButton::new(state_path.to_string_lossy().into_owned()).build(k))
                                .child(reveal_button(state_path.clone(), "Reveal state.json", k)),
                            k,
                        ),
                        pref_row_icon(
                            Some(&icons::PALETTE),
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
                        pref_row_icon(
                            Some(&icons::DOWNLOAD),
                            "Desktop Entry",
                            Some("Register Ruka for .cbz file associations."),
                            Button::new("Install")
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
                        pref_row_icon(
                            Some(&icons::DOWNLOAD),
                            "Application Icon",
                            Some("Install the scalable SVG icon into your theme."),
                            Button::new("Install")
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

    let pane_key = format!("settings-pane-{}", s.settings_tab.label());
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
    .key(pane_key)
    .transition(Transition::opacity())
}

pub fn settings_modal(
    s: &State,
    out: Option<&WorkerOut>,
    viewport: [f32; 2],
    reduced_motion: bool,
    kits: &CachedKits,
    overlays: &mut Vec<El>,
) {
    if !s.settings_open {
        return;
    }
    let ks: &rune_kit::Kit = &kits.main;
    let dialog_w = modal_width(viewport[0], 1080.0);
    let dialog_h = modal_height(viewport[1], 740.0);

    let general_section = RukaSidebarSection::new("General")
        .row(
            ruka_sidebar_row(SettingsTab::Appearance.label(), ks)
                .icon(SettingsTab::Appearance.icon())
                .selected(s.settings_tab == SettingsTab::Appearance)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Appearance)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::Reader.label(), ks)
                .icon(SettingsTab::Reader.icon())
                .selected(s.settings_tab == SettingsTab::Reader)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Reader)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::Libraries.label(), ks)
                .icon(SettingsTab::Libraries.icon())
                .selected(s.settings_tab == SettingsTab::Libraries)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Libraries)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::Storage.label(), ks)
                .icon(SettingsTab::Storage.icon())
                .selected(s.settings_tab == SettingsTab::Storage)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Storage)
                .build(ks),
        );

    let privacy_sync_section = RukaSidebarSection::new("Privacy & Sync")
        .row(
            ruka_sidebar_row(SettingsTab::Trackers.label(), ks)
                .icon(SettingsTab::Trackers.icon())
                .selected(s.settings_tab == SettingsTab::Trackers)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Trackers)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::Privacy.label(), ks)
                .icon(SettingsTab::Privacy.icon())
                .selected(s.settings_tab == SettingsTab::Privacy)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Privacy)
                .build(ks),
        );

    let system_section = RukaSidebarSection::new("System")
        .row(
            ruka_sidebar_row(SettingsTab::Shortcuts.label(), ks)
                .icon(SettingsTab::Shortcuts.icon())
                .selected(s.settings_tab == SettingsTab::Shortcuts)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Shortcuts)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::Updates.label(), ks)
                .icon(SettingsTab::Updates.icon())
                .selected(s.settings_tab == SettingsTab::Updates)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::Updates)
                .build(ks),
        )
        .row(
            ruka_sidebar_row(SettingsTab::About.label(), ks)
                .icon(SettingsTab::About.icon())
                .selected(s.settings_tab == SettingsTab::About)
                .on_select(|st: &mut State, _| st.settings_tab = SettingsTab::About)
                .build(ks),
        );

    let sidebar_el = build_sidebar_pane(
        vec![general_section, privacy_sync_section, system_section],
        vec![],
        None,
        ks,
    );

    let close_btn = ghost_icon_button(&icons::CLOSE)
        .help("Close Preferences")
        .shortcut("Esc")
        .on_press(|st: &mut State| st.settings_open = false)
        .build(ks);

    let toolbar = Toolbar::new()
        .title("Preferences")
        .trailing(close_btn);

    let main_pane = col()
        .w_full()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(settings_pane_content(s, out, ks, &kits.neutral));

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
        .main_min_width(240.0)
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
        .build(ks);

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
            ks,
        ),
        ks,
        SystemMaterial::Popover,
    );

    // Reuse the cached transparent-wrapper Dialog kit so `SplitView`'s sidebar and main pane
    // paint directly over compositor blur without a 3rd stacked background layer or deep clone.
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
        .build(&kits.dialog, overlays);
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
        Some("Toggle Standard / Vim mode in Preferences → Reader"),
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

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    let vh = f32::from_bits(s.last_viewport_height.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    Dialog::new("help-dialog", "Keyboard Shortcuts")
        .open(true)
        .width(modal_width(vw, 520.0))
        .height(modal_height(vh, 520.0))
        .on_close(|st: &mut State| st.help_open = false)
        .child(apply_frost(scroll_view(ScrollSpec::default(), body, k), k))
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

    let mut badges = row().w_full().min_w(0.0).gap(6.0).flex_wrap();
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

    let mut actions = row().gap(8.0).flex_wrap().child(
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
    );
    if entry.last_page > 0 {
        actions = actions.child(
            ghost_icon_button(&icons::REFRESH)
                .help("Start from Beginning")
                .disabled(!exists)
                .on_press(move |st: &mut State| {
                    st.details_path = None;
                    st.reset_book_progress(&restart_path);
                    st.open_cbz(restart_path.clone());
                })
                .build(k),
        );
    }
    actions = actions
        .child(
            ghost_icon_button(&icons::FOLDER_OPEN)
                .help("Reveal in File Manager")
                .disabled(!exists)
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    let _ = tx.reveal_path(&reveal_path);
                })
                .build(k),
        )
        .child(
            ghost_icon_button(&icons::FILE_TEXT)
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

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    let vh = f32::from_bits(s.last_viewport_height.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    Dialog::new("details-dialog", "Details")
        .open(true)
        .width(modal_width(vw, 560.0))
        .height(modal_height(vh, 460.0))
        .on_close(|st: &mut State| st.details_path = None)
        .child(apply_frost(scroll_view(ScrollSpec::default(), body_col, k), k))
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
    let mut dl = DescriptionList::new()
        .label("ComicInfo and file properties")
        .dividers(true)
        .item("Title", &entry.title)
        .item("Pages", page_summary);
    if let Some(series) = entry.series.as_deref() {
        dl = dl.item("Series", series);
    }
    if let Some(num) = entry.meta.number.as_deref() {
        dl = dl.item("Number", num);
    }
    if let Some(writer) = entry.meta.writer.as_deref() {
        dl = dl.item("Writer", writer);
    }
    if let Some(penciller) = entry.meta.penciller.as_deref() {
        dl = dl.item("Penciller", penciller);
    }
    if let Some(publisher) = entry.meta.publisher.as_deref() {
        dl = dl.item("Publisher", publisher);
    }
    if let Some(year) = entry.meta.year {
        dl = dl.item("Year", format!("{year}"));
    }
    if let Some(genre) = entry.meta.genre.as_deref() {
        dl = dl.item("Genre", genre);
    }
    if s.series_overrides_by_path.contains_key(path) {
        dl = dl.item_el("Series Source", Badge::new("Custom Override").build(k));
    }
    if let Some(prog) = s.progress_meta.get(path) {
        dl = dl
            .item("Date Added", format_utc_timestamp(prog.date_added_epoch_secs))
            .item("Last Read", format_utc_timestamp(prog.last_read_epoch_secs));
    }
    let mut body_col = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .child(pref_group(
            "ComicInfo & File",
            vec![col().w_full().px(14.0).py(12.0).child(dl.build(k))],
            k,
        ));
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

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    let vh = f32::from_bits(s.last_viewport_height.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    Dialog::new("properties-dialog", "Properties")
        .open(true)
        .width(modal_width(vw, 500.0))
        .height(modal_height(vh, 480.0))
        .on_close(|st: &mut State| st.properties_path = None)
        .child(apply_frost(scroll_view(ScrollSpec::default(), body_col, k), k))
        .build(k, overlays);
}

pub fn bookmarks_drawer_modal(
    s: &State,
    k: &rune_kit::Kit,
    cx: &Cx<State>,
    overlays: &mut Vec<El>,
) {
    let mut pages: Vec<usize> = s.bookmarks.iter().copied().collect();
    pages.sort_unstable();
    let has_bookmarks = !pages.is_empty();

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
                            st.set_bookmarks_drawer_open(false);
                            st.jump_to_page(page);
                        })
                        .build(k),
                )
                .child(
                    IconButton::new(&icons::TRASH)
                        .variant(rune_kit::IconButtonVariant::GhostDanger)
                        .help("Remove Bookmark")
                        .on_press(move |st: &mut State| st.remove_bookmark(page))
                        .build(k),
                );
            rows.push(pref_row(&format!("Page {}", page + 1), None, controls, k));
        }
        col()
            .w_full()
            .px(12.0)
            .py(12.0)
            .child(pref_group("Saved Pages", rows, k))
    };

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    let mut drawer = Drawer::new("bookmarks", &s.bookmarks_drawer)
        .edge(SwipeEdge::Right)
        .width(modal_width(vw, 340.0))
        .title("Bookmarks")
        .label("Bookmarks drawer")
        .reduced_motion(s.reduced_motion.load(std::sync::atomic::Ordering::Relaxed))
        .bind(|st: &mut State| &mut st.bookmarks_drawer)
        .child(scroll_view(ScrollSpec::default(), body, k));
    if has_bookmarks {
        drawer = drawer.footer(
            row().w_full().justify_end().child(
                Button::new("Clear All")
                    .skin(ButtonSkin::for_variant(k, ButtonVariant::Danger))
                    .on_press(|st: &mut State| st.clear_bookmarks())
                    .build(k),
            ),
        );
    }
    drawer.build(k, cx, overlays);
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
        .py(16.0)
        .gap(12.0)
        .child(
            text("Manual series names override ComicInfo and directory grouping. Leave blank to revert.")
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(input);
    let footer = row()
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
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                .on_press(|st: &mut State| st.apply_series_dialog())
                .build(k),
        );

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    Dialog::new("series-dialog", title)
        .open(true)
        .width(modal_width(vw, 420.0))
        .fit()
        .on_close(|st: &mut State| st.series_dialog_paths = None)
        .child(apply_frost(content, k))
        .footer(footer)
        .build(k, overlays);
}

pub fn confirm_modal(s: &State, k: &rune_kit::Kit, overlays: &mut Vec<El>) {
    let Some(action) = s.confirm_action.clone() else {
        return;
    };
    let (title, body, confirm_label, cancel_label, is_danger): (
        String,
        String,
        &'static str,
        &'static str,
        bool,
    ) = match &action {
        ConfirmAction::ResetProgress => (
            "Reset Reading Progress?".to_owned(),
            "This will reset the last-read page, bookmarks, and marks for all volumes.".to_owned(),
            "Reset Progress",
            "Cancel",
            true,
        ),
        ConfirmAction::ClearLibrary => (
            "Clear Library Index?".to_owned(),
            "This removes all entries from Ruka. Your CBZ files on disk are not deleted.".to_owned(),
            "Clear Library",
            "Cancel",
            true,
        ),
        ConfirmAction::ResetSettings => (
            "Reset Preferences?".to_owned(),
            "This restores all appearance, reader, and library preferences to their defaults."
                .to_owned(),
            "Reset to Defaults",
            "Cancel",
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
                    "Cancel",
                    true,
                )
            } else {
                (
                    format!("Remove {} Books?", paths.len()),
                    "Removes these entries from Ruka. Your CBZ files on disk are not deleted."
                        .to_owned(),
                    "Remove All",
                    "Cancel",
                    true,
                )
            }
        }
    };
    let confirm_btn = {
        let mut b = Button::new(confirm_label);
        if is_danger {
            b = b.skin(ButtonSkin::for_variant(k, ButtonVariant::Danger));
        } else {
            b = b.skin(ButtonSkin::for_variant(k, ButtonVariant::Submit));
        }
        b.on_press(move |st: &mut State| {
            st.confirm_action = None;
            match action.clone() {
                ConfirmAction::ResetProgress => {
                    st.progress_meta.clear();
                    st.progress_version = st.progress_version.wrapping_add(1);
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
                    st.details_path = None;
                    st.properties_path = None;
                    st.progress_meta.clear();
                    st.progress_version = st.progress_version.wrapping_add(1);
                    st.bookmarks.clear();
                    st.bookmarks_by_path.clear();
                    st.marks_by_path.clear();
                    st.spread_overrides_by_path.clear();
                    st.series_overrides_by_path.clear();
                    st.jump_history = None;
                    if let Ok(mut out) = st.out.lock() {
                        out.library = LibraryIndex::default();
                        out.covers.clear();
                        out.cover_lru.clear();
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
        .py(18.0)
        .child(text(body).font(k.ty.body).color(k.c.text_muted).wrap());
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new(cancel_label)
                .on_press(|st: &mut State| st.confirm_action = None)
                .build(k),
        )
        .child(confirm_btn);

    let vw = f32::from_bits(s.last_viewport_width.load(std::sync::atomic::Ordering::Relaxed)).max(320.0);
    Dialog::new("confirm-dialog", title)
        .open(true)
        .width(modal_width(vw, 420.0))
        .fit()
        .on_close(|st: &mut State| st.confirm_action = None)
        .child(apply_frost(content, k))
        .footer(footer)
        .build(k, overlays);
}

/// Spacious floating glass AniList matching window modeled directly on `settings_modal`:
/// dim backdrop outside, frosted glass surface (`apply_surface_material` + `apply_frost`) on
/// the window itself, and rich manga poster cards returned live from AniList GraphQL.
pub fn link_tracker_modal(
    s: &State,
    out: Option<&WorkerOut>,
    viewport: [f32; 2],
    kits: &CachedKits,
    overlays: &mut Vec<El>,
) {
    let Some(series_name) = s.link_dialog_series.clone() else {
        return;
    };
    let k: &rune_kit::Kit = &kits.main;
    let dlg_w = (viewport[0] - 32.0).clamp(280.0, 920.0);
    let dlg_h = (viewport[1] - 40.0).clamp(320.0, 680.0);
    let narrow_dlg = dlg_w < 580.0;
    let existing_id = s
        .lookup_tracker_binding(&series_name)
        .map(|b| b.media_id);

    let close_btn = ghost_icon_button(&icons::CLOSE)
        .help("Close")
        .shortcut("Esc")
        .on_press(|st: &mut State| st.link_dialog_series = None)
        .build(k);

    let header = row()
        .w_full()
        .px(22.0)
        .py(16.0)
        .gap(10.0)
        .center_y()
        .child(icon(&icons::ANILIST_BADGE, 22.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(format!("Track \"{series_name}\" on AniList"))
                        .font(k.ty.body_medium)
                        .color(k.c.text_base)
                        .wrap(),
                )
                .child(
                    text("Pick the matching manga so finished volumes or chapters sync automatically")
                        .font(k.ty.caption())
                        .color(k.c.text_muted)
                        .wrap(),
                ),
        )
        .child(close_btn);

    let unit_seg = SegmentedControl::new(&SyncUnit::LABELS, Some(s.link_unit.index()))
        .fit()
        .label("Track Progress By")
        .on_pick(|st: &mut State, idx, _| st.link_unit = SyncUnit::from_index(idx))
        .build(k);

    let search_input = TextInput::new(&s.link_search_edit)
        .leading_icon(&icons::SEARCH)
        .placeholder("Search manga title or AniList ID…")
        .on_edit(|st: &mut State| &mut st.link_search_edit)
        .build(k);

    let search_btn = Button::new("Search")
        .icon(&icons::SEARCH)
        .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
        .on_press(|st: &mut State| {
            let query = st.link_search_edit.text.trim().to_owned();
            if query.is_empty() {
                return;
            }
            if let Ok(mut guard) = st.out.lock() {
                guard.tracker_search_busy = true;
                guard.tracker_search_results.clear();
                guard.tracker_search_covers.clear();
                guard.tracker_status = None;
            }
            if let Some(tx) = &st.tracker_tx {
                let _ = tx.send(TrackerCmd::Search {
                    provider: st.link_provider,
                    query,
                });
            }
        })
        .build(k);

    let controls_bar = row()
        .w_full()
        .px(22.0)
        .pb(14.0)
        .gap(10.0)
        .center_y()
        .flex_wrap()
        .child(el().grow(1.0).min_w(200.0).child(search_input))
        .child(search_btn)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text("Track by")
                        .font(k.ty.caption())
                        .color(k.c.text_muted),
                )
                .child(unit_seg),
        );

    let results = out.map(|o| o.tracker_search_results.as_slice()).unwrap_or(&[]);
    let busy = out.is_some_and(|o| o.tracker_search_busy);
    let status = out.and_then(|o| o.tracker_status.as_deref());

    let mut list_col = col().w_full().min_w(0.0).px(22.0).py(6.0);
    if busy {
        list_col = list_col.child(
            row()
                .w_full()
                .py(28.0)
                .gap(10.0)
                .center()
                .child(Spinner::new().size(18.0).essential(true).build(k))
                .child(
                    text("Searching AniList…")
                        .font(k.ty.body)
                        .color(k.c.text_muted),
                ),
        );
    } else if results.is_empty() {
        list_col = list_col.child(
            col()
                .w_full()
                .py(36.0)
                .gap(8.0)
                .center()
                .child(icon(&icons::SEARCH, 26.0).color(k.c.icon_faint))
                .child(
                    text("Search for a manga title or enter an AniList ID")
                        .font(k.ty.body)
                        .color(k.c.text_muted)
                        .wrap(),
                ),
        );
    } else {
        for (i, media) in results.iter().enumerate() {
            let m = media.clone();
            let s_name = series_name.clone();
            let unit = s.link_unit;
            let is_current = existing_id == Some(media.media_id);
            let cover_img = out.and_then(|o| o.tracker_search_covers.get(&media.media_id));
            let (pw, ph) = if narrow_dlg {
                (56.0, 80.0)
            } else {
                (68.0, 96.0)
            };

            let poster = el()
                .size(pw, ph)
                .shrink()
                .radius(k.radius.md)
                .continuous_corners()
                .clip_rounded(k.radius.md)
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_muted)
                .child(match cover_img {
                    Some(img) => ruka_ui::image_pipeline::cover_el(img),
                    None => el()
                        .w_full()
                        .h_full()
                        .center()
                        .child(icon(&icons::LIBRARY, 18.0).color(k.c.icon_faint)),
                });

            let mut badges = row().w_full().min_w(0.0).gap(5.0).flex_wrap();
            if is_current {
                badges = badges.child(Badge::new("Currently Linked").build(k));
            }
            if let Some(st_label) = media.status.as_deref() {
                badges = badges.child(Badge::new(st_label).build(k));
            }
            if let Some(fmt) = media.format.as_deref() {
                badges = badges.child(Badge::new(fmt).build(k));
            }
            if let Some(year) = media.year {
                badges = badges.child(Badge::new(format!("{year}")).build(k));
            }
            if let Some(score) = media.average_score {
                badges = badges.child(Badge::new(format!("{score}%")).build(k));
            }
            let vols = media.total_volumes.map_or("?".to_owned(), |v| v.to_string());
            let chs = media.total_chapters.map_or("?".to_owned(), |c| c.to_string());
            badges = badges.child(Badge::new(format!("{vols} vols · {chs} ch")).build(k));
            for genre in media.genres.iter().take(3) {
                badges = badges.child(Badge::new(genre).build(k));
            }

            let action_btn = Button::new(if is_current { "Update Link" } else { "Track" })
                .icon(&icons::CHECK)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                .on_press(move |st: &mut State| {
                    st.bind_series_tracker(&s_name, m.clone(), unit);
                })
                .build(k);

            // Flat divider-separated rows directly on the glass window (no card-on-a-card
            // borders) with full vertical reflow below 580px so tags never overflow or clip.
            let item_row = if narrow_dlg {
                col()
                    .w_full()
                    .min_w(0.0)
                    .py(12.0)
                    .gap(10.0)
                    .child(
                        row()
                            .w_full()
                            .min_w(0.0)
                            .gap(12.0)
                            .center_y()
                            .child(poster)
                            .child(
                                col()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .gap(4.0)
                                    .child(
                                        text(&media.title)
                                            .font(k.ty.body_medium)
                                            .color(k.c.text_base)
                                            .wrap(),
                                    )
                                    .child(
                                        text(format!("AniList #{}", media.media_id))
                                            .font(k.ty.caption())
                                            .color(k.c.text_muted),
                                    ),
                            ),
                    )
                    .child(badges)
                    .child(row().w_full().justify_end().child(action_btn))
            } else {
                row()
                    .w_full()
                    .min_w(0.0)
                    .py(14.0)
                    .gap(14.0)
                    .center_y()
                    .child(poster)
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(6.0)
                            .child(
                                text(&media.title)
                                    .font(k.ty.body_medium)
                                    .color(k.c.text_base)
                                    .wrap(),
                            )
                            .child(badges)
                            .child(
                                text(format!("AniList #{}", media.media_id))
                                    .font(k.ty.caption())
                                    .color(k.c.text_muted),
                            ),
                    )
                    .child(action_btn)
            };

            if i > 0 {
                list_col = list_col.child(el().w_full().h(1.0).fill(k.c.border_muted));
            }
            list_col = list_col.child(item_row);
        }
    }
    if let Some(msg) = status {
        list_col = list_col.child(Callout::info().description(msg).build(k));
    }

    let inner = col()
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .child(header)
        .child(controls_bar)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(
            el().w_full()
                .grow(1.0)
                .min_h(0.0)
                .cursor(if out.is_some_and(|o| o.tracker_search_busy) {
                    rune::Cursor::Progress
                } else {
                    rune::Cursor::Default
                })
                .child(scroll_view(ScrollSpec::default(), list_col, k)),
        );

    let clipped_shell = apply_surface_material(
        apply_frost(
            el().w_full()
                .h_full()
                .radius(k.radius.lg)
                .continuous_corners()
                .clip_rounded(k.radius.lg)
                .border(1.0, k.c.border_base)
                .child(inner),
            k,
        ),
        k,
        SystemMaterial::Popover,
    );

    // Match `settings_modal`: dim backdrop outside via the transparent-wrapper Dialog kit,
    // and frosted glass strictly on the floating window itself.
    Dialog::new("link-tracker-dialog", format!("Link \"{series_name}\""))
        .open(true)
        .modal(true)
        .header(false)
        .body_padded(false)
        .body_scrollable(false)
        .click_outside(true)
        .width(dlg_w)
        .height(dlg_h)
        .on_close(|st: &mut State| st.link_dialog_series = None)
        .child(clipped_shell)
        .build(&kits.dialog, overlays);
}

/// Full-screen frosted App Lock surface hiding library and reader contents until unlocked.
pub fn lock_screen_overlay(s: &State, k: &rune_kit::Kit) -> El {
    let input = TextInput::new(&s.lock_input)
        .placeholder("Enter passcode")
        .width(Some(240.0))
        .on_edit(|st: &mut State| &mut st.lock_input)
        .build(k);
    let unlock_btn = Button::new("Unlock")
        .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
        .on_press(|st: &mut State| {
            st.attempt_unlock();
        })
        .build(k);

    let mut card = col()
        .key("app-lock-card")
        .w_full()
        .max_w(360.0)
        .mx(16.0)
        .px(28.0)
        .py(28.0)
        .gap(14.0)
        .items_center()
        .radius(k.radius.xl)
        .continuous_corners()
        .clip_rounded(k.radius.xl)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(icon(&rune_kit::glyphs::LOCK, 28.0).color(k.c.text_accent))
        .child(
            text("Ruka is Locked")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(input)
        .child(unlock_btn);
    if let Some(err) = s.lock_error.as_deref() {
        card = card.child(Callout::danger().description(err).build(k));
    }

    let root = col()
        .key("app-lock-screen")
        .w_full()
        .h_full()
        .fill(k.c.bg_deep)
        .center()
        .child(k.elevate(apply_frost(card, k), &k.elevation.overlay));
    apply_surface_material(root, k, SystemMaterial::Sidebar)
}
