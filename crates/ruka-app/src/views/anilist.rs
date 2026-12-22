//! Native, minimal AniList Hub & Media Details view built exclusively on Rune, `rune-kit`,
//! and Ruka's shared `ruka-ui` primitives.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::rc::Rc;

use ruka_core::cache_store::format_cache_age;
use ruka_core::persistence::now_epoch_secs;
use ruka_core::tracker::{AniListListItem, AniListListStatus, AniListMediaKind, AniListStats};
use ruka_ui::icons;
use ruka_ui::primitives::{
    HeroFact, MediaCardProps, SeriesHeroData, StackKey, frosted_button_skin,
    ghost_danger_button_skin, ghost_icon_button, hero_button_size, media_card, scroll_view,
    section_title, series_hero_card,
};
use ruka_ui::shell::scaled_text_style;
use rune::{El, GrowthSpec, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, Callout, SegmentedControl, Spinner, TextInput,
};

use crate::state::{AniListHubTab, SettingsTab, State, WorkerOut};

const GRID_GAP: f32 = 18.0;
const GRID_PAD_X: f32 = 20.0;

fn grid_metrics(pane_w: f32, card_w: f32) -> (usize, f32) {
    let avail_w = (pane_w - GRID_PAD_X * 2.0).max(card_w);
    let cols = (((avail_w + GRID_GAP) / (card_w + GRID_GAP)).floor() as usize).max(1);
    let grid_w = cols as f32 * card_w + (cols.saturating_sub(1)) as f32 * GRID_GAP;
    (cols, grid_w)
}

fn format_with_commas(n: u32) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let len = bytes.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn stat_tile(label: &str, value: String, show_star: bool, k: &rune_kit::Kit) -> El {
    let val_size = if k.touch_controls() { 28.0 } else { 24.0 };
    let val_el = if show_star {
        row()
            .gap(6.0)
            .center_y()
            .child(icon(&icons::STAR_FILLED, 16.0).color(k.c.text_accent))
            .child(
                text(value)
                    .font(scaled_text_style(k.ty.body_medium, val_size, val_size + 6.0, k))
                    .color(k.c.text_base),
            )
    } else {
        row().center_y().child(
            text(value)
                .font(scaled_text_style(k.ty.body_medium, val_size, val_size + 6.0, k))
                .color(k.c.text_base),
        )
    };
    col()
        .grow(1.0)
        .min_w(120.0)
        .py(8.0)
        .px(12.0)
        .gap(4.0)
        .center()
        .child(val_el)
        .child(
            text(label)
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
        )
}

fn stats_strip(stats: &AniListStats, kind: AniListMediaKind, pane_w: f32, k: &rune_kit::Kit) -> El {
    let score_str = |s: f32| {
        if s > 0.0 {
            format!("{s:.1}")
        } else {
            "—".to_owned()
        }
    };
    let tiles: [(&'static str, String, bool); 4] = match kind {
        AniListMediaKind::Manga => [
            ("Manga Titles", format_with_commas(stats.manga_count), false),
            ("Chapters Read", format_with_commas(stats.chapters_read), false),
            ("Volumes Read", format_with_commas(stats.volumes_read), false),
            ("Mean Score", score_str(stats.manga_mean_score), stats.manga_mean_score > 0.0),
        ],
        AniListMediaKind::Anime => {
            let hours = stats.minutes_watched / 60;
            let time_str = if hours >= 24 {
                format!("{:.1} days", hours as f32 / 24.0)
            } else {
                format!("{hours} hrs")
            };
            [
                ("Anime Titles", format_with_commas(stats.anime_count), false),
                ("Episodes Watched", format_with_commas(stats.episodes_watched), false),
                ("Time Watched", time_str, false),
                ("Mean Score", score_str(stats.anime_mean_score), stats.anime_mean_score > 0.0),
            ]
        }
    };

    let show_dividers = pane_w >= 620.0;
    let mut strip = row()
        .w_full()
        .min_w(0.0)
        .px(16.0)
        .py(18.0)
        .gap(if show_dividers { 0.0 } else { 12.0 })
        .center_y()
        .radius(k.radius.lg)
        .continuous_corners()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted);
    if !show_dividers {
        strip = strip.flex_wrap();
    }
    for (i, (label, value, star)) in tiles.into_iter().enumerate() {
        if show_dividers && i > 0 {
            strip = strip.child(el().w(1.0).h(40.0).fill(k.c.border_muted));
        }
        strip = strip.child(stat_tile(label, value, star, k));
    }
    strip
}

fn item_badge(item: &AniListListItem) -> Option<String> {
    if item.score > 0.0 {
        return Some(format!("{:.1} / 10", item.score));
    }
    if let Some(avg) = item.average_score {
        return Some(format!("{avg}%"));
    }
    item.list_status.map(|st| st.label(item.kind).to_owned())
}

fn item_subtitle(item: &AniListListItem) -> String {
    let unit = item.kind.unit_short();
    match (item.list_status, item.total_progress()) {
        (Some(st), Some(total)) if item.progress > 0 => {
            format!("{} · {unit} {}/{total}", st.label(item.kind), item.progress)
        }
        (Some(st), None) if item.progress > 0 => {
            format!("{} · {unit} {}", st.label(item.kind), item.progress)
        }
        (Some(st), _) => st.label(item.kind).to_owned(),
        (None, Some(total)) => format!("{total} {}", unit.trim_end_matches('.')),
        (None, None) => item.format.clone().unwrap_or_else(|| item.kind.label().to_owned()),
    }
}

fn stepper_pill(label: &str, value: String, dec_btn: El, inc_btn: El, show_star: bool, k: &rune_kit::Kit) -> El {
    let val_el = if show_star {
        row()
            .gap(4.0)
            .center_y()
            .child(icon(&icons::STAR_FILLED, 13.0).color(k.c.text_accent))
            .child(text(value).font(k.ty.ui_medium).color(k.c.text_base))
    } else {
        row()
            .center_y()
            .child(text(value).font(k.ty.ui_medium).color(k.c.text_base))
    };
    col()
        .gap(4.0)
        .min_w(140.0)
        .child(text(label).font(k.ty.caption()).color(k.c.text_muted))
        .child(
            row()
                .px(6.0)
                .py(4.0)
                .gap(8.0)
                .center_y()
                .radius(k.radius.md)
                .continuous_corners()
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_muted)
                .child(dec_btn)
                .child(el().grow(1.0).center().child(val_el))
                .child(inc_btn),
        )
}

fn find_local_series_for_media(s: &State, out: &WorkerOut, media_id: u64) -> Option<String> {
    let cache = s.query_cache.borrow();
    for g in cache.series_groups.iter() {
        if s.lookup_tracker_binding(&g.name)
            .is_some_and(|b| b.media_id == media_id)
        {
            return Some(g.name.clone());
        }
    }
    drop(cache);
    for g in out
        .library
        .series_groups_filtered("", true, ruka_core::library::LibraryFilter::All)
    {
        if s.lookup_tracker_binding(&g.name)
            .is_some_and(|b| b.media_id == media_id)
        {
            return Some(g.name);
        }
    }
    None
}

fn anilist_details_view(
    s: &State,
    item: &AniListListItem,
    out: &WorkerOut,
    pane_w: f32,
    k: &rune_kit::Kit,
) -> El {
    let back_btn = ghost_icon_button(&icons::CHEVRON_LEFT)
        .help("Back to AniList")
        .on_press(|st: &mut State| {
            st.anilist_selected_item = None;
            st.synopsis_expanded = false;
        })
        .build(k);

    let refresh_btn = if s.anilist_tab == AniListHubTab::Discover {
        ghost_icon_button(&icons::REFRESH)
            .help("Refresh Discover results")
            .on_press(|st: &mut State| st.request_anilist_browse())
            .build(k)
    } else {
        let age = format_cache_age(out.anilist_hub_fetched_at, now_epoch_secs());
        ghost_icon_button(&icons::REFRESH)
            .help(format!("Refresh from AniList (cached {age})"))
            .on_press(|st: &mut State| st.request_anilist_hub_force(true))
            .build(k)
    };

    let header = col()
        .w_full()
        .child(
            row()
                .w_full()
                .px(GRID_PAD_X)
                .py(6.0)
                .gap(12.0)
                .center_y()
                .child(back_btn)
                .child(el().grow(1.0).min_w(0.0))
                .child(refresh_btn),
        )
        .child(el().w_full().h(1.0).fill(k.c.border_muted));

    let narrow = pane_w < 640.0;
    let subtitle = {
        let mut parts = vec![item.kind.label().to_owned()];
        if let Some(fmt) = item.format.as_deref()
            && !fmt.eq_ignore_ascii_case(item.kind.label())
        {
            parts.push(fmt.to_owned());
        }
        if let Some(year) = item.year {
            parts.push(year.to_string());
        }
        parts.join(" · ")
    };

    let mut facts: Vec<HeroFact> = Vec::new();
    if let Some(avg) = item.average_score {
        facts.push(HeroFact::new("Score", format!("{avg}%")).with_star());
    }
    if let Some(st) = item.media_status.as_deref() {
        facts.push(HeroFact::new("Status", st));
    }
    if let Some(label) = item.card_schedule_label() {
        let fact_label = if item.next_airing_episode.is_some() {
            "Next Airing"
        } else if item.kind == AniListMediaKind::Anime {
            "Premiere"
        } else {
            "Schedule"
        };
        facts.push(HeroFact::new(fact_label, label));
    }
    if let Some(total) = item.total_progress() {
        let label = if item.kind == AniListMediaKind::Anime {
            "Episodes"
        } else {
            "Chapters"
        };
        facts.push(HeroFact::new(label, total.to_string()));
    }
    if let Some(vols) = item.total_volumes {
        facts.push(HeroFact::new("Volumes", vols.to_string()));
    }

    let synopsis_el = item.description.as_deref().map(|desc| {
        let is_long = desc.chars().count() > 280;
        let expanded = s.synopsis_expanded;
        let mut syn_col = col().w_full().min_w(0.0).gap(8.0).child(if is_long && !expanded {
            text(desc)
                .font(k.ty.body)
                .color(k.c.text_muted)
                .max_lines(4)
                .wrap()
        } else {
            text(desc).font(k.ty.body).color(k.c.text_muted).wrap()
        });
        if is_long {
            syn_col = syn_col.child(
                row().child(
                    Button::new(if expanded { "Show less" } else { "Read more" })
                        .icon(if expanded {
                            &icons::CHEVRON_UP
                        } else {
                            &icons::CHEVRON_DOWN
                        })
                        .control_size(rune_kit::ControlSize::Small)
                        .skin(frosted_button_skin(k))
                        .on_press(|st: &mut State| {
                            st.synopsis_expanded = !st.synopsis_expanded;
                        })
                        .build(k),
                ),
            );
        }
        syn_col
    });

    let btn_size = hero_button_size(k);
    let mut actions: Vec<El> = Vec::new();
    if item.kind == AniListMediaKind::Manga
        && let Some(local_series) = find_local_series_for_media(s, out, item.media_id)
    {
        actions.push(
            Button::new("Read Local")
                .icon(&icons::READER)
                .control_size(btn_size)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                .on_press(move |st: &mut State| st.open_series(local_series.clone()))
                .build(k),
        );
    } else if item.entry_id.is_none() {
        let add_item = item.clone();
        actions.push(
            Button::new("Add to Planning")
                .icon(&icons::PLUS)
                .control_size(btn_size)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                .on_press(move |st: &mut State| {
                    st.save_anilist_entry(
                        add_item.clone(),
                        AniListListStatus::Planning,
                        0,
                        0,
                        0.0,
                    );
                })
                .build(k),
        );
    }
    let url = item.web_url();
    actions.push(
        Button::new("Open on AniList")
            .icon(&icons::EXTERNAL_LINK)
            .control_size(btn_size)
            .skin(frosted_button_skin(k))
            .on_press(move |_: &mut State, tx: &mut Tx| {
                let _ = tx.open_url_redacted(&url);
            })
            .build(k),
    );

    let hero = series_hero_card(
        SeriesHeroData {
            title: &item.title,
            subtitle: Some(&subtitle),
            meta_line: None,
            cover: out.anilist_hub_covers.get(&item.media_id),
            banner: out.anilist_banners.get(&item.media_id),
            fallback_icon: &icons::ANILIST,
            facts: &facts,
            genres: &item.genres,
            synopsis: synopsis_el,
            actions,
            narrow,
        },
        k,
    );

    // High-contrast, wrapping status pills (crystal clear active state on any theme).
    let mut status_picker = row().w_full().min_w(0.0).gap(8.0).flex_wrap().center_y();
    for st_opt in AniListListStatus::ALL {
        let active = item.list_status == Some(st_opt);
        let status_item = item.clone();
        let mut btn = Button::new(st_opt.label(item.kind));
        if active {
            btn = btn
                .icon(&icons::CHECK)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit));
        } else {
            btn = btn.skin(frosted_button_skin(k));
        }
        status_picker = status_picker.child(
            btn.on_press(move |app: &mut State| {
                let next_prog = if st_opt == AniListListStatus::Completed {
                    status_item.total_progress().unwrap_or(status_item.progress)
                } else {
                    status_item.progress
                };
                app.save_anilist_entry(
                    status_item.clone(),
                    st_opt,
                    next_prog,
                    status_item.progress_volumes,
                    status_item.score,
                );
            })
            .build(k),
        );
    }

    let unit_name = if item.kind == AniListMediaKind::Anime {
        "Episodes"
    } else {
        "Chapters"
    };
    let total_label = item
        .total_progress()
        .map_or("?".to_owned(), |t| t.to_string());
    let dec_item = item.clone();
    let inc_item = item.clone();
    let prog_pill = stepper_pill(
        unit_name,
        format!("{} / {total_label}", item.progress),
        ghost_icon_button(&icons::MINUS)
            .help("Decrease progress")
            .disabled(item.progress == 0)
            .on_press(move |app: &mut State| {
                let st = dec_item.list_status.unwrap_or(AniListListStatus::Current);
                app.save_anilist_entry(
                    dec_item.clone(),
                    st,
                    dec_item.progress.saturating_sub(1),
                    dec_item.progress_volumes,
                    dec_item.score,
                );
            })
            .build(k),
        ghost_icon_button(&icons::PLUS)
            .help("Increase progress")
            .disabled(item.total_progress().is_some_and(|t| item.progress >= t))
            .on_press(move |app: &mut State| {
                let next = inc_item.progress.saturating_add(1);
                let capped = inc_item.total_progress().map_or(next, |t| next.min(t));
                let next_status = if inc_item.total_progress().is_some_and(|t| capped >= t) {
                    AniListListStatus::Completed
                } else {
                    inc_item.list_status.unwrap_or(AniListListStatus::Current)
                };
                app.save_anilist_entry(
                    inc_item.clone(),
                    next_status,
                    capped,
                    inc_item.progress_volumes,
                    inc_item.score,
                );
            })
            .build(k),
        false,
        k,
    );

    let dec_score_item = item.clone();
    let inc_score_item = item.clone();
    let score_display = if item.score > 0.0 {
        format!("{:.1} / 10", item.score)
    } else {
        "Unscored".to_owned()
    };
    let score_pill = stepper_pill(
        "Score",
        score_display,
        ghost_icon_button(&icons::MINUS)
            .help("Decrease score")
            .disabled(item.score <= 0.0)
            .on_press(move |app: &mut State| {
                let st = dec_score_item
                    .list_status
                    .unwrap_or(AniListListStatus::Current);
                app.save_anilist_entry(
                    dec_score_item.clone(),
                    st,
                    dec_score_item.progress,
                    dec_score_item.progress_volumes,
                    (dec_score_item.score - 0.5).max(0.0),
                );
            })
            .build(k),
        ghost_icon_button(&icons::PLUS)
            .help("Increase score")
            .disabled(item.score >= 10.0)
            .on_press(move |app: &mut State| {
                let st = inc_score_item
                    .list_status
                    .unwrap_or(AniListListStatus::Current);
                app.save_anilist_entry(
                    inc_score_item.clone(),
                    st,
                    inc_score_item.progress,
                    inc_score_item.progress_volumes,
                    (inc_score_item.score + 0.5).min(10.0),
                );
            })
            .build(k),
        item.score > 0.0,
        k,
    );

    let mut steppers = row().w_full().min_w(0.0).gap(16.0).flex_wrap().center_y();
    steppers = steppers.child(prog_pill);
    if item.kind == AniListMediaKind::Manga {
        let dec_v = item.clone();
        let inc_v = item.clone();
        let vol_total = item.total_volumes.map_or("?".to_owned(), |v| v.to_string());
        steppers = steppers.child(stepper_pill(
            "Volumes",
            format!("{} / {vol_total}", item.progress_volumes),
            ghost_icon_button(&icons::MINUS)
                .help("Decrease volume")
                .disabled(item.progress_volumes == 0)
                .on_press(move |app: &mut State| {
                    let st = dec_v.list_status.unwrap_or(AniListListStatus::Current);
                    app.save_anilist_entry(
                        dec_v.clone(),
                        st,
                        dec_v.progress,
                        dec_v.progress_volumes.saturating_sub(1),
                        dec_v.score,
                    );
                })
                .build(k),
            ghost_icon_button(&icons::PLUS)
                .help("Increase volume")
                .disabled(item.total_volumes.is_some_and(|t| item.progress_volumes >= t))
                .on_press(move |app: &mut State| {
                    let st = inc_v.list_status.unwrap_or(AniListListStatus::Current);
                    let next_v = inc_v.progress_volumes.saturating_add(1);
                    let capped_v = inc_v.total_volumes.map_or(next_v, |t| next_v.min(t));
                    app.save_anilist_entry(
                        inc_v.clone(),
                        st,
                        inc_v.progress,
                        capped_v,
                        inc_v.score,
                    );
                })
                .build(k),
            false,
            k,
        ));
    }
    steppers = steppers.child(score_pill);

    // Subtle progress bar using native rune_kit::Progress if total known.
    let progress_bar = item
        .progress_fraction()
        .map(|frac| rune_kit::Progress::new(Some(frac.clamp(0.0, 1.0))).build(k));

    let mut list_header = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(section_title("Your List", k))
        .child(el().grow(1.0));
    if let Some(entry_id) = item.entry_id {
        let media_id = item.media_id;
        let kind = item.kind;
        list_header = list_header.child(
            Button::new("Remove from List")
                .icon(&icons::TRASH)
                .skin(ghost_danger_button_skin(k))
                .on_press(move |st: &mut State| {
                    st.delete_anilist_entry(entry_id, media_id, kind);
                })
                .build(k),
        );
    }

    let list_card = col()
        .w_full()
        .min_w(0.0)
        .px(24.0)
        .py(18.0)
        .gap(14.0)
        .radius(k.radius.lg)
        .continuous_corners()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .child(list_header)
        .child(row().w_full().min_w(0.0).child(status_picker))
        .children(progress_bar)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(steppers);

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(scroll_view(
            ScrollSpec::default(),
            col()
                .w_full()
                .px(GRID_PAD_X)
                .py(18.0)
                .gap(18.0)
                .child(hero)
                .child(list_card),
            k,
        ))
}

pub fn anilist_hub_view(
    s: &State,
    out: Option<&WorkerOut>,
    pane_w: f32,
    k_rc: &Rc<rune_kit::Kit>,
) -> El {
    let k: &rune_kit::Kit = k_rc;

    if !s.anilist_connected {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(14.0)
            .px(24.0)
            .child(icon(&icons::ANILIST, 40.0).color(k.c.text_accent))
            .child(
                text("Connect AniList")
                    .font(scaled_text_style(k.ty.body_medium, 20.0, 26.0, k))
                    .color(k.c.text_base),
            )
            .child(
                text("Browse anime and manga, view your stats, and update your lists natively.")
                    .font(k.ty.body)
                    .color(k.c.text_muted),
            )
            .child(
                Button::new("Open AniList Settings")
                    .icon(&icons::ANILIST)
                    .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit))
                    .on_press(|app: &mut State| {
                        app.settings_open = true;
                        app.settings_tab = SettingsTab::Trackers;
                    })
                    .build(k),
            );
    }

    let Some(out) = out else {
        return col().w_full().h_full().center().child(Spinner::new().size(24.0).essential(true).build(k));
    };

    if let Some(selected) = s.anilist_selected_item.as_ref() {
        let live_item = match selected.kind {
            AniListMediaKind::Anime => out
                .anilist_anime_list
                .iter()
                .find(|e| e.media_id == selected.media_id),
            AniListMediaKind::Manga => out
                .anilist_manga_list
                .iter()
                .find(|e| e.media_id == selected.media_id),
        }
        .or_else(|| {
            out.anilist_browse_results
                .iter()
                .find(|e| e.media_id == selected.media_id)
        })
        .unwrap_or(selected);
        return anilist_details_view(s, live_item, out, pane_w, k);
    }

    let tab_control = SegmentedControl::new(
        &["My Lists", "Discover"],
        Some(match s.anilist_tab {
            AniListHubTab::MyList => 0,
            AniListHubTab::Discover => 1,
        }),
    )
    .fit()
    .label("AniList Section")
    .on_pick(|st: &mut State, idx, _| {
        st.anilist_tab = if idx == 1 {
            AniListHubTab::Discover
        } else {
            AniListHubTab::MyList
        };
        if st.anilist_tab == AniListHubTab::Discover {
            st.request_anilist_browse();
        }
    })
    .build(k);

    let kind_control = SegmentedControl::new(
        &AniListMediaKind::LABELS,
        Some(s.anilist_media_kind.index()),
    )
    .fit()
    .label("Media Type")
    .on_pick(|st: &mut State, idx, _| {
        let next = AniListMediaKind::from_index(idx);
        if st.anilist_media_kind != next {
            st.anilist_media_kind = next;
            if st.anilist_tab == AniListHubTab::Discover {
                st.request_anilist_browse();
            } else {
                st.request_anilist_hub();
            }
        }
    })
    .build(k);

    let search_placeholder = if s.anilist_tab == AniListHubTab::Discover {
        format!("Search AniList {}…", s.anilist_media_kind.label().to_lowercase())
    } else {
        format!("Filter my {}…", s.anilist_media_kind.label().to_lowercase())
    };
    let wide_bar = pane_w >= 860.0;
    let search_input = TextInput::new(&s.anilist_search_edit)
        .leading_icon(&icons::SEARCH)
        .placeholder(search_placeholder)
        .width(if wide_bar { Some(220.0) } else { None })
        .on_edit(|st: &mut State| &mut st.anilist_search_edit)
        .build(k);
    let mut search_row = row().gap(6.0).center_y().min_w(0.0).child(
        if wide_bar {
            search_input
        } else {
            el().grow(1.0).min_w(120.0).child(search_input)
        },
    );
    if !s.anilist_search_edit.text.is_empty() {
        search_row = search_row.child(
            ghost_icon_button(&icons::CLOSE)
                .help("Clear search")
                .on_press(|st: &mut State| {
                    st.anilist_search_edit = rune::TextEdit::new("");
                    if st.anilist_tab == AniListHubTab::Discover {
                        st.request_anilist_browse();
                    }
                })
                .build(k),
        );
    }
    if s.anilist_tab == AniListHubTab::Discover {
        search_row = search_row.child(
            Button::new("Search")
                .icon(&icons::SEARCH)
                .on_press(|st: &mut State| st.request_anilist_browse())
                .build(k),
        );
    }

    let refresh_btn = ghost_icon_button(&icons::REFRESH)
        .help("Refresh from AniList")
        .on_press(|st: &mut State| {
            if st.anilist_tab == AniListHubTab::Discover {
                st.request_anilist_browse();
            } else {
                st.request_anilist_hub_force(true);
            }
        })
        .build(k);

    let top_bar = if wide_bar {
        row()
            .w_full()
            .px(GRID_PAD_X)
            .py(12.0)
            .gap(10.0)
            .center_y()
            .flex_wrap()
            .child(tab_control)
            .child(kind_control)
            .child(el().grow(1.0).min_w(0.0))
            .child(search_row)
            .child(refresh_btn)
    } else {
        col()
            .w_full()
            .px(GRID_PAD_X)
            .py(10.0)
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(tab_control)
                    .child(kind_control)
                    .child(el().grow(1.0).min_w(0.0))
                    .child(refresh_btn),
            )
            .child(search_row.w_full())
    };

    let header = col()
        .w_full()
        .child(top_bar)
        .child(el().w_full().h(1.0).fill(k.c.border_muted));

    let query_l = s.anilist_search_edit.text.trim().to_ascii_lowercase();
    let filtered_items: Vec<AniListListItem> = match s.anilist_tab {
        AniListHubTab::MyList => {
            let src = match s.anilist_media_kind {
                AniListMediaKind::Anime => &out.anilist_anime_list,
                AniListMediaKind::Manga => &out.anilist_manga_list,
            };
            src.iter()
                .filter(|it| {
                    if let Some(st) = s.anilist_status_filter
                        && it.list_status != Some(st)
                    {
                        return false;
                    }
                    if !query_l.is_empty() && !it.title.to_ascii_lowercase().contains(&query_l) {
                        return false;
                    }
                    true
                })
                .cloned()
                .collect()
        }
        AniListHubTab::Discover => out.anilist_browse_results.clone(),
    };

    let loading = match s.anilist_tab {
        AniListHubTab::MyList => out.anilist_hub_loading,
        AniListHubTab::Discover => out.anilist_browse_loading,
    };

    let mut content = col().w_full().px(GRID_PAD_X).py(16.0).gap(14.0);
    if s.anilist_tab == AniListHubTab::MyList
        && let Some(stats) = out.anilist_stats.as_ref()
    {
        content = content.child(stats_strip(stats, s.anilist_media_kind, pane_w, k));
    }
    if s.anilist_tab == AniListHubTab::MyList {
        let src = match s.anilist_media_kind {
            AniListMediaKind::Anime => &out.anilist_anime_list,
            AniListMediaKind::Manga => &out.anilist_manga_list,
        };
        let mut status_bar = row().w_full().min_w(0.0).gap(8.0).flex_wrap().center_y();
        let all_label = if src.is_empty() {
            "All".to_owned()
        } else {
            format!("All · {}", src.len())
        };
        let mut all_btn = Button::new(all_label);
        if s.anilist_status_filter.is_none() {
            all_btn = all_btn
                .icon(&icons::CHECK)
                .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit));
        } else {
            all_btn = all_btn.skin(frosted_button_skin(k));
        }
        status_bar = status_bar.child(
            all_btn
                .on_press(|st: &mut State| {
                    st.anilist_status_filter = None;
                    st.request_anilist_hub();
                })
                .build(k),
        );
        for st_opt in AniListListStatus::ALL {
            let count = src.iter().filter(|it| it.list_status == Some(st_opt)).count();
            let label = if count > 0 {
                format!("{} · {count}", st_opt.label(s.anilist_media_kind))
            } else {
                st_opt.label(s.anilist_media_kind).to_owned()
            };
            let mut btn = Button::new(label);
            if s.anilist_status_filter == Some(st_opt) {
                btn = btn
                    .icon(&icons::CHECK)
                    .skin(ButtonSkin::for_variant(k, ButtonVariant::Submit));
            } else {
                btn = btn.skin(frosted_button_skin(k));
            }
            status_bar = status_bar.child(
                btn.on_press(move |st: &mut State| {
                    st.anilist_status_filter = Some(st_opt);
                    st.request_anilist_hub();
                })
                .build(k),
            );
        }
        content = content.child(status_bar);
    }

    if let Some(err) = out.anilist_hub_error.as_deref() {
        content = content.child(
            Callout::danger()
                .title("AniList Error")
                .description(err)
                .build(k),
        );
    }

    if loading && filtered_items.is_empty() {
        return col()
            .w_full()
            .h_full()
            .child(header)
            .child(content)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .center()
                    .gap(10.0)
                    .child(Spinner::new().size(24.0).essential(true).build(k))
                    .child(text("Loading from AniList…").font(k.ty.body).color(k.c.text_muted)),
            );
    }

    if filtered_items.is_empty() {
        let has_query = !s.anilist_search_edit.text.trim().is_empty();
        let empty_msg = if s.anilist_tab == AniListHubTab::Discover && has_query {
            format!(
                "No results found for \"{}\".",
                s.anilist_search_edit.text.trim()
            )
        } else if s.anilist_tab == AniListHubTab::Discover {
            "Search or tap Refresh to discover trending titles on AniList.".to_owned()
        } else {
            "No entries match this filter.".to_owned()
        };
        let mut empty_col = col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(10.0)
            .py(32.0)
            .child(icon(&icons::ANILIST, 32.0).color(k.c.icon_faint))
            .child(text(empty_msg).font(k.ty.body).color(k.c.text_muted));
        if has_query {
            let is_discover = s.anilist_tab == AniListHubTab::Discover;
            empty_col = empty_col.child(
                Button::new("Clear Search")
                    .icon(&icons::CLOSE)
                    .skin(frosted_button_skin(k))
                    .on_press(move |st: &mut State| {
                        st.anilist_search_edit = rune::TextEdit::default();
                        if is_discover {
                            st.request_anilist_browse();
                        }
                    })
                    .build(k),
            );
        }
        return col()
            .w_full()
            .h_full()
            .child(header)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .child(content)
                    .child(empty_col),
            );
    }

    let card_size = s.card_size;
    let card_cell = card_size.cell_size();
    let (cols, grid_w) = grid_metrics(pane_w, card_cell.0);
    let items_rc: Rc<[AniListListItem]> = Rc::from(filtered_items);
    let count = items_rc.len();
    let key_items = Rc::clone(&items_rc);
    let build_items = Rc::clone(&items_rc);
    let k_grid = Rc::clone(k_rc);

    let grid = col()
        .key("anilist-virtual-grid")
        .w(grid_w)
        .gap(GRID_GAP)
        .growth(GrowthSpec::default())
        .virtual_fill(rune::VirtualFill::Eager)
        .virtual_keep_mounted_up_to(24)
        .virtual_rows_version((
            count,
            s.anilist_tab as u8,
            s.anilist_media_kind as u8,
            s.anilist_status_filter.map_or(99u8, |v| v as u8),
            s.card_size as u8,
            out.anilist_hub_covers.len(),
        ))
        .virtual_grid_cols(cols)
        .virtual_grid::<State>(
            count,
            card_cell,
            move |_st, idx| {
                let id = key_items.get(idx).map_or(idx as u64, |it| it.media_id);
                let mut buf = StackKey::<32>::new();
                let _ = write!(&mut buf, "anilist-tile-{id}");
                Cow::Owned(buf.as_str().to_owned())
            },
            move |st, idx| {
                let (cw, ch) = card_size.cell_size();
                let Some(item) = build_items.get(idx).cloned() else {
                    return el().w(cw).h(ch);
                };
                let cover = st
                    .out
                    .lock()
                    .ok()
                    .and_then(|o| o.anilist_hub_covers.get(&item.media_id).cloned());
                let badge = item_badge(&item);
                let footer_pill = item.card_schedule_label();
                let sub = item_subtitle(&item);
                let completed = item.list_status == Some(AniListListStatus::Completed);
                let progress = item.progress_fraction();
                let mut card_key = StackKey::<32>::new();
                let _ = write!(&mut card_key, "anilist-card-{}", item.media_id);
                let click_item = item.clone();
                let placeholder_color = item
                    .cover_color
                    .as_deref()
                    .and_then(|hex| ruka_core::themes::parse_hex_rgba(hex).ok())
                    .map(|[r, g, b, a]| rune::Color::srgba_u8(r, g, b, a));
                el().w(cw).child(
                    el().key(card_key.as_str())
                        .w(cw)
                        .on_press(move |app: &mut State| {
                            let persist_to_disk = click_item.entry_id.is_some();
                            app.prioritize_anilist_card_media(
                                click_item.media_id,
                                click_item.cover_url.as_deref(),
                                click_item.banner_url.as_deref(),
                                persist_to_disk,
                            );
                            app.anilist_selected_item = Some(click_item.clone());
                            app.synopsis_expanded = false;
                        })
                        .child(media_card(
                            MediaCardProps {
                                title: &item.title,
                                subtitle: Some(&sub),
                                progress,
                                cover: cover.as_ref(),
                                placeholder_color,
                                size: card_size,
                                selected: false,
                                badge: badge.as_deref(),
                                footer_pill: footer_pill.as_deref(),
                                completed,
                                missing: false,
                                linked: false,
                            },
                            &k_grid,
                        )),
                )
            },
        );

    col()
        .w_full()
        .h_full()
        .child(header)
        .child(scroll_view(
            ScrollSpec::default(),
            content.child(col().w_full().items_center().child(grid)),
            k,
        ))
}
