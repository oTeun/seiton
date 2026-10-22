//! Seasons page (SEAS-02..05, #113): every anime of one AniList season on the collection
//! view, as a preset of Search: the current season, by popularity, as cards. The stepper and
//! the selector change the query's season; filters, sort, group-by and the Cards / Table /
//! Details views are the collection view's. The season list is cached by the sync engine
//! (`season_cached`), so the page renders offline from the store; F5 / the freshness pill
//! downloads it again, and the sync engine reviews a season's list after the download (SEAS-05).

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::format::{format_relative_time, format_season};
use seiton_core::{Anime, AnimeId, FuzzyDate, Season};
use seiton_sync::Connectivity;
use seiton_ui::anime::CARD_W;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card, select_row};
use seiton_ui::notice::{Severity, notice};
use seiton_ui::tabs::tab;
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::anime_item::Collection;
use super::collection::{
    Item, PAGE_X, Shown, evaluate, fallback_sort, query_season, set_query_season,
};
use super::empty_state;
use crate::shell::Shell;
use crate::state::AppState;

/// Oldest year listed on its own in the selector, and the oldest decade.
const FIRST_YEAR: u16 = 2010;
const FIRST_DECADE: u16 = 1960;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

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
    pub anime: Vec<Arc<Anime>>,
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
        self.anime
            .iter()
            .find(|a| a.id == id)
            .map(|a| (**a).clone())
    }
}

fn current_season() -> Season {
    Season::from_date(&AppState::today())
}

const SEASON_LABELS: [&str; 4] = ["Winter", "Spring", "Summer", "Fall"];

impl Shell {
    /// The season the query names; the session's (or today's) on first open.
    fn shown_season(&mut self, cx: &mut Context<Self>) -> Season {
        self.load_collection(Collection::Seasons, cx);
        if let Some(s) = query_season(&self.pages.views.get(Collection::Seasons).query) {
            return s;
        }
        let s = Season::from_key(&self.state.read(cx).session.seasons.season)
            .unwrap_or_else(current_season);
        set_query_season(&mut self.pages.views.get_mut(Collection::Seasons).query, s);
        s
    }

    /// Show `season` (SEAS-02): it is the query's season, remembered (SEAS-03) and loaded.
    pub(crate) fn set_season(&mut self, season: Season, cx: &mut Context<Self>) {
        self.select_open = None;
        self.shown_season(cx);
        self.state.update(cx, |s, _| {
            s.session.seasons.season = season.to_key().unwrap_or_default();
        });
        self.update_query(Collection::Seasons, cx, |q| set_query_season(q, season));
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
            self.pages.views.invalidate();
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
                        st.anime = out.anime.into_iter().map(Arc::new).collect();
                        st.fetched_at = out.fetched_at;
                        st.loaded = Some(season);
                        this.pages.views.invalidate();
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
                        st.anime = out.anime.into_iter().map(Arc::new).collect();
                        st.fetched_at = out.fetched_at;
                        st.loaded = Some(season);
                        this.pages.views.invalidate();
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
                notice(
                    theme,
                    Severity::Warning,
                    format!("Couldn't download {}", format_season(&shown, "this season")),
                    Some(e.clone().into()),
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
            (false, false, Some(w)) if failed => (Icon::Sync, format!("Saved {w} \u{b7} Refresh")),
            (false, false, _) => (
                Icon::Sync,
                format!(
                    "{} \u{b7} Refresh",
                    seiton_core::format::freshness(fetched_at, now)
                ),
            ),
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

    /// First download: grey poster shapes where the tiles will be (SEAS-04).
    fn season_skeleton(theme: &Theme) -> Div {
        let bar = |w: f32| div().w(px(w)).h(px(10.0)).rounded(px(4.0)).bg(ink(0.05));
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(26.0))
            .gap_y(px(32.0))
            .children((0..12).map(|_| {
                div()
                    .w(px(CARD_W))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(CARD_W))
                            .h(px(CARD_W * 1.5))
                            .rounded(px(9.0))
                            .bg(ink(0.05))
                            .border_1()
                            .border_color(theme.border),
                    )
                    .child(bar(CARD_W * 0.85))
                    .child(bar(CARD_W * 0.55))
            }))
    }

    /// The season's anime, filtered and sorted by the query; its season picks the list, so
    /// it is not a filter here.
    pub(crate) fn season_items(&mut self, cx: &mut Context<Self>) -> Shown {
        self.shown_season(cx);
        let mut q = self.collection_query(Collection::Seasons, cx);
        q.year = None;
        q.season = None;
        let st = &self.pages.seasons;
        let state = self.state.read(cx);
        let items = st
            .anime
            .iter()
            .map(|a| match state.row(a.id) {
                Some(r) => Item::Listed(r.clone()),
                None => Item::Remote(a.clone()),
            })
            .collect();
        Shown {
            items: evaluate(state, &q, fallback_sort(Collection::Seasons), items),
            total: st.anime.len(),
        }
    }

    /// The season header with "N anime · M on your list".
    pub(crate) fn seasons_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.shown_season(cx);
        let state = self.state.read(cx);
        let anime = &self.pages.seasons.anime;
        let total = anime.len();
        let on_list = anime.iter().filter(|a| state.row(a.id).is_some()).count();
        let summary = (total > 0).then(|| format!("{total} anime \u{b7} {on_list} on your list"));
        div()
            .px(px(PAGE_X))
            .pt(px(24.0))
            .child(self.season_header(theme, shown, summary, cx))
            .into_any_element()
    }

    /// SEAS-04 loading, offline and empty states while the season has no anime at all.
    pub(crate) fn seasons_empty(
        &mut self,
        theme: &Theme,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if total > 0 {
            return None;
        }
        let shown = self.shown_season(cx);
        let season_label = format_season(&shown, "this season");
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let st = &self.pages.seasons;
        let (busy, fetched, failed) = (st.busy, st.fetched_at.is_some(), st.error.is_some());
        if busy && !offline {
            return Some(
                div()
                    .px(px(PAGE_X))
                    .child(Self::season_skeleton(theme))
                    .into_any_element(),
            );
        }
        let (glyph, title, hint) = if offline && !fetched {
            (
                Icon::Offline,
                format!("{season_label} isn't saved yet"),
                "Seiton saves a season the first time it downloads it. Refresh (F5) once you're \
                 back online."
                    .to_string(),
            )
        } else if failed {
            // The notice in the header holds the error and Try again (C4).
            return Some(div().into_any_element());
        } else {
            (
                Icon::Grid,
                "No anime announced yet".to_string(),
                format!("AniList lists nothing for {season_label} so far."),
            )
        };
        Some(empty_state(theme, glyph, &title, &hint).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_spans() {
        let fall = Season::new(seiton_core::SeasonName::Fall, 2023);
        let winter = Season::new(seiton_core::SeasonName::Winter, 2024);
        assert!(month_span(&fall).is_some_and(|s| s.starts_with("Sep") && s.ends_with("2023")));
        assert!(month_span(&winter).is_some_and(|s| s.contains("2023") && s.ends_with("2024")));
    }
}
