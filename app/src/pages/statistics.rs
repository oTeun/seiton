//! Statistics page (STAT-01..03, STAT-05): a dashboard of the list. Headline figures, the list
//! by status, scores against AniList, and what the list is made of (genres, release years,
//! formats, studios), then local data sizes. Status, genre, year and format marks open the
//! Anime List filtered to them.
//!
//! List numbers are computed from the in-memory rows when the list changes; the image cache
//! is measured on a background thread when the page opens or on F5. The page is its own view
//! (#299): it asks the [`Shell`] to open the list or settings through [`StatisticsEvent`]s.

use std::path::Path;

use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};
use seiton_core::format::format_name;
use seiton_core::stats::{
    ListStats, SCORE_BUCKETS, Tally, YearSpan, distribution_labels, format_bytes, format_deviation,
    format_long_duration, format_mean_score, format_score, format_score_delta, format_score_value,
    format_short_duration, year_columns,
};
use seiton_core::{ListGroup, MediaFormat, ScoreFormat};
use seiton_store::CacheKind;
use seiton_ui::anime::{group_color, status_dot};
use seiton_ui::button::btn_ghost;
use seiton_ui::clip;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::score::score_text;
use seiton_ui::theme::{Theme, layout, wash, wash_level};
use seiton_ui::typography::{tabular, ui_size};

use super::settings::SettingsPage;
use super::{empty_state, scrolled_page};
use crate::nav::{ListTab, Page};
use crate::pages::anime_item::Collection;
use crate::shell::Shell;
use crate::state::{AppState, OrLog};

/// The dashboard stops growing here, so bars and rows stay readable on wide windows.
const MAX_W: f32 = 1120.0;
/// Two cards share a row down to this width each, then stack.
const CARD_MIN_W: f32 = 340.0;
/// Plot height of the column charts (scores, release years).
const CHART_H: f32 = 120.0;
/// Rows in the ranked lists.
const GENRE_ROWS: usize = 8;
const STUDIO_ROWS: usize = 6;
/// Columns of the release-year chart; older years fold into the first.
const YEAR_COLS: usize = 18;
/// Width of the name column in the ranked lists.
const NAME_W: f32 = 112.0;
/// Hover group of a chart column: the whole column lights its bar.
const CHART_COLUMN: &str = "stat-chart-column";

/// What the Statistics page asks of the [`Shell`]. Emitted rather than called, so the page
/// never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum StatisticsEvent {
    /// Open the Anime List at a tab with only this filter on.
    OpenList(ListTab, ListFilter),
    /// Open the settings page that clears the caches.
    ManageStorage,
}

/// The one filter a statistic opens the list with.
#[derive(Clone, Debug, PartialEq)]
pub enum ListFilter {
    None,
    Genre(String),
    Format(MediaFormat),
    Year(u16),
}

/// Measured local data (STAT-03).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalData {
    pub image_files: u64,
    pub image_bytes: u64,
    pub metadata_rows: u64,
    pub metadata_bytes: u64,
    pub torrent_files: u64,
    pub torrent_bytes: u64,
}

/// The Statistics page as its own view (#299, like Torrents in #126).
pub struct StatisticsPage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// The last measurement (STAT-03).
    local: Option<LocalData>,
    /// A measurement is running.
    busy: bool,
    /// Last observed `(list_version, score_format)` so unrelated `AppState` notifies skip redraws.
    seen_state: (u64, ScoreFormat),
    /// Cached list statistics for `list_version`.
    cached_stats: Option<(u64, ListStats)>,
}

impl EventEmitter<StatisticsEvent> for StatisticsPage {}

/// Count regular files and their total size directly inside `dir` (recursing into
/// subdirectories). A missing directory counts as empty.
pub fn dir_usage(dir: &Path) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else if meta.is_file() {
                files += 1;
                bytes += meta.len();
            }
        }
    }
    (files, bytes)
}

/// `6 d 16 h` as `6d 16h`, so the figure reads as one.
fn tight(duration: String) -> String {
    duration
        .replace(" d", "d")
        .replace(" h", "h")
        .replace(" min", "m")
}

/// "27%" of `n` in `total`; "0%" for an empty total.
fn percent(n: usize, total: usize) -> String {
    if total == 0 {
        return "0%".into();
    }
    format!("{}%", (n as f64 * 100.0 / total as f64).round())
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A dashboard card: title row (with optional `meta` on the right), then the body.
fn card(theme: &Theme, title: &str, meta: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_MD))
        .p(px(layout::SPACE_LG))
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .child(
            div()
                .min_h(px(20.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_SM))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(SharedString::from(title.to_string())),
                )
                .children(meta),
        )
}

/// Muted text for a card's title row.
fn meta_text(theme: &Theme, text: String) -> AnyElement {
    div()
        .flex_none()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_features(tabular())
        .text_color(theme.text_muted)
        .child(text)
        .into_any_element()
}

/// Two columns of cards that stack once each would be narrower than [`CARD_MIN_W`]. Side by
/// side the columns end level: the card each column names in `grow` takes the spare height.
fn card_columns(columns: [(Vec<Div>, usize); 2]) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(layout::SPACE_LG))
        .children(columns.into_iter().map(|(cards, grow)| {
            div()
                .flex_1()
                .min_w(px(CARD_MIN_W))
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_LG))
                .children(
                    cards
                        .into_iter()
                        .enumerate()
                        .map(move |(i, c)| c.when(i == grow, |c| c.flex_1())),
                )
        }))
}

/// A quiet stand-in inside a card that has nothing to show.
fn card_empty(theme: &Theme, text: &str) -> Div {
    div()
        .flex_1()
        .min_h(px(CHART_H))
        .flex()
        .items_center()
        .justify_center()
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text_faint)
        .child(SharedString::from(text.to_string()))
}

/// One headline figure: label, value (full value in a tooltip, UX.md D7) and a muted line.
fn kpi(theme: &Theme, label: &str, value: String, full: Option<String>, sub: String) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_2XS))
        .px(px(layout::SPACE_LG))
        .py(px(layout::SPACE_MD))
        .child(
            div()
                .truncate()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_string())),
        )
        .child(
            div()
                .id(SharedString::from(format!("stat-{label}")))
                .whitespace_nowrap()
                .text_size(ui_size(layout::TEXT_DISPLAY))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(theme.text)
                .child(value)
                .when_some(full, |el, full| el.tooltip(text_tooltip(full))),
        )
        .child(
            div()
                .truncate()
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_features(tabular())
                .text_color(theme.text_faint)
                .child(sub),
        )
}

/// STAT-01: the headline figures in one band, divided by hairlines.
fn headline(theme: &Theme, format: ScoreFormat, s: &ListStats) -> Div {
    let completed = s.by_group[ListGroup::Completed as usize] as u64;
    let figures = [
        kpi(
            theme,
            "Anime",
            s.anime_count.to_string(),
            None,
            format!("{completed} completed"),
        ),
        kpi(
            theme,
            "Episodes",
            s.episodes_watched.to_string(),
            None,
            format!("{} left", s.episodes_planned),
        ),
        kpi(
            theme,
            "Watch time",
            tight(format_short_duration(s.minutes_watched)),
            Some(format_long_duration(s.minutes_watched)),
            format!("{} left", tight(format_short_duration(s.minutes_planned))),
        ),
        kpi(
            theme,
            "Mean score",
            format_mean_score(format, s, "\u{2013}"),
            None,
            format!("{} scored", s.scored),
        ),
    ];
    div()
        .grid()
        .grid_cols(4)
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .children(
            figures
                .into_iter()
                .enumerate()
                .map(|(i, f)| f.when(i > 0, |el| el.border_l_1().border_color(theme.border))),
        )
}

/// The list by status: one strip in the list's status colours, then a cell per status that
/// opens that tab.
fn status_card(theme: &Theme, s: &ListStats, cx: &Context<StatisticsPage>) -> Div {
    let total = s.by_group.iter().sum::<usize>();
    let shown = || {
        ListGroup::ALL
            .iter()
            .zip(&s.by_group)
            .filter(|(_, n)| **n > 0)
    };
    let segments = shown().count();
    // Paused and Planning share a grey; Planning is lighter, as it is a ring where the list
    // draws its dot.
    let fill = |g: ListGroup| {
        group_color(theme, g, false).opacity(if g == ListGroup::Planning { 0.65 } else { 1.0 })
    };
    let strip = div()
        .h(px(10.0))
        .w_full()
        .flex()
        .flex_row()
        .rounded_full()
        .bg(wash(wash_level::HOVER))
        .children(shown().enumerate().map(|(i, (g, n))| {
            clip::pill_segment(div(), i, segments)
                .h_full()
                .w(relative(*n as f32 / total.max(1) as f32))
                .when(i + 1 < segments, |el| el.border_r_2())
                .border_color(theme.surface_card)
                .bg(fill(*g))
        }));
    let hover = wash(wash_level::HOVER);
    let cells = ListGroup::ALL.iter().zip(&s.by_group).map(|(g, n)| {
        let (g, n) = (*g, *n);
        let empty = n == 0;
        div()
            .id(SharedString::from(format!("stat-status-{}", g.name())))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_2XS))
            .px(px(layout::SPACE_SM_MD))
            .py(px(layout::SPACE_SM))
            .rounded(px(layout::RADIUS_LG))
            .cursor_pointer()
            .hover(move |st| st.bg(hover))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(StatisticsEvent::OpenList(
                    ListTab::Group(g),
                    ListFilter::None,
                ))
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_XS_SM))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(status_dot(theme, g, false))
                    .child(div().truncate().child(g.name())),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(layout::SPACE_XS_SM))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SECTION))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .font_features(tabular())
                            .text_color(if empty { theme.text_faint } else { theme.text })
                            .child(n.to_string()),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .font_features(tabular())
                            .text_color(theme.text_faint)
                            .child(percent(n, total)),
                    ),
            )
    });
    card(theme, "Status", None)
        // The cells' hover plates already pad their bottom edge.
        .pb(px(layout::SPACE_SM))
        .child(strip)
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_XS))
                // The cells' hover plates reach past the strip; their text lines up with it.
                .mx(px(-layout::SPACE_SM_MD))
                .children(cells),
        )
}

/// A column chart: one column per `(label, count, tooltip, click)`, the count over each
/// non-empty column and its label under it, an optional marker at `marker` (0.0-1.0 across).
/// Bars are drawn relative to the plot, so a `grow`ing chart fills its card's spare height.
fn column_chart(
    theme: &Theme,
    id: &str,
    columns: Vec<(String, usize, String, Option<ListFilter>)>,
    marker: Option<(f32, Hsla)>,
    grow: bool,
    cx: &Context<StatisticsPage>,
) -> Div {
    let max = columns.iter().map(|c| c.1).max().unwrap_or(0).max(1) as f32;
    let (bar, bar_hover) = (theme.accent_strong, theme.accent);
    let gap = if columns.len() > 12 { 4.0 } else { 8.0 };
    let plot = div()
        .relative()
        .map(|el| {
            if grow {
                el.flex_1().min_h(px(CHART_H))
            } else {
                el.h(px(CHART_H))
            }
        })
        .flex()
        .flex_row()
        .items_end()
        .gap(px(gap))
        // Quiet gridlines at a quarter, half and three quarters, then the baseline.
        .children([0.25_f32, 0.5, 0.75].map(|f| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(f))
                .h(px(1.0))
                .bg(wash(wash_level::SUBTLE))
        }))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(1.0))
                .bg(theme.border_strong),
        )
        .children(columns.iter().enumerate().map(|(i, (_, n, tip, open))| {
            let n = *n;
            // The tallest bar leaves room for its count above it.
            let h = n as f32 / max * 0.85;
            let column = div()
                .id(SharedString::from(format!("{id}-{i}")))
                .group(CHART_COLUMN)
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .gap(px(layout::SPACE_XS))
                .tooltip(text_tooltip(tip.clone()))
                .when(n > 0, |el| {
                    el.child(
                        div()
                            .text_size(ui_size(layout::TEXT_TINY))
                            .font_features(tabular())
                            .text_color(theme.text_muted)
                            .child(n.to_string()),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .max_w(px(48.0))
                        .h(relative(h))
                        .when(n > 0, |el| el.min_h(px(3.0)))
                        .rounded_t(px(layout::RADIUS_SM))
                        .bg(bar)
                        .group_hover(CHART_COLUMN, move |st| st.bg(bar_hover)),
                );
            match open.clone() {
                Some(filter) if n > 0 => column
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StatisticsEvent::OpenList(ListTab::All, filter.clone()))
                    }))
                    .into_any_element(),
                _ => column.into_any_element(),
            }
        }))
        .when_some(marker, |el, (at, color)| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(at.clamp(0.0, 1.0)))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(color),
            )
        });
    let labels = div()
        .flex()
        .flex_row()
        .gap(px(gap))
        .children(columns.into_iter().map(|(label, ..)| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_center()
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_features(tabular())
                .text_color(theme.text_muted)
                .child(div().truncate().child(score_text(theme, label)))
        }));
    div()
        .when(grow, |el| el.flex_1())
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_XS_SM))
        .child(plot)
        .child(labels)
}

/// A small figure in a card: muted label (with an optional swatch) over the value.
fn mini_figure(theme: &Theme, label: &str, swatch: Option<Hsla>, value: AnyElement) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(layout::SPACE_2XS))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(layout::SPACE_XS_SM))
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .when_some(swatch, |el, c| {
                    el.child(div().w(px(2.0)).h(px(10.0)).rounded_full().bg(c))
                })
                .child(SharedString::from(label.to_string())),
        )
        .child(value)
}

fn figure_value(theme: &Theme, text: String) -> Div {
    div()
        .whitespace_nowrap()
        .text_size(ui_size(layout::TEXT_TITLE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .font_features(tabular())
        .text_color(theme.text)
        .child(text)
}

/// STAT-02: the score distribution with the mean marked, beside AniList's view of the same
/// anime.
fn scores_card(
    theme: &Theme,
    format: ScoreFormat,
    s: &ListStats,
    cx: &Context<StatisticsPage>,
) -> Div {
    let meta = (s.scored > 0).then(|| meta_text(theme, format!("{} scored", s.scored)));
    let card = card(theme, "Scores", meta);
    if s.scored == 0 {
        return card.child(card_empty(theme, "No scores yet"));
    }
    let marker = theme.text_muted;
    let community = (s.community_scored > 0).then(|| format_score(format, s.community_mean));
    let delta = format_score_delta(format, s);
    let anilist = div()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(layout::SPACE_XS_SM))
        .child(figure_value(
            theme,
            community.unwrap_or_else(|| "\u{2013}".into()),
        ))
        .when_some(delta, |el, d| {
            el.child(
                div()
                    .id("stat-score-delta")
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_features(tabular())
                    .text_color(theme.text_muted)
                    .child(d)
                    .tooltip(text_tooltip("You vs AniList")),
            )
        });
    let figures = div()
        .grid()
        .grid_cols(3)
        .gap(px(layout::SPACE_MD))
        .child(mini_figure(
            theme,
            "Mean",
            Some(marker),
            figure_value(theme, format_mean_score(format, s, "\u{2013}")).into_any_element(),
        ))
        .child(mini_figure(
            theme,
            "AniList",
            None,
            anilist.into_any_element(),
        ))
        .child(mini_figure(
            theme,
            "Deviation",
            None,
            figure_value(theme, format_deviation(format, s, "\u{2013}")).into_any_element(),
        ));
    let labels = distribution_labels(format);
    let columns = (0..SCORE_BUCKETS)
        .map(|i| {
            let n = s.distribution[i] as usize;
            let share = format!("{n} ({})", percent(n, s.scored));
            let tip = match format {
                // The face is on the axis; a tooltip is plain text.
                ScoreFormat::Point3 => share,
                _ => format!("{}: {share}", labels[i]),
            };
            (labels[i].clone(), n, tip, None)
        })
        .collect();
    // Bucket i holds 10i+1..=10i+10, so a score sits at about (score - 0.5) / 100.
    let at = ((s.mean_score - 0.5) / 100.0) as f32;
    card.child(figures).child(column_chart(
        theme,
        "stat-score",
        columns,
        Some((at, marker)),
        true,
        cx,
    ))
}

/// A ranked list row: name, a bar against the top row, the count and the user's mean.
#[allow(clippy::too_many_arguments)]
fn ranked_row(
    theme: &Theme,
    id: String,
    name: String,
    count: usize,
    max: usize,
    mean: Option<String>,
    open: Option<ListFilter>,
    cx: &Context<StatisticsPage>,
) -> AnyElement {
    let row = div()
        .id(SharedString::from(id))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_MD))
        .h(px(28.0))
        .px(px(layout::SPACE_SM))
        .rounded(px(layout::RADIUS_LG))
        .child(
            div()
                .w(px(NAME_W))
                .flex_none()
                .truncate()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text)
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(24.0))
                .h(px(6.0))
                .rounded_full()
                .bg(wash(wash_level::HOVER))
                .child(
                    div()
                        .h_full()
                        .w(relative(count as f32 / max.max(1) as f32))
                        .rounded_full()
                        .bg(theme.accent_strong),
                ),
        )
        .child(
            div()
                .w(px(32.0))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_features(tabular())
                .text_color(theme.text)
                .child(count.to_string()),
        )
        .child(
            div()
                .w(px(40.0))
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(3.0))
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_features(tabular())
                .text_color(theme.text_muted)
                .when_some(mean, |el, m| {
                    el.child(icon(Icon::Star).size(px(10.0)).text_color(theme.text_faint))
                        .child(m)
                }),
        );
    match open {
        Some(filter) => {
            let hover = wash(wash_level::HOVER);
            row.cursor_pointer()
                .hover(move |st| st.bg(hover))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(StatisticsEvent::OpenList(ListTab::All, filter.clone()))
                }))
                .into_any_element()
        }
        None => row.into_any_element(),
    }
}

/// A card of ranked rows from `tallies` (at most `limit`); `name` labels a key and `open`
/// gives the list filter a click applies.
#[allow(clippy::too_many_arguments)]
fn ranked_card<K>(
    theme: &Theme,
    format: ScoreFormat,
    title: &str,
    id: &str,
    tallies: &[Tally<K>],
    limit: usize,
    name: impl Fn(&K) -> String,
    open: impl Fn(&K) -> Option<ListFilter>,
    cx: &Context<StatisticsPage>,
) -> Div {
    let meta = (tallies.len() > limit).then(|| meta_text(theme, format!("Top {limit}")));
    let card = card(theme, title, meta);
    if tallies.is_empty() {
        return card.child(card_empty(theme, "\u{2013}"));
    }
    let max = tallies[0].count;
    card.child(div().flex().flex_col().mx(px(-layout::SPACE_SM)).children(
        tallies.iter().take(limit).enumerate().map(|(i, t)| {
            ranked_row(
                theme,
                format!("{id}-{i}"),
                name(&t.key),
                t.count,
                max,
                format_score_value(format, t.mean_score()),
                open(&t.key),
                cx,
            )
        }),
    ))
}

/// Release years as columns; a column opens the list at that year.
fn years_card(theme: &Theme, s: &ListStats, cx: &Context<StatisticsPage>) -> Div {
    let cols = year_columns(&s.years, YEAR_COLS);
    let range = match (s.years.first(), s.years.last()) {
        (Some(a), Some(b)) if a.key != b.key => Some(format!("{}\u{2013}{}", a.key, b.key)),
        (Some(a), _) => Some(a.key.to_string()),
        _ => None,
    };
    let card = card(theme, "Release years", range.map(|r| meta_text(theme, r)));
    if cols.is_empty() {
        return card.child(card_empty(theme, "\u{2013}"));
    }
    let columns = cols
        .into_iter()
        .map(|(span, n)| match span {
            YearSpan::Year(y) => (
                format!("\u{2019}{:02}", y % 100),
                n,
                format!("{y}: {n}"),
                Some(ListFilter::Year(y)),
            ),
            YearSpan::Before(y) => ("Older".to_string(), n, format!("Before {y}: {n}"), None),
        })
        .collect();
    card.child(column_chart(theme, "stat-year", columns, None, false, cx))
}

/// STAT-03: local data, three figures and the way to clear them.
fn storage_card(theme: &Theme, local: Option<LocalData>, cx: &Context<StatisticsPage>) -> Div {
    let manage = btn_ghost(theme, "Manage")
        .id("stat-storage-manage")
        .on_click(cx.listener(|_, _, _, cx| cx.emit(StatisticsEvent::ManageStorage)))
        .into_any_element();
    let cell = |label: &str, size: Option<u64>, count: Option<String>| {
        mini_figure(
            theme,
            label,
            None,
            div()
                .flex()
                .flex_row()
                .items_baseline()
                .gap(px(layout::SPACE_XS_SM))
                .child(figure_value(
                    theme,
                    size.map_or_else(|| "\u{2026}".to_string(), format_bytes),
                ))
                .when_some(count, |el, c| {
                    el.child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .font_features(tabular())
                            .text_color(theme.text_faint)
                            .child(c),
                    )
                })
                .into_any_element(),
        )
    };
    card(theme, "Storage", Some(manage)).child(
        div()
            .grid()
            .grid_cols(3)
            .gap(px(layout::SPACE_LG))
            .child(cell(
                "Anime metadata",
                local.map(|l| l.metadata_bytes),
                local.map(|l| plural(l.metadata_rows, "anime", "anime")),
            ))
            .child(cell(
                "Images",
                local.map(|l| l.image_bytes),
                local.map(|l| plural(l.image_files, "file", "files")),
            ))
            .child(cell(
                "Torrents",
                local.map(|l| l.torrent_bytes),
                local.map(|l| plural(l.torrent_files, "file", "files")),
            )),
    )
}

impl StatisticsPage {
    pub fn new(state: Entity<AppState>, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let initial = {
            let s = state.read(cx);
            (s.list_version(), s.score_format())
        };
        // The totals follow the list and the score format only.
        cx.observe(&state, |this, state, cx| {
            let s = state.read(cx);
            let sig = (s.list_version(), s.score_format());
            if sig != this.seen_state {
                this.seen_state = sig;
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            scroll,
            local: None,
            busy: false,
            seen_state: initial,
            cached_stats: None,
        }
    }

    /// Measure the image cache and metadata off the UI thread.
    pub(crate) fn measure(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let services = self.state.read(cx).services.clone();
        let task = cx.background_executor().spawn(async move {
            let (image_files, image_bytes) = dir_usage(&services.dirs.images_dir());
            let meta = services
                .store
                .cache_size(CacheKind::Metadata)
                .or_log("the cache size");
            let (torrent_files, torrent_bytes) = services.torrents.cache_stats().torrent_files;
            LocalData {
                image_files,
                image_bytes,
                metadata_rows: meta.rows,
                metadata_bytes: meta.bytes,
                torrent_files: torrent_files as u64,
                torrent_bytes,
            }
        });
        cx.spawn(async move |this, cx| {
            let local = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.local = Some(local);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Everything under the page title.
    fn body(&mut self, theme: &Theme, cx: &Context<Self>) -> Div {
        let state = self.state.read(cx);
        let format = state.score_format();
        let list_version = state.list_version();
        let needs_compute = self
            .cached_stats
            .as_ref()
            .is_none_or(|(v, _)| *v != list_version);
        if needs_compute {
            let computed = ListStats::compute(state.rows.iter().map(|r| (&r.entry, &r.anime)));
            self.cached_stats = Some((list_version, computed));
        }
        let s = &self.cached_stats.as_ref().expect("cached stats").1;
        if s.anime_count == 0 {
            return div()
                .flex()
                .flex_col()
                .child(empty_state(theme, Icon::Star, "No anime yet", ""))
                .child(storage_card(theme, self.local, cx));
        }
        let genres = ranked_card(
            theme,
            format,
            "Genres",
            "stat-genre",
            &s.genres,
            GENRE_ROWS,
            String::clone,
            |g| Some(ListFilter::Genre(g.clone())),
            cx,
        );
        let formats = ranked_card(
            theme,
            format,
            "Formats",
            "stat-format",
            &s.formats,
            usize::MAX,
            |f| format_name(Some(*f)).to_string(),
            |f| Some(ListFilter::Format(*f)),
            cx,
        );
        let studios = ranked_card(
            theme,
            format,
            "Studios",
            "stat-studio",
            &s.studios,
            STUDIO_ROWS,
            String::clone,
            |_| None,
            cx,
        );
        div()
            .max_w(px(MAX_W))
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_LG))
            .child(headline(theme, format, s))
            .child(status_card(theme, s, cx))
            .child(card_columns([
                (vec![scores_card(theme, format, s, cx), formats], 0),
                (vec![genres, studios], 1),
            ]))
            .child(years_card(theme, s, cx))
            .child(storage_card(theme, self.local, cx))
    }
}

impl Render for StatisticsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = self.body(&theme, cx);
        scrolled_page(&theme, Page::Statistics.title(), &self.scroll, body)
    }
}

impl Shell {
    pub(crate) fn on_statistics_event(&mut self, ev: &StatisticsEvent, cx: &mut Context<Self>) {
        match ev {
            StatisticsEvent::OpenList(tab, filter) => {
                let filter = filter.clone();
                self.collections.update(cx, |p, cx| {
                    p.update_query(Collection::List, cx, |q| {
                        q.clear_filters();
                        match filter {
                            ListFilter::None => {}
                            ListFilter::Genre(g) => q.genres = vec![g],
                            ListFilter::Format(f) => q.format = Some(f),
                            ListFilter::Year(y) => q.year = Some(y),
                        }
                    })
                });
                let tab = *tab;
                self.state
                    .update(cx, |s, cx| s.navigate(Page::AnimeList(tab), cx));
            }
            StatisticsEvent::ManageStorage => self.open_settings_at(SettingsPage::Network, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{dir_usage, percent};

    #[test]
    fn dir_usage_counts_nested_files() {
        let dir = std::env::temp_dir().join(format!("seiton-stats-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.jpg"), [0u8; 10]).unwrap();
        std::fs::write(dir.join("sub").join("b.jpg"), [0u8; 5]).unwrap();
        assert_eq!(dir_usage(&dir), (2, 15));
        assert_eq!(dir_usage(&dir.join("missing")), (0, 0));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn percent_rounds_and_survives_empty() {
        assert_eq!(percent(8, 30), "27%");
        assert_eq!(percent(0, 0), "0%");
        assert_eq!(percent(3, 3), "100%");
    }
}
