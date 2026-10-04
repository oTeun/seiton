//! Seasons page (SEAS-02..05): every anime of one AniList season, grouped, sorted and shown
//! as poster or detail tiles. The season list is cached by the sync engine, so the page
//! renders offline from the store; F5 / the freshness pill downloads it again.

use chrono::{Local, TimeZone as _};
use gpui::{
    AppContext as _, ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_core::format::{
    airing_status_name, format_date_range, format_name, format_relative_time, format_season,
    strip_html,
};
use seiton_core::{AiringStatus, Anime, AnimeId, FuzzyDate, ListGroup, MediaFormat, Season};
use seiton_sync::Connectivity;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::tabs::tab;
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::{empty_state, section_title};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// Oldest year listed on its own in the selector, and the oldest decade.
const FIRST_YEAR: u16 = 2010;
const FIRST_DECADE: u16 = 1960;
const TILE_W: f32 = 156.0;
const TILE_GAP_X: f32 = 24.0;
const TILE_GAP_Y: f32 = 32.0;
const DETAIL_W: f32 = 420.0;
const DETAIL_POSTER_W: f32 = 84.0;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// ---- options (SEAS-03) --------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupBy {
    AiringStatus,
    ListStatus,
    Type,
}

impl GroupBy {
    pub const ALL: [GroupBy; 3] = [GroupBy::AiringStatus, GroupBy::ListStatus, GroupBy::Type];

    pub fn id(self) -> &'static str {
        match self {
            GroupBy::AiringStatus => "airing_status",
            GroupBy::ListStatus => "list_status",
            GroupBy::Type => "type",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GroupBy::AiringStatus => "Airing status",
            GroupBy::ListStatus => "List status",
            GroupBy::Type => "Type",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|g| g.id() == id)
            .unwrap_or(GroupBy::Type)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    AiringDate,
    Episodes,
    Popularity,
    Score,
    Title,
}

impl SortBy {
    pub const ALL: [SortBy; 5] = [
        SortBy::AiringDate,
        SortBy::Episodes,
        SortBy::Popularity,
        SortBy::Score,
        SortBy::Title,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SortBy::AiringDate => "airing_date",
            SortBy::Episodes => "episodes",
            SortBy::Popularity => "popularity",
            SortBy::Score => "score",
            SortBy::Title => "title",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortBy::AiringDate => "Airing date",
            SortBy::Episodes => "Episodes",
            SortBy::Popularity => "Popularity",
            SortBy::Score => "Score",
            SortBy::Title => "Title",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or(SortBy::Popularity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeasonView {
    Images,
    Details,
}

impl SeasonView {
    pub fn id(self) -> &'static str {
        match self {
            SeasonView::Images => "images",
            SeasonView::Details => "details",
        }
    }

    pub fn from_id(id: &str) -> Self {
        if id == "details" {
            SeasonView::Details
        } else {
            SeasonView::Images
        }
    }
}

// ---- pure grouping / sorting / filtering ----------------------------------------------------

/// One anime as the page shows it.
#[derive(Clone, Debug)]
pub struct SeasonItem {
    pub anime: Anime,
    pub title: SharedString,
    /// List group when the anime is on the list.
    pub list: Option<ListGroup>,
}

const AIRING_ORDER: [AiringStatus; 5] = [
    AiringStatus::Releasing,
    AiringStatus::Finished,
    AiringStatus::NotYetReleased,
    AiringStatus::Hiatus,
    AiringStatus::Cancelled,
];
const FORMAT_ORDER: [MediaFormat; 7] = [
    MediaFormat::Tv,
    MediaFormat::TvShort,
    MediaFormat::Movie,
    MediaFormat::Special,
    MediaFormat::Ova,
    MediaFormat::Ona,
    MediaFormat::Music,
];

/// Group order and label of an item.
fn group_of(item: &SeasonItem, by: GroupBy, today_jst: &FuzzyDate) -> (usize, &'static str) {
    match by {
        GroupBy::AiringStatus => {
            let s = item.anime.airing_status(today_jst);
            let i = AIRING_ORDER.iter().position(|x| *x == s).unwrap_or(0);
            (i, airing_status_name(Some(s)))
        }
        GroupBy::ListStatus => match item.list {
            Some(g) => (g as usize, g.name()),
            None => (ListGroup::ALL.len(), "Not in list"),
        },
        GroupBy::Type => match item.anime.format {
            Some(f) => (
                FORMAT_ORDER
                    .iter()
                    .position(|x| *x == f)
                    .unwrap_or(FORMAT_ORDER.len()),
                format_name(Some(f)),
            ),
            None => (FORMAT_ORDER.len(), format_name(None)),
        },
    }
}

/// Split items into labelled groups in a fixed order; empty groups are left out. Items keep
/// their order inside a group.
pub fn group_items(
    items: Vec<SeasonItem>,
    by: GroupBy,
    today_jst: &FuzzyDate,
) -> Vec<(&'static str, Vec<SeasonItem>)> {
    let mut groups: Vec<(usize, &'static str, Vec<SeasonItem>)> = Vec::new();
    for item in items {
        let (order, label) = group_of(&item, by, today_jst);
        match groups.iter_mut().find(|g| g.0 == order) {
            Some(g) => g.2.push(item),
            None => groups.push((order, label, vec![item])),
        }
    }
    groups.sort_by_key(|g| g.0);
    groups.into_iter().map(|(_, l, v)| (l, v)).collect()
}

fn score_of(a: &Anime) -> u8 {
    a.average_score.or(a.mean_score).unwrap_or(0)
}

/// Sort in place: airing date ascending (unknown last), episodes / popularity / score
/// descending, title ascending; ties fall back to the title.
pub fn sort_items(items: &mut [SeasonItem], by: SortBy) {
    items.sort_by_cached_key(|i| i.title.to_lowercase());
    match by {
        SortBy::AiringDate => items.sort_by_key(|i| i.anime.start_date),
        SortBy::Episodes => {
            items.sort_by_key(|i| std::cmp::Reverse(i.anime.total_episodes().unwrap_or(0)))
        }
        SortBy::Popularity => {
            items.sort_by_key(|i| std::cmp::Reverse(i.anime.popularity.unwrap_or(0)))
        }
        SortBy::Score => items.sort_by_key(|i| std::cmp::Reverse(score_of(&i.anime))),
        SortBy::Title => {}
    }
}

/// Text filter (SEAS-04): `needle` (lowercase) in the shown title or any AniList title.
pub fn matches_filter(item: &SeasonItem, needle: &str) -> bool {
    needle.is_empty()
        || item.title.to_lowercase().contains(needle)
        || item
            .anime
            .all_titles()
            .any(|t| t.to_lowercase().contains(needle))
}

/// "TV · 12 eps · Airing".
fn summary(a: &Anime, today_jst: &FuzzyDate) -> String {
    format!(
        "{} · {} · {}",
        format_name(a.format),
        episodes_label(a),
        airing_status_name(Some(a.airing_status(today_jst)))
    )
}

/// "12 eps", "1 ep" or "? eps".
fn episodes_label(a: &Anime) -> String {
    match a.total_episodes() {
        Some(1) => "1 ep".to_string(),
        Some(n) => format!("{n} eps"),
        None => "? eps".to_string(),
    }
}

/// "412k", "1.2M" or the plain number below a thousand.
fn compact_count(n: u32) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", (n + 500) / 1_000),
        _ => format!("{:.1}M", f64::from(n) / 1_000_000.0),
    }
}

/// Months a season covers: "Sep – Nov 2023", or "Dec 2023 – Feb 2024" across a new year.
fn month_span(season: &Season) -> Option<String> {
    let (from, to) = season.date_range()?;
    let month = |d: &FuzzyDate| MONTHS.get(usize::from(d.month).checked_sub(1)?).copied();
    let (a, b) = (month(&from)?, month(&to)?);
    Some(if from.year == to.year {
        format!("{a} \u{2013} {b} {}", to.year)
    } else {
        format!("{a} {} \u{2013} {b} {}", from.year, to.year)
    })
}

// ---- page state ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SeasonsState {
    /// Season shown; resolved from the session (or today) on first open.
    pub season: Option<Season>,
    pub anime: Vec<Anime>,
    /// Season `anime` belongs to.
    pub loaded: Option<Season>,
    pub fetched_at: Option<i64>,
    pub busy: bool,
    pub error: Option<String>,
    /// Decade expanded in the season selector.
    pub decade_open: Option<u16>,
    generation: u64,
}

impl SeasonsState {
    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        self.anime.iter().find(|a| a.id == id).cloned()
    }
}

fn current_season() -> Season {
    Season::from_date(&AppState::today())
}

const SEASON_LABELS: [&str; 4] = ["Winter", "Spring", "Summer", "Fall"];

impl Shell {
    fn shown_season(&mut self, cx: &mut Context<Self>) -> Season {
        if let Some(s) = self.pages.seasons.season {
            return s;
        }
        let s = Season::from_key(&self.state.read(cx).session.seasons.season)
            .unwrap_or_else(current_season);
        self.pages.seasons.season = Some(s);
        s
    }

    /// Show `season`, remember it (SEAS-03) and load it.
    pub(crate) fn set_season(&mut self, season: Season, cx: &mut Context<Self>) {
        self.pages.seasons.season = Some(season);
        self.select_open = None;
        self.state.update(cx, |s, _| {
            s.session.seasons.season = season.to_key().unwrap_or_default();
            s.save_session();
        });
        self.load_season(false, cx);
    }

    /// Render the cached season at once, then refresh it when stale (or `force`, F5).
    pub(crate) fn load_season(&mut self, force: bool, cx: &mut Context<Self>) {
        let season = self.shown_season(cx);
        let st = &mut self.pages.seasons;
        st.busy = true;
        st.error = None;
        st.generation += 1;
        let generation = st.generation;
        if st.loaded != Some(season) {
            st.anime.clear();
            st.fetched_at = None;
        }
        let sync = self.state.read(cx).services.sync.clone();
        let sync2 = sync.clone();
        let cached = gpui_tokio::Tokio::spawn(cx, async move { sync.season_cached(season) });
        let fresh =
            gpui_tokio::Tokio::spawn(cx, async move { sync2.refresh_season(season, force).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(out)) = cached.await {
                let _ = this.update(cx, |this, cx| {
                    let st = &mut this.pages.seasons;
                    if st.generation == generation
                        && !(out.anime.is_empty() && st.loaded == Some(season))
                    {
                        st.anime = out.anime;
                        st.fetched_at = out.fetched_at;
                        st.loaded = Some(season);
                        cx.notify();
                    }
                });
            }
            let result = fresh.await;
            let _ = this.update(cx, |this, cx| {
                let st = &mut this.pages.seasons;
                if st.generation != generation {
                    return;
                }
                st.busy = false;
                match result {
                    Ok(Ok(out)) => {
                        st.anime = out.anime;
                        st.fetched_at = out.fetched_at;
                        st.loaded = Some(season);
                    }
                    Ok(Err(e)) => st.error = Some(e.to_string()),
                    Err(e) => st.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_group(&mut self, g: GroupBy, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.session.seasons.group_by = g.id().into();
            s.save_session();
            cx.notify();
        });
    }

    fn pick_sort(&mut self, v: SortBy, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.session.seasons.sort_by = v.id().into();
            s.save_session();
            cx.notify();
        });
    }

    fn pick_view(&mut self, v: SeasonView, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.session.seasons.view = v.id().into();
            s.save_session();
            cx.notify();
        });
    }

    /// A labelled select whose options call `pick`.
    #[allow(clippy::too_many_arguments)] // one select = caption + trigger + options + setter
    fn season_option_select<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        caption: &'static str,
        options: Vec<(T, &'static str)>,
        current: T,
        pick: fn(&mut Shell, T, &mut Context<Shell>),
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        let label = options
            .iter()
            .find(|(v, _)| *v == current)
            .map_or("", |(_, l)| *l);
        let mut wrapper = div().relative().w(px(140.0)).child(
            select_trigger(theme, label, open)
                .id(ElementId::from(SharedString::from(format!(
                    "{key}-trigger"
                ))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_open = if this.select_open == Some(key) {
                        None
                    } else {
                        Some(key)
                    };
                    cx.notify();
                })),
        );
        if open {
            let mut card = popover_card(theme).w(px(160.0));
            for (i, (v, l)) in options.into_iter().enumerate() {
                card = card.child(
                    select_row(theme, l, v == current)
                        .id(ElementId::from(SharedString::from(format!("{key}-{i}"))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            pick(this, v, cx);
                            cx.notify();
                        })),
                );
            }
            wrapper = wrapper.child(float((key, 0usize), card, 34.0, Shell::dismiss_select(cx)));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(caption),
            )
            .child(wrapper)
    }

    /// One season chip of the year strip (SEAS-02): solid when shown, a dot on the current one.
    fn season_chip(
        theme: &Theme,
        label: &'static str,
        active: bool,
        now: bool,
        id: ElementId,
    ) -> gpui::Stateful<Div> {
        let text = theme.text;
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(3.0))
            .rounded_full()
            .cursor_pointer()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(if active {
                theme.on_solid
            } else {
                theme.text_muted
            })
            .when(active, |el| el.bg(theme.solid))
            .when(!active, |el| {
                el.hover(move |s| s.bg(wash(0.06)).text_color(text))
            })
            .child(label)
            .when(now, |el| {
                el.child(div().size(px(5.0)).rounded_full().bg(theme.accent))
            })
    }

    /// One row of a year with its season chips (selector popover).
    fn year_chips(
        &mut self,
        theme: &Theme,
        year: u16,
        seasons: Vec<Season>,
        shown: Season,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .child(
                div()
                    .w(px(44.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(year.to_string()),
            );
        for s in seasons {
            let label = s.name.map_or("", |n| SEASON_LABELS[n as usize]);
            row = row.child(
                tab(theme, label, s == shown)
                    .id(ElementId::from(SharedString::from(format!(
                        "season-pick-{}",
                        s.to_key().unwrap_or_default()
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_season(s, cx))),
            );
        }
        row
    }

    /// SEAS-02: the season name as the page title; clicking it opens the selector (latest
    /// seasons, per-year rows back to 2010, then decades).
    fn season_selector(&mut self, theme: &Theme, shown: Season, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "seasons-season";
        let open = self.select_open == Some(KEY);
        let hover = wash(0.06);
        let mut wrapper = div().relative().child(
            div()
                .id("season-trigger")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .when(open, |el| el.bg(hover))
                .hover(move |s| s.bg(hover))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_PAGE_TITLE + 8.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format_season(&shown, "Season")),
                )
                .child(
                    icon(Icon::ChevronDown)
                        .size(px(14.0))
                        .text_color(theme.text_faint),
                )
                .tooltip(text_tooltip("Pick a season"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select_open = if this.select_open == Some(KEY) {
                        None
                    } else {
                        Some(KEY)
                    };
                    cx.notify();
                })),
        );
        if open {
            let sel = Season::selector(current_season(), FIRST_YEAR, FIRST_DECADE);
            let mut list = div().flex().flex_col().gap(px(2.0));
            list = list.child(menu_heading(theme, "Latest"));
            for (i, s) in sel.latest.iter().copied().enumerate() {
                list = list.child(
                    select_row(theme, format_season(&s, ""), s == shown)
                        .id(("season-latest", i))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_season(s, cx))),
                );
            }
            list = list.child(menu_heading(theme, "By year"));
            for (year, seasons) in sel.years {
                list = list.child(self.year_chips(theme, year, seasons, shown, cx));
            }
            list = list.child(menu_heading(theme, "Older"));
            let open_decade = self.pages.seasons.decade_open;
            for (decade, years) in sel.decades {
                let expanded = open_decade == Some(decade);
                list = list.child(
                    menu_row(theme, false)
                        .id(("season-decade", decade as usize))
                        .justify_between()
                        .child(format!("{decade}s"))
                        .child(
                            icon(if expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            })
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let d = &mut this.pages.seasons.decade_open;
                            *d = if *d == Some(decade) {
                                None
                            } else {
                                Some(decade)
                            };
                            cx.notify();
                        })),
                );
                if expanded {
                    for year in years {
                        let seasons = [
                            seiton_core::SeasonName::Winter,
                            seiton_core::SeasonName::Spring,
                            seiton_core::SeasonName::Summer,
                            seiton_core::SeasonName::Fall,
                        ]
                        .map(|n| Season::new(n, year))
                        .to_vec();
                        list = list.child(self.year_chips(theme, year, seasons, shown, cx));
                    }
                }
            }
            let card = popover_card(theme).w(px(340.0)).child(
                div()
                    .id("season-menu-scroll")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .child(list),
            );
            wrapper = wrapper.child(float("season-menu", card, 44.0, Shell::dismiss_select(cx)));
        }
        wrapper
    }

    /// Season name, previous / next, month span and the freshness pill, then the year strip
    /// and a one-line summary.
    fn season_header(
        &mut self,
        theme: &Theme,
        shown: Season,
        summary: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let now = AppState::now();
        let current = current_season();
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let st = &self.pages.seasons;
        let (busy, fetched_at, failed) = (st.busy, st.fetched_at, st.error.is_some());

        let title_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .child(
                icon_button(theme, Icon::ChevronLeft, true)
                    .id("season-prev")
                    .tooltip(text_tooltip("Previous season"))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_season(shown.prev(), cx))),
            )
            .child(self.season_selector(theme, shown, cx))
            .child(
                icon_button(theme, Icon::ChevronRight, true)
                    .id("season-next")
                    .tooltip(text_tooltip("Next season"))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_season(shown.next(), cx))),
            )
            .when_some(month_span(&shown), |el, span| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(span),
                )
            })
            .child(div().flex_1())
            .child(self.freshness_pill(theme, offline, busy, fetched_at, failed, now, cx));

        // The four seasons of the shown year, one click apart.
        let mut years = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .mr(px(6.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(shown.year.to_string()),
            );
        for name in [
            seiton_core::SeasonName::Winter,
            seiton_core::SeasonName::Spring,
            seiton_core::SeasonName::Summer,
            seiton_core::SeasonName::Fall,
        ] {
            let s = Season::new(name, shown.year);
            years = years.child(
                Self::season_chip(
                    theme,
                    SEASON_LABELS[name as usize],
                    s == shown,
                    s == current,
                    ElementId::from(SharedString::from(format!(
                        "season-year-{}",
                        s.to_key().unwrap_or_default()
                    ))),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_season(s, cx))),
            );
        }
        if shown != current {
            years = years
                .child(
                    div()
                        .mx(px(6.0))
                        .w(px(1.0))
                        .h(px(16.0))
                        .bg(theme.border_strong),
                )
                .child(
                    Self::season_chip(theme, "This season", false, false, "season-current".into())
                        .on_click(cx.listener(move |this, _, _, cx| this.set_season(current, cx))),
                );
        }

        let mut header = div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(title_row)
            .child(years);
        if let Some(summary) = summary {
            header = header.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .child(summary),
            );
        }
        // Only a failed download while online is a warning; offline is the grey pill.
        if let Some(e) = &self.pages.seasons.error {
            header = header.child(
                notice_chip(
                    theme,
                    true,
                    format!(
                        "Couldn't download {}: {e}",
                        format_season(&shown, "this season")
                    ),
                )
                .child(
                    btn_ghost(theme, "Try again")
                        .id("season-retry")
                        .on_click(cx.listener(|this, _, _, cx| this.load_season(true, cx))),
                ),
            );
        }
        header
    }

    /// "Updated from AniList 2 hours ago"; grey "Offline · saved ..." without a network,
    /// a spinner while downloading. Clicking refreshes (F5).
    #[allow(clippy::too_many_arguments)] // the pill reads four bits of page state
    fn freshness_pill(
        &mut self,
        theme: &Theme,
        offline: bool,
        busy: bool,
        fetched_at: Option<i64>,
        failed: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let when = fetched_at.map(|f| format_relative_time(f, now, "earlier"));
        let (glyph, label) = match (offline, busy, &when) {
            (true, _, Some(w)) => (Icon::Offline, format!("Offline · saved {w}")),
            (true, _, None) => (Icon::Offline, "Offline · not downloaded".to_string()),
            (false, true, None) => (Icon::Spinner, "Downloading from AniList".to_string()),
            (false, true, Some(_)) => (Icon::Spinner, "Updating from AniList".to_string()),
            (false, false, Some(w)) if failed => (Icon::Sync, format!("Saved {w}")),
            (false, false, Some(w)) => (Icon::Sync, format!("Updated from AniList {w}")),
            (false, false, None) => (Icon::Sync, "Not downloaded yet".to_string()),
        };
        let (text, strong) = (theme.text, theme.border_strong);
        let glyph_el = if glyph == Icon::Spinner {
            spinner("season-refresh-spin", 13.0, theme.text_muted).into_any_element()
        } else {
            icon(glyph)
                .size(px(13.0))
                .text_color(theme.text_faint)
                .into_any_element()
        };
        div()
            .id("season-refresh")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pl(px(7.0))
            .pr(px(9.0))
            .py(px(4.0))
            .rounded_full()
            .bg(ink(0.05))
            .border_1()
            .border_color(theme.border)
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(glyph_el)
            .child(label)
            .when(!offline, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.text_color(text).border_color(strong))
                    .tooltip(text_tooltip("Download this season again (F5)"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_season(true, cx)))
            })
    }

    /// A segmented switch: a quiet track holding [`seg_button`]s.
    fn seg_track(theme: &Theme) -> Div {
        div()
            .flex()
            .flex_row()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(ink(0.04))
            .border_1()
            .border_color(theme.border)
    }

    fn seg_button(
        theme: &Theme,
        id: &'static str,
        glyph: Option<Icon>,
        label: &'static str,
        active: bool,
    ) -> gpui::Stateful<Div> {
        let text = theme.text;
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(ui_size(layout::TEXT_BODY))
            .text_color(if active { theme.text } else { theme.text_muted })
            .when(active, |el| el.bg(theme.selected_bg()))
            .when(!active, |el| el.hover(move |s| s.text_color(text)))
            .when_some(glyph, |el, g| el.child(icon(g).size(px(14.0))))
            .child(label)
    }

    /// SEAS-03 options in one row: group switch, sort menu, the active filter, view switch.
    fn season_toolbar(
        &mut self,
        theme: &Theme,
        group_by: GroupBy,
        sort_by: SortBy,
        view: SeasonView,
        filter: Option<(SharedString, usize, usize)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut groups = Self::seg_track(theme);
        for g in GroupBy::ALL {
            let (id, label) = match g {
                GroupBy::Type => ("season-group-type", "Type"),
                GroupBy::AiringStatus => ("season-group-airing", "Airing"),
                GroupBy::ListStatus => ("season-group-list", "My list"),
            };
            groups = groups.child(
                Self::seg_button(theme, id, None, label, g == group_by)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_group(g, cx))),
            );
        }
        let caption = |label: &'static str| {
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(label)
        };
        let mut bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(14.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(caption("Group"))
                    .child(groups),
            )
            .child(self.season_option_select(
                theme,
                "seasons-sort",
                "Sort",
                SortBy::ALL.iter().map(|s| (*s, s.label())).collect(),
                sort_by,
                |this, v, cx| this.pick_sort(v, cx),
                cx,
            ));
        // SEAS-04: the titlebar filter shows here as a chip with its match count.
        if let Some((text, shown, total)) = filter {
            bar =
                bar.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(theme.accent_wash)
                        .border_1()
                        .border_color(theme.accent.opacity(0.45))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .child(format!("\u{201c}{text}\u{201d}"))
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .child(format!("{shown} of {total}")),
                        )
                        .child(
                            div()
                                .id("season-filter-clear")
                                .size(px(18.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(theme.text_muted)
                                .hover(|s| s.bg(wash(0.10)))
                                .tooltip(text_tooltip("Clear filter"))
                                .child(icon(Icon::Close).size(px(11.0)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_search_box(window, cx)
                                })),
                        ),
                );
        }
        bar.child(div().flex_1()).child(
            Self::seg_track(theme)
                .child(
                    Self::seg_button(
                        theme,
                        "season-view-images",
                        Some(Icon::Grid),
                        "Posters",
                        view == SeasonView::Images,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.pick_view(SeasonView::Images, cx))),
                )
                .child(
                    Self::seg_button(
                        theme,
                        "season-view-details",
                        Some(Icon::List),
                        "Details",
                        view == SeasonView::Details,
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.pick_view(SeasonView::Details, cx)),
                    ),
                ),
        )
    }

    fn tile_events(
        el: gpui::Stateful<Div>,
        id: AnimeId,
        url: String,
        card: SeasonHoverCard,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        el.cursor_pointer()
            .tooltip(move |_, cx| cx.new(|_| card.clone()).into())
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.select(id, cx);
                if ev.click_count() >= 1 {
                    this.open_details(id, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_menu(
                        ContextMenu {
                            anime: id,
                            position: ev.position,
                        },
                        cx,
                    )
                }),
            )
            // SEAS-04: middle click opens the AniList page.
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |_, _, _, cx| cx.open_url(&url)),
            )
    }

    fn image_tile(
        &mut self,
        theme: &Theme,
        item: &SeasonItem,
        today: &FuzzyDate,
        now: i64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let a = &item.anime;
        let id = a.id;
        let source = self.poster_of(a, cx);
        let selected = self.selected == Some(id);
        let mut art = div()
            .relative()
            .flex_none()
            .child(poster(
                theme,
                ElementId::from(SharedString::from(format!("season-poster-{}", id.0))),
                source,
                TILE_W,
            ))
            .when(selected, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(9.0))
                        .border_2()
                        .border_color(theme.accent),
                )
            });
        match item.list {
            // The list status rides on the cover.
            Some(g) => {
                art = art.child(
                    div()
                        .absolute()
                        .top(px(7.0))
                        .left(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .pl(px(6.0))
                        .pr(px(7.0))
                        .py(px(2.0))
                        .rounded_full()
                        // Sits on cover art, so the plate is dark in both themes.
                        .bg(gpui::hsla(0.0, 0.0, 0.0, 0.55))
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(gpui::white())
                        .child(status_dot(theme, g, gpui::white()))
                        .child(g.name()),
                )
            }
            // Not on the list: a quick add that opens the menu's "Add to list" rows.
            None => {
                art = art.child(
                    div()
                        .id(ElementId::from(SharedString::from(format!(
                            "season-add-{}",
                            id.0
                        ))))
                        .absolute()
                        .bottom(px(7.0))
                        .right(px(7.0))
                        .size(px(26.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.solid)
                        .text_color(theme.on_solid)
                        .opacity(0.0)
                        .group_hover("season-tile", |s| s.opacity(1.0))
                        .cursor_pointer()
                        .child(icon(Icon::Plus).size(px(13.0)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.open_menu(
                                    ContextMenu {
                                        anime: id,
                                        position: ev.position,
                                    },
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                )
            }
        }
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "season-{}",
                id.0
            ))))
            .group("season-tile")
            .w(px(TILE_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .px(px(2.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .line_height(ui_size(17.0))
                            .max_h(ui_size(34.0))
                            .overflow_hidden()
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .truncate()
                            .child(tile_caption(a, now)),
                    ),
            );
        Self::tile_events(el, id, a.url(), hover_card(item, today, now), cx).into_any_element()
    }

    fn detail_tile(
        &mut self,
        theme: &Theme,
        item: &SeasonItem,
        today: &FuzzyDate,
        now: i64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let a = &item.anime;
        let id = a.id;
        let source = self.poster_of(a, cx);
        let selected = self.selected == Some(id);
        let mut synopsis = strip_html(&a.description);
        if synopsis.len() > 300 {
            let cut = (0..=300)
                .rev()
                .find(|i| synopsis.is_char_boundary(*i))
                .unwrap_or(0);
            synopsis.truncate(cut);
            synopsis.push('…');
        }
        let meta = [
            format_name(a.format).to_string(),
            episodes_label(a),
            next_episode(a, now)
                .unwrap_or_else(|| airing_status_name(Some(a.airing_status(today))).to_string()),
        ];
        let mut foot = a.genres.join(", ");
        if let Some(studio) = a.studios.first() {
            if !foot.is_empty() {
                foot.push_str(" · ");
            }
            foot.push_str(studio);
        }
        let score = score_of(a);
        let mut top = div()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .line_height(ui_size(17.0))
                    .max_h(ui_size(34.0))
                    .overflow_hidden()
                    .child(item.title.clone()),
            );
        if score > 0 {
            let mut s = format!("{score}%");
            if let Some(p) = a.popularity.filter(|p| *p > 0) {
                s.push_str(&format!(" · {}", compact_count(p)));
            }
            top = top.child(
                div()
                    .flex_none()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(s),
            );
        }
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(top)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(meta.join(" · ")),
            );
        if !synopsis.is_empty() {
            body = body.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .line_height(ui_size(18.0))
                    .max_h(ui_size(36.0))
                    .overflow_hidden()
                    .text_color(theme.text_faint)
                    .child(synopsis),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(foot),
                )
                .when_some(item.list, |el, g| {
                    el.child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .pl(px(7.0))
                            .pr(px(8.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(ink(0.04))
                            .border_1()
                            .border_color(theme.border_strong)
                            .text_size(ui_size(layout::TEXT_TINY))
                            .child(status_dot(theme, g, theme.text_muted))
                            .child(g.name()),
                    )
                }),
        );
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "season-d-{}",
                id.0
            ))))
            .w(px(DETAIL_W))
            .flex_none()
            .flex()
            .flex_row()
            .gap(px(18.0))
            .p(px(14.0))
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(if selected {
                theme.accent.opacity(0.45)
            } else {
                theme.border
            })
            .bg(if selected {
                theme.accent_wash
            } else {
                theme.surface_card
            })
            .when(!selected, |el| {
                el.hover(|s| s.border_color(theme.border_strong))
            })
            .child(poster(
                theme,
                ElementId::from(SharedString::from(format!("season-dp-{}", id.0))),
                source,
                DETAIL_POSTER_W,
            ))
            .child(body);
        Self::tile_events(el, id, a.url(), hover_card(item, today, now), cx).into_any_element()
    }

    /// First download: grey poster shapes where the tiles will be (SEAS-04).
    fn season_skeleton(theme: &Theme) -> Div {
        let bar = |w: f32| div().w(px(w)).h(px(10.0)).rounded(px(4.0)).bg(ink(0.05));
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(TILE_GAP_X))
            .gap_y(px(TILE_GAP_Y))
            .children((0..12).map(|_| {
                div()
                    .w(px(TILE_W))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(TILE_W))
                            .h(px(TILE_W * 1.5))
                            .rounded(px(9.0))
                            .bg(ink(0.05))
                            .border_1()
                            .border_color(theme.border),
                    )
                    .child(bar(TILE_W * 0.85))
                    .child(bar(TILE_W * 0.55))
            }))
    }

    pub(crate) fn seasons_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let shown = self.shown_season(cx);
        let (group_by, sort_by, view) = {
            let s = &self.state.read(cx).session.seasons;
            (
                GroupBy::from_id(&s.group_by),
                SortBy::from_id(&s.sort_by),
                SeasonView::from_id(&s.view),
            )
        };
        let now = AppState::now();
        let today = seiton_core::jst_today(now);
        let season_label = format_season(&shown, "this season");

        let st = &self.pages.seasons;
        let state = self.state.read(cx);
        let offline = state.connectivity == Connectivity::Offline;
        let (busy, fetched, failed) = (st.busy, st.fetched_at.is_some(), st.error.is_some());
        let total = st.anime.len();
        let on_list = st
            .anime
            .iter()
            .filter(|a| state.row(a.id).is_some())
            .count();
        let filter = self.filter.clone();
        let mut items: Vec<SeasonItem> = st
            .anime
            .iter()
            .map(|a| SeasonItem {
                title: state
                    .row(a.id)
                    .map_or_else(|| state.title_of(a), |r| r.title.clone()),
                list: state.row(a.id).map(|r| r.entry.status.group()),
                anime: a.clone(),
            })
            .filter(|i| matches_filter(i, &filter))
            .collect();
        sort_items(&mut items, sort_by);

        let summary = (total > 0).then(|| format!("{total} anime · {on_list} on your list"));
        let header = self.season_header(theme, shown, summary, cx);
        let filter_chip: Option<(SharedString, usize, usize)> = (!filter.is_empty() && total > 0)
            .then(|| (filter.trim().to_string().into(), items.len(), total));
        let toolbar = self.season_toolbar(theme, group_by, sort_by, view, filter_chip, cx);
        let body = div()
            .px(px(16.0))
            .pt(px(12.0))
            .pb(px(24.0))
            .flex()
            .flex_col()
            .gap(px(24.0))
            .child(header)
            .child(toolbar);

        // SEAS-04 loading and empty states.
        if total == 0 {
            if busy && !offline {
                return body.child(Self::season_skeleton(theme));
            }
            let (glyph, title, hint) = if offline && !fetched {
                (
                    Icon::Offline,
                    format!("{season_label} isn't saved yet"),
                    "Seiton saves a season the first time it downloads it. Refresh (F5) once you're back online.".to_string(),
                )
            } else if failed {
                (
                    Icon::Warning,
                    format!("{season_label} couldn't be downloaded"),
                    "Try again in a moment.".to_string(),
                )
            } else {
                (
                    Icon::Grid,
                    "No anime announced yet".to_string(),
                    format!("AniList lists nothing for {season_label} so far."),
                )
            };
            return body.child(empty_state(theme, glyph, &title, &hint));
        }
        if items.is_empty() {
            return body.child(
                empty_state(
                    theme,
                    Icon::Search,
                    &format!(
                        "Nothing in {season_label} matches \u{201c}{}\u{201d}",
                        filter.trim()
                    ),
                    "The filter checks every AniList title, including Japanese and English names.",
                )
                .child(
                    btn_ghost(theme, "Clear filter")
                        .id("season-empty-clear")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.clear_search_box(window, cx)),
                        ),
                ),
            );
        }

        let mut groups = div().flex().flex_col().gap(px(40.0));
        for (label, group) in group_items(items, group_by, &today) {
            let tiles: Vec<gpui::AnyElement> = group
                .iter()
                .map(|item| match view {
                    SeasonView::Images => self.image_tile(theme, item, &today, now, cx),
                    SeasonView::Details => self.detail_tile(theme, item, &today, now, cx),
                })
                .collect();
            let (gap_x, gap_y) = match view {
                SeasonView::Images => (TILE_GAP_X, TILE_GAP_Y),
                SeasonView::Details => (20.0, 16.0),
            };
            groups = groups.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(section_title(theme, label))
                            .child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child(group.len().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_x(px(gap_x))
                            .gap_y(px(gap_y))
                            .children(tiles),
                    ),
            );
        }
        body.child(groups)
    }
}

/// Dot for a list status; Planning is a ring in `ring` colour.
fn status_dot(theme: &Theme, group: ListGroup, ring: gpui::Hsla) -> Div {
    let dot = div().flex_none().size(px(7.0)).rounded_full();
    match group {
        ListGroup::Watching => dot.bg(theme.accent),
        ListGroup::Completed => dot.bg(theme.success),
        ListGroup::Paused => dot.bg(theme.text_muted),
        ListGroup::Dropped => dot.bg(theme.danger),
        ListGroup::Planning => dot.border_1().border_color(ring),
    }
}

/// "Ep 10 · Fri" for the next episode in local time, when it is still ahead.
fn next_episode(a: &Anime, now: i64) -> Option<String> {
    let next = a.next_airing.filter(|n| n.airing_at > now)?;
    let day = Local
        .timestamp_opt(next.airing_at, 0)
        .single()
        .map(|d| d.format("%a").to_string())?;
    Some(format!("Ep {} · {day}", next.episode))
}

/// Caption under a poster: format, then the next episode or the episode count.
fn tile_caption(a: &Anime, now: i64) -> String {
    let second = next_episode(a, now).unwrap_or_else(|| episodes_label(a));
    format!("{} · {second}", format_name(a.format))
}

/// Hover card of a tile (SEAS-04): the old tooltip's facts as labelled rows.
fn hover_card(item: &SeasonItem, today: &FuzzyDate, now: i64) -> SeasonHoverCard {
    let a = &item.anime;
    let mut rows = vec![
        ("Format", summary(a, today)),
        (
            "Aired",
            format_date_range(&a.start_date, &a.end_date, "Dates unknown"),
        ),
    ];
    if let Some(next) = next_episode(a, now) {
        rows.push(("Next", next));
    }
    let mut score = Vec::new();
    if let Some(s) = a.average_score.or(a.mean_score).filter(|s| *s > 0) {
        score.push(format!("{s}%"));
    }
    if let Some(p) = a.popularity.filter(|p| *p > 0) {
        score.push(format!("{} users", compact_count(p)));
    }
    if !score.is_empty() {
        rows.push(("Score", score.join(" · ")));
    }
    if !a.studios.is_empty() {
        rows.push(("Studio", a.studios.join(", ")));
    }
    if !a.genres.is_empty() {
        rows.push(("Genres", a.genres.join(", ")));
    }
    rows.push((
        "My list",
        item.list
            .map_or_else(|| "Not on your list".to_string(), |g| g.name().to_string()),
    ));
    let alt = [
        &a.titles.romaji,
        &a.titles.english,
        &a.titles.user_preferred,
    ]
    .into_iter()
    .find(|t| !t.is_empty() && t.as_str() != &*item.title)
    .cloned();
    SeasonHoverCard {
        title: item.title.clone(),
        alt: alt.map(SharedString::from),
        rows: rows
            .into_iter()
            .map(|(k, v)| (k, SharedString::from(v)))
            .collect(),
    }
}

/// Frosted hover card for a season tile.
#[derive(Clone)]
pub struct SeasonHoverCard {
    title: SharedString,
    alt: Option<SharedString>,
    rows: Vec<(&'static str, SharedString)>,
}

impl Render for SeasonHoverCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        let mut rows = div().flex().flex_col().gap(px(3.0));
        for (k, v) in &self.rows {
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_color(theme.text_faint)
                            .child(*k),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text)
                            .child(v.clone()),
                    ),
            );
        }
        let card = div()
            .w(px(280.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.float_bg())
            .when(!theme.is_frost(), |el| el.shadow_lg())
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(self.title.clone()),
            )
            .when_some(self.alt.clone(), |el, alt| {
                el.child(div().mt(px(-5.0)).text_color(theme.text_faint).child(alt))
            })
            .child(rows);
        frosted(layout::CARD_RADIUS, card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, title: &str, f: impl FnOnce(&mut Anime)) -> SeasonItem {
        let mut a = Anime::new(AnimeId(id));
        a.titles.romaji = title.into();
        f(&mut a);
        SeasonItem {
            anime: a,
            title: title.to_string().into(),
            list: None,
        }
    }

    fn ids(items: &[SeasonItem]) -> Vec<u32> {
        items.iter().map(|i| i.anime.id.0).collect()
    }

    #[test]
    fn options_round_trip_with_defaults() {
        for g in GroupBy::ALL {
            assert_eq!(GroupBy::from_id(g.id()), g);
        }
        for s in SortBy::ALL {
            assert_eq!(SortBy::from_id(s.id()), s);
        }
        assert_eq!(GroupBy::from_id("bogus"), GroupBy::Type);
        assert_eq!(SortBy::from_id(""), SortBy::Popularity);
        assert_eq!(SeasonView::from_id("details"), SeasonView::Details);
        assert_eq!(SeasonView::from_id("x"), SeasonView::Images);
    }

    #[test]
    fn sorts_with_title_tiebreak() {
        let mut v = vec![
            item(1, "b", |a| {
                a.popularity = Some(10);
                a.episodes = Some(12);
                a.start_date = FuzzyDate::new(2024, 10, 3);
                a.average_score = Some(70);
            }),
            item(2, "a", |a| {
                a.popularity = Some(10);
                a.episodes = None;
                a.start_date = FuzzyDate::EMPTY;
                a.mean_score = Some(80);
            }),
            item(3, "C", |a| {
                a.popularity = Some(50);
                a.episodes = Some(24);
                a.start_date = FuzzyDate::new(2024, 10, 1);
            }),
        ];
        sort_items(&mut v, SortBy::Popularity);
        assert_eq!(ids(&v), [3, 2, 1]);
        sort_items(&mut v, SortBy::Title);
        assert_eq!(ids(&v), [2, 1, 3]);
        sort_items(&mut v, SortBy::AiringDate);
        assert_eq!(ids(&v), [3, 1, 2]);
        sort_items(&mut v, SortBy::Episodes);
        assert_eq!(ids(&v), [3, 1, 2]);
        sort_items(&mut v, SortBy::Score);
        assert_eq!(ids(&v), [2, 1, 3]);
    }

    #[test]
    fn groups_in_fixed_order() {
        let today = FuzzyDate::new(2024, 11, 1);
        let mut items = vec![
            item(1, "movie", |a| a.format = Some(MediaFormat::Movie)),
            item(2, "tv", |a| {
                a.format = Some(MediaFormat::Tv);
                a.status = Some(AiringStatus::Releasing);
                a.start_date = FuzzyDate::new(2024, 10, 1);
            }),
            item(3, "unknown", |_| {}),
            item(4, "tv2", |a| {
                a.format = Some(MediaFormat::Tv);
                a.status = Some(AiringStatus::Finished);
            }),
        ];
        items[0].list = Some(ListGroup::Planning);
        items[3].list = Some(ListGroup::Watching);

        let g = group_items(items.clone(), GroupBy::Type, &today);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["TV", "Movie", "Unknown"]);
        assert_eq!(ids(&g[0].1), [2, 4]);

        let g = group_items(items.clone(), GroupBy::ListStatus, &today);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["Watching", "Planning", "Not in list"]);
        assert_eq!(ids(&g[2].1), [2, 3]);

        let g = group_items(items, GroupBy::AiringStatus, &today);
        let labels: Vec<&str> = g.iter().map(|g| g.0).collect();
        assert_eq!(labels, ["Airing", "Finished", "Not yet aired"]);
        assert_eq!(ids(&g[2].1), [1, 3]);
    }

    #[test]
    fn filter_matches_any_title() {
        let mut i = item(1, "Sousou no Frieren", |a| {
            a.titles.english = "Frieren: Beyond Journey's End".into()
        });
        assert!(matches_filter(&i, ""));
        assert!(matches_filter(&i, "frieren"));
        assert!(matches_filter(&i, "beyond"));
        assert!(!matches_filter(&i, "meshi"));
        i.title = "My title".into();
        assert!(matches_filter(&i, "my t"));
    }

    #[test]
    fn labels_and_spans() {
        let mut a = Anime::new(AnimeId(1));
        assert_eq!(episodes_label(&a), "? eps");
        a.episodes = Some(1);
        assert_eq!(episodes_label(&a), "1 ep");
        a.episodes = Some(28);
        assert_eq!(episodes_label(&a), "28 eps");

        assert_eq!(compact_count(950), "950");
        assert_eq!(compact_count(412_300), "412k");
        assert_eq!(compact_count(1_250_000), "1.2M");

        let fall = Season::new(seiton_core::SeasonName::Fall, 2023);
        let winter = Season::new(seiton_core::SeasonName::Winter, 2024);
        assert!(month_span(&fall).is_some_and(|s| s.starts_with("Sep") && s.ends_with("2023")));
        assert!(month_span(&winter).is_some_and(|s| s.contains("2023") && s.ends_with("2024")));
    }
}
