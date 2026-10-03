//! Seasons page (SEAS-02..05): every anime of one AniList season, grouped, sorted and shown
//! as poster or detail tiles. The season list is cached by the sync engine, so the page
//! renders offline from the store; F5 / Refresh downloads it again.

use gpui::{
    ClickEvent, Context, Div, ElementId, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use seiton_core::format::{
    airing_status_name, format_date_range, format_name, format_season, strip_html,
};
use seiton_core::{AiringStatus, Anime, AnimeId, FuzzyDate, ListGroup, MediaFormat, Season};
use seiton_sync::Connectivity;
use seiton_ui::badge::{badge, notice_chip};
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card, select_row, select_trigger};
use seiton_ui::poster::poster;
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::{card, empty_state, section_title};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// Oldest year listed on its own in the selector, and the oldest decade.
const FIRST_YEAR: u16 = 2010;
const FIRST_DECADE: u16 = 1960;
const TILE_W: f32 = 132.0;
const DETAIL_W: f32 = 360.0;
const DETAIL_POSTER_W: f32 = 92.0;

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
    let eps = match a.total_episodes() {
        Some(1) => "1 ep".to_string(),
        Some(n) => format!("{n} eps"),
        None => "? eps".to_string(),
    };
    format!(
        "{} · {eps} · {}",
        format_name(a.format),
        airing_status_name(Some(a.airing_status(today_jst)))
    )
}

/// Hover text of a tile (SEAS-04).
fn tooltip_text(item: &SeasonItem, today_jst: &FuzzyDate) -> String {
    let a = &item.anime;
    let mut lines = vec![item.title.to_string(), summary(a, today_jst)];
    lines.push(format_date_range(
        &a.start_date,
        &a.end_date,
        "Dates unknown",
    ));
    let mut extra = Vec::new();
    if let Some(s) = a.average_score.or(a.mean_score).filter(|s| *s > 0) {
        extra.push(format!("Score {s}%"));
    }
    if let Some(p) = a.popularity.filter(|p| *p > 0) {
        extra.push(format!("{p} users"));
    }
    if !extra.is_empty() {
        lines.push(extra.join(" · "));
    }
    if !a.genres.is_empty() {
        lines.push(a.genres.join(", "));
    }
    if let Some(g) = item.list {
        lines.push(format!("In list: {}", g.name()));
    }
    lines.join("\n")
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

    /// One row of a year with its season chips.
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
                    .text_color(theme.text_muted)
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

    /// SEAS-02: latest seasons, per-year rows back to 2010, then decades.
    fn season_selector(&mut self, theme: &Theme, shown: Season, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "seasons-season";
        let open = self.select_open == Some(KEY);
        let mut wrapper = div().relative().w(px(150.0)).child(
            select_trigger(theme, format_season(&shown, "Season"), open)
                .id("season-trigger")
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
            let card = popover_card(theme).w(px(330.0)).child(
                div()
                    .id("season-menu-scroll")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .child(list),
            );
            wrapper = wrapper.child(float("season-menu", card, 34.0, Shell::dismiss_select(cx)));
        }
        wrapper
    }

    fn tile_events(
        el: gpui::Stateful<Div>,
        id: AnimeId,
        url: String,
        tooltip: String,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        el.cursor_pointer()
            .tooltip(text_tooltip(tooltip))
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
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id = item.anime.id;
        let source = self.poster_of(&item.anime, cx);
        let caption: SharedString = match item.list {
            Some(g) => format!("In list: {}", g.name()).into(),
            None => summary(&item.anime, today).into(),
        };
        let selected = self.selected == Some(id);
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "season-{}",
                id.0
            ))))
            .rounded(px(8.0))
            .when(selected, |el| el.bg(theme.selected_bg()))
            .child(card(
                theme,
                ElementId::from(SharedString::from(format!("season-poster-{}", id.0))),
                source,
                TILE_W,
                item.title.clone(),
                caption,
            ));
        Self::tile_events(el, id, item.anime.url(), tooltip_text(item, today), cx)
            .into_any_element()
    }

    fn detail_tile(
        &mut self,
        theme: &Theme,
        item: &SeasonItem,
        today: &FuzzyDate,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let a = &item.anime;
        let id = a.id;
        let source = self.poster_of(a, cx);
        let selected = self.selected == Some(id);
        let mut synopsis = strip_html(&a.description);
        if synopsis.len() > 400 {
            let cut = (0..=400)
                .rev()
                .find(|i| synopsis.is_char_boundary(*i))
                .unwrap_or(0);
            synopsis.truncate(cut);
            synopsis.push('…');
        }
        let studios = a.studios.join(", ");
        let mut text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.0))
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
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(summary(a, today)),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .truncate()
                    .child(format_date_range(
                        &a.start_date,
                        &a.end_date,
                        "Dates unknown",
                    )),
            );
        if !a.genres.is_empty() {
            text = text.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .truncate()
                    .child(a.genres.join(", ")),
            );
        }
        if !studios.is_empty() {
            text = text.child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .truncate()
                    .child(studios),
            );
        }
        if !synopsis.is_empty() {
            text = text.child(
                div()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .line_height(ui_size(14.0))
                    .max_h(ui_size(42.0))
                    .overflow_hidden()
                    .text_color(theme.text_faint)
                    .child(synopsis),
            );
        }
        if let Some(g) = item.list {
            text = text.child(div().flex().child(badge(theme, g.name())));
        }
        let el = div()
            .id(ElementId::from(SharedString::from(format!(
                "season-d-{}",
                id.0
            ))))
            .w(px(DETAIL_W))
            .flex_none()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .p(px(10.0))
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(if selected {
                theme.selected_bg()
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
            .child(text);
        Self::tile_events(el, id, a.url(), tooltip_text(item, today), cx).into_any_element()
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
        let current = current_season();

        let nav = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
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
            .when(shown != current, |el| {
                el.child(
                    btn_ghost(theme, "This season")
                        .id("season-current")
                        .on_click(cx.listener(move |this, _, _, cx| this.set_season(current, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                btn_ghost(theme, "Refresh data")
                    .id("season-refresh")
                    .tooltip(text_tooltip("Download this season again (F5)"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_season(true, cx))),
            );

        let options =
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .child(self.season_option_select(
                    theme,
                    "seasons-group",
                    "Group by",
                    GroupBy::ALL.iter().map(|g| (*g, g.label())).collect(),
                    group_by,
                    |this, v, cx| this.pick_group(v, cx),
                    cx,
                ))
                .child(self.season_option_select(
                    theme,
                    "seasons-sort",
                    "Sort by",
                    SortBy::ALL.iter().map(|s| (*s, s.label())).collect(),
                    sort_by,
                    |this, v, cx| this.pick_sort(v, cx),
                    cx,
                ))
                .child(div().flex_1())
                .child(
                    tab_bar()
                        .child(
                            tab(theme, "Images", view == SeasonView::Images)
                                .id("season-view-images")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_view(SeasonView::Images, cx)
                                })),
                        )
                        .child(
                            tab(theme, "Details", view == SeasonView::Details)
                                .id("season-view-details")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_view(SeasonView::Details, cx)
                                })),
                        ),
                );

        let st = &self.pages.seasons;
        let state = self.state.read(cx);
        let offline = state.connectivity == Connectivity::Offline;
        let total = st.anime.len();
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

        let mut status = format!("{total} anime");
        if let Some(f) = st.fetched_at {
            status.push_str(&format!(
                " · updated {}",
                seiton_core::format::format_relative_time(f, now, "earlier")
            ));
        }
        if st.busy {
            status.push_str(" · loading...");
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(nav)
            .child(options)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(status),
            );
        if offline && st.fetched_at.is_some() {
            let when = seiton_core::format::format_relative_time(
                st.fetched_at.unwrap_or(0),
                now,
                "earlier",
            );
            body = body.child(notice_chip(
                theme,
                true,
                format!("Offline: showing this season as downloaded {when}."),
            ));
        }
        if let Some(e) = &st.error {
            body = body.child(notice_chip(theme, false, e.clone()));
        }

        // SEAS-04 empty states.
        if total == 0 {
            let (title, hint) = if st.busy {
                ("Loading season...", "Downloading the season from AniList.")
            } else if st.fetched_at.is_none() && offline {
                (
                    "Not downloaded yet",
                    "This season has not been downloaded yet. Connect to the internet and press Refresh data.",
                )
            } else {
                (
                    "No anime found",
                    "AniList lists no anime for this season yet.",
                )
            };
            return body.child(empty_state(theme, Icon::Grid, title, hint));
        }
        if items.is_empty() {
            return body.child(empty_state(
                theme,
                Icon::Search,
                "No items found.",
                "Nothing in this season matches the filter.",
            ));
        }

        for (label, group) in group_items(items, group_by, &today) {
            let tiles: Vec<gpui::AnyElement> = group
                .iter()
                .map(|item| match view {
                    SeasonView::Images => self.image_tile(theme, item, &today, cx),
                    SeasonView::Details => self.detail_tile(theme, item, &today, cx),
                })
                .collect();
            body = body
                .child(section_title(theme, &format!("{label} ({})", group.len())))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(16.0))
                        .children(tiles),
                );
        }
        body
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
}
