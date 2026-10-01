//! Search page (SRCH-01..03, 06): AniList search from the global search box, with filters,
//! results as cards carrying their list state; offline falls back to cached/local results.

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use seiton_anilist::SearchParams;
use seiton_core::format::format_name;
use seiton_core::{AiringStatus, Anime, AnimeId, MediaFormat, SeasonName};
use seiton_sync::SearchSource;
use seiton_ui::badge::notice_chip;
use seiton_ui::icons::Icon;
use seiton_ui::menu::{float, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::empty_state;
use crate::shell::Shell;

/// Search page state (also holds the schedule week offset, both are browse state).
#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub results: Vec<Anime>,
    pub source: Option<SearchSource>,
    pub busy: bool,
    pub error: Option<String>,
    pub year: Option<u16>,
    pub season: Option<SeasonName>,
    pub format: Option<MediaFormat>,
    pub status: Option<AiringStatus>,
    pub schedule_week: i32,
    /// AIR-02: show every airing anime instead of the list only.
    pub show_all_airing: bool,
    /// Week offset the `all_airing` rows belong to.
    pub all_airing_week: Option<i32>,
    pub all_airing: Vec<seiton_anilist::AiringEntry>,
    pub all_airing_busy: bool,
    generation: u64,
}

impl SearchState {
    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        self.results
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .or_else(|| {
                self.all_airing
                    .iter()
                    .find(|e| e.media_id == id)
                    .and_then(|e| e.anime.clone())
            })
    }

    fn params(&self) -> SearchParams {
        SearchParams {
            text: (!self.query.is_empty()).then(|| self.query.clone()),
            year: self.year,
            season: self.season,
            formats: self.format.into_iter().collect(),
            statuses: self.status.into_iter().collect(),
            adult: Some(false),
            page: 1,
            per_page: 50,
            ..Default::default()
        }
    }
}

const FORMATS: [MediaFormat; 6] = [
    MediaFormat::Tv,
    MediaFormat::Movie,
    MediaFormat::Ova,
    MediaFormat::Ona,
    MediaFormat::Special,
    MediaFormat::Music,
];
const STATUSES: [(AiringStatus, &str); 3] = [
    (AiringStatus::Releasing, "Airing"),
    (AiringStatus::Finished, "Finished"),
    (AiringStatus::NotYetReleased, "Not yet aired"),
];
const SEASONS: [SeasonName; 4] = [
    SeasonName::Winter,
    SeasonName::Spring,
    SeasonName::Summer,
    SeasonName::Fall,
];

impl Shell {
    pub(crate) fn run_search(&mut self, text: String, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        st.query = text;
        if st.query.is_empty() && st.year.is_none() && st.season.is_none() {
            return;
        }
        st.busy = true;
        st.error = None;
        st.generation += 1;
        let generation = st.generation;
        let params = st.params();
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.search(&params).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let st = &mut this.pages.search;
                if st.generation != generation {
                    return;
                }
                st.busy = false;
                match result {
                    Ok(Ok(out)) => {
                        st.results = out.anime;
                        st.source = Some(out.source);
                    }
                    Ok(Err(e)) => st.error = Some(e.to_string()),
                    Err(e) => st.error = Some(e.to_string()),
                }
                let results = this.pages.search.results.clone();
                this.state
                    .update(cx, |s, cx| s.request_posters(results.iter(), cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)] // one select = trigger + options + setter
    fn filter_select<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        placeholder: &'static str,
        options: Vec<(T, String)>,
        current: Option<T>,
        set: fn(&mut super::search::SearchState, Option<T>),
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        let label = current
            .and_then(|c| {
                options
                    .iter()
                    .find(|(v, _)| *v == c)
                    .map(|(_, l)| l.clone())
            })
            .unwrap_or_else(|| placeholder.to_string());
        div()
            .relative()
            .w(px(130.0))
            .child(
                select_trigger(theme, label, open)
                    .id(ElementId::from(SharedString::from(format!("filter-{key}"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let mut card = popover_card(theme).w(px(150.0)).max_h(px(340.0)).child(
                    select_row(
                        theme,
                        format!("Any {}", placeholder.to_lowercase()),
                        current.is_none(),
                    )
                    .id(ElementId::from(SharedString::from(format!(
                        "filter-{key}-any"
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = None;
                        set(&mut this.pages.search, None);
                        let q = this.pages.search.query.clone();
                        this.run_search(q, cx);
                    })),
                );
                for (i, (v, l)) in options.into_iter().enumerate() {
                    card = card.child(
                        select_row(theme, l, current == Some(v))
                            .id(ElementId::from(SharedString::from(format!(
                                "filter-{key}-{i}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                set(&mut this.pages.search, Some(v));
                                let q = this.pages.search.query.clone();
                                this.run_search(q, cx);
                            })),
                    );
                }
                el.child(float(("filter-menu", key.len()), card, 34.0))
            })
    }

    pub(crate) fn search_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this_year = chrono::Datelike::year(&chrono::Local::now()) as u16;
        let years: Vec<(u16, String)> = (1940..=this_year + 1)
            .rev()
            .map(|y| (y, y.to_string()))
            .collect();
        let st = &self.pages.search;
        let (year, season, format, status) = (st.year, st.season, st.format, st.status);
        let filters = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(self.filter_select(theme, "year", "Year", years, year, |s, v| s.year = v, cx))
            .child(
                self.filter_select(
                    theme,
                    "season",
                    "Season",
                    SEASONS
                        .iter()
                        .map(|s| (*s, seiton_core::format::season_name(Some(*s)).to_string()))
                        .collect(),
                    season,
                    |s, v| s.season = v,
                    cx,
                ),
            )
            .child(
                self.filter_select(
                    theme,
                    "format",
                    "Type",
                    FORMATS
                        .iter()
                        .map(|f| (*f, format_name(Some(*f)).to_string()))
                        .collect(),
                    format,
                    |s, v| s.format = v,
                    cx,
                ),
            )
            .child(self.filter_select(
                theme,
                "status",
                "Status",
                STATUSES.iter().map(|(s, l)| (*s, l.to_string())).collect(),
                status,
                |s, v| s.status = v,
                cx,
            ));

        let st = &self.pages.search;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child("Type in the search box at the top and press Enter."),
            )
            .child(filters);
        if st.busy {
            body = body.child(div().text_color(theme.text_muted).child("Searching..."));
        }
        if let Some(e) = &st.error {
            body = body.child(notice_chip(theme, false, e.clone()));
        }
        match st.source {
            Some(SearchSource::Cached { fetched_at }) => {
                let when = seiton_core::format::format_relative_time(
                    fetched_at,
                    crate::state::AppState::now(),
                    "earlier",
                );
                body = body.child(notice_chip(
                    theme,
                    true,
                    format!("Offline: showing results cached {when}."),
                ));
            }
            Some(SearchSource::Local) => {
                body = body.child(notice_chip(
                    theme,
                    true,
                    "Offline: matching anime already stored on this computer.",
                ));
            }
            _ => {}
        }
        if st.results.is_empty() {
            if st.source.is_some() && !st.busy {
                return body.child(empty_state(
                    theme,
                    Icon::Search,
                    "No results found",
                    "Try another title or fewer filters.",
                ));
            }
            return body.child(empty_state(
                theme,
                Icon::Search,
                "Search AniList",
                "Cached results keep working offline.",
            ));
        }
        let results: Vec<(AnimeId, SharedString, SharedString)> = st
            .results
            .iter()
            .map(|a| {
                let state = self.state.read(cx);
                let title = state.title_of(a);
                let listed = state
                    .row(a.id)
                    .map(|r| r.entry.status.group().name().to_string());
                let caption = match listed {
                    Some(g) => format!("In list: {g}"),
                    None => format!(
                        "{} · {}",
                        format_name(a.format),
                        seiton_core::format::format_season(&a.season_info(), "TBA")
                    ),
                };
                (a.id, title, caption.into())
            })
            .collect();
        body.child(
            div().flex().flex_row().flex_wrap().gap(px(16.0)).children(
                results
                    .into_iter()
                    .map(|(id, t, c)| self.anime_card(theme, "sr", id, t, c, cx)),
            ),
        )
    }
}
