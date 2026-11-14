//! Search page (SRCH-01..06, #112): AniList search from the global search box on the
//! collection view. AniList does the filtering and sorting (the query becomes
//! `SearchParams`); the list scope filters the shown results locally. "Load more" pages the
//! results, offline falls back to cached and local results, Ctrl+Enter searches locally only.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use seiton_anilist::SearchParams;
use seiton_core::format::{airing_status_name, format_name, season_name};
use seiton_core::query::{AnimeQuery, GENRES, Sort, SortKey};
use seiton_core::{Anime, AnimeId, MediaFormat, SeasonName};
use seiton_sync::{SearchOutcome, SearchSource};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::Icon;
use seiton_ui::notice::{Severity, notice};
use seiton_ui::page::page_header;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::anime_item::Collection;
use super::collection::{Item, PAGE_X, Shown, fallback_sort};
use super::{empty_state, quiet_label, section_title};
use crate::shell::Shell;

/// Results per AniList page.
const PER_PAGE: u32 = 50;

/// Season browsed by default: the current one (December is next year's Winter).
pub fn current_season(year: i32, month: u32) -> (u16, SeasonName) {
    if month == 12 {
        ((year + 1) as u16, SeasonName::Winter)
    } else {
        let season = SeasonName::from_month(month as u8).unwrap_or(SeasonName::Winter);
        (year as u16, season)
    }
}

/// Append a further page, skipping anime already shown (pages shift while paging).
pub fn append_unique(results: &mut Vec<Arc<Anime>>, more: Vec<Anime>) {
    for a in more {
        if !results.iter().any(|r| r.id == a.id) {
            results.push(Arc::new(a));
        }
    }
}

/// Text or any AniList filter; without one there is nothing to search.
pub fn has_criteria(q: &AnimeQuery) -> bool {
    q.has_text()
        || q.year.is_some()
        || q.season.is_some()
        || q.format.is_some()
        || q.status.is_some()
        || !q.genres.is_empty()
        || !q.tags.is_empty()
        || q.min_score.is_some()
}

/// The page heading: the quoted text, else the filters in words ("Fall 2023 TV").
pub fn heading(q: &AnimeQuery) -> String {
    let text = q.text.trim();
    if !text.is_empty() {
        return format!("\u{201c}{text}\u{201d}");
    }
    let mut parts: Vec<String> = Vec::new();
    match (q.season, q.year) {
        (Some(s), Some(y)) => parts.push(format!("{} {y}", season_name(Some(s)))),
        (Some(s), None) => parts.push(season_name(Some(s)).to_string()),
        (None, Some(y)) => parts.push(y.to_string()),
        (None, None) => {}
    }
    parts.extend(q.genres.iter().cloned());
    match q.format {
        Some(f) => parts.push(format_name(Some(f)).to_string()),
        None if parts.is_empty() => parts.push("All anime".into()),
        None => parts.push("anime".into()),
    }
    if let Some(s) = q.status {
        parts.push(format!("({})", airing_status_name(Some(s)).to_lowercase()));
    }
    parts.join(" ")
}

/// The small label above the heading.
pub fn eyebrow(local_only: bool, has_text: bool) -> &'static str {
    if local_only {
        "Search this computer"
    } else if has_text {
        "Search AniList"
    } else {
        "Browse AniList"
    }
}

/// "sorted by average score, descending" under the heading.
pub fn sort_caption(sort: Sort) -> String {
    match sort.key {
        SortKey::Relevance => "sorted by relevance".into(),
        key => format!(
            "sorted by {}, {}",
            key.label().to_lowercase(),
            if sort.ascending {
                "ascending"
            } else {
                "descending"
            }
        ),
    }
}

/// "1 result" / "14 results".
pub fn count_label(n: usize) -> String {
    if n == 1 {
        "1 result".into()
    } else {
        format!("{n} results")
    }
}

/// The season before `season` of `year` (the empty page offers it next to the current one).
pub fn previous_season(year: u16, season: SeasonName) -> (u16, SeasonName) {
    match season {
        SeasonName::Winter => (year - 1, SeasonName::Fall),
        SeasonName::Spring => (year, SeasonName::Winter),
        SeasonName::Summer => (year, SeasonName::Spring),
        SeasonName::Fall => (year, SeasonName::Summer),
    }
}

/// Search page state (also holds the schedule week offset, both are browse state).
#[derive(Default)]
pub struct SearchState {
    /// The submitted text (Enter in the search box).
    pub query: String,
    pub results: Vec<Arc<Anime>>,
    pub source: Option<SearchSource>,
    pub busy: bool,
    pub error: Option<String>,
    /// Last page loaded and whether AniList has more.
    pub page: u32,
    pub has_next: bool,
    pub loading_more: bool,
    /// The results come from Ctrl+Enter's local-only search (SRCH-05).
    pub local_only: bool,
    /// Paging failed offline: the footer says more results need a connection.
    pub more_offline: bool,
    pub schedule_week: i32,
    /// AIR-02: show every airing anime instead of the list only.
    pub show_all_airing: bool,
    /// First midnight of the week the `all_airing` rows belong to.
    pub all_airing_week: Option<i64>,
    pub all_airing: Vec<seiton_anilist::AiringEntry>,
    pub all_airing_busy: bool,
    /// The week (its first midnight) whose All airing fetch failed, and why; no reason when it
    /// was only offline. The page does not load that week again on its own: Try again, Refresh,
    /// F5, reopening the page, switching to All airing or a reconnect clears it (#250). The
    /// reason stays with its week, so nothing else can clear the notice and leave the failed
    /// week looking empty (UX.md C4).
    pub all_airing_failed: Option<(i64, Option<String>)>,
    /// Why the schedule of the list could not load; the page says so (UX.md C4).
    pub schedule_error: Option<String>,
    /// Schedule statuses switched off: Watching, Planning, Rewatching (AIR-01).
    pub schedule_hidden: [bool; 3],
    generation: u64,
}

impl SearchState {
    /// Whether the search results include `id`. Unlike [`Self::anime`], the airing rows the
    /// Schedule page loads do not count: Search never shows them (#98).
    pub fn shows(&self, id: AnimeId) -> bool {
        self.results.iter().any(|a| a.id == id)
    }

    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        self.results
            .iter()
            .find(|a| a.id == id)
            .map(|a| (**a).clone())
            .or_else(|| {
                self.all_airing
                    .iter()
                    .find(|e| e.media_id == id)
                    .and_then(|e| e.anime.clone())
            })
    }
}

impl Shell {
    /// The query Search sends: the collection's filters with the submitted text and the sort
    /// in force.
    fn search_query(&mut self, cx: &mut Context<Self>) -> AnimeQuery {
        let mut q = self.collection_query(Collection::Search, cx);
        q.sort = q.sort_in_force(fallback_sort(Collection::Search));
        q
    }

    /// The Search page opened: browse the saved filters once if nothing is shown yet.
    pub(crate) fn search_page_opened(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.load_collection(Collection::Search, cx);
        let st = &self.pages.search;
        if st.results.is_empty() && st.source.is_none() && !st.busy && st.error.is_none() {
            let text = st.query.clone();
            self.run_search(text, cx);
        }
    }

    /// A filter or the sort changed: search again (SRCH-01 "filter change triggers"),
    /// locally when the shown results are local-only.
    pub(crate) fn search_filters_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.pages.search.query.clone();
        if self.pages.search.local_only {
            self.run_local_search(text, cx);
        } else {
            self.run_search(text, cx);
        }
    }

    /// The submitted text changes: relevance while there is text (SRCH-02).
    fn set_search_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.load_collection(Collection::Search, cx);
        let had = !self.pages.search.query.trim().is_empty();
        let has = !text.trim().is_empty();
        if self.pages.search.query.trim() != text.trim() {
            self.pages.items.selection_mut(Collection::Search).clear();
        }
        self.search_text_changed(had, has);
        self.pages.search.query = text;
    }

    pub(crate) fn run_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| {
            let before = s.session.recent_searches.clone();
            crate::searchbox::remember_search(&mut s.session.recent_searches, &text);
            if s.session.recent_searches != before {
                s.save_session();
            }
        });
        self.set_search_text(text, cx);
        let criteria = has_criteria(&self.search_query(cx));
        let st = &mut self.pages.search;
        st.more_offline = false;
        st.local_only = false;
        st.error = None;
        st.generation += 1;
        if !criteria {
            st.busy = false;
            st.results.clear();
            self.pages.views.invalidate();
            st.source = None;
            st.has_next = false;
            cx.notify();
            return;
        }
        self.fetch_search_page(1, cx);
    }

    /// "Load more" (SRCH-01): the next page, appended.
    pub(crate) fn load_more_results(&mut self, cx: &mut Context<Self>) {
        let st = &self.pages.search;
        if !st.has_next || st.busy || st.loading_more || st.local_only {
            return;
        }
        let next = st.page + 1;
        self.fetch_search_page(next, cx);
    }

    fn fetch_search_page(&mut self, page: u32, cx: &mut Context<Self>) {
        let params = SearchParams::from_query(&self.search_query(cx), page, PER_PAGE);
        let st = &mut self.pages.search;
        if page <= 1 {
            st.busy = true;
        } else {
            st.loading_more = true;
        }
        let generation = st.generation;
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
                st.loading_more = false;
                match result {
                    Ok(Ok(out)) => this.apply_search_outcome(page, out, cx),
                    Ok(Err(e)) => st.error = Some(e.to_string()),
                    Err(e) => st.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_search_outcome(&mut self, page: u32, out: SearchOutcome, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        self.pages.views.invalidate();
        let new: Vec<Anime> = out.anime;
        self.state
            .update(cx, |s, cx| s.request_posters(new.iter(), cx));
        if page <= 1 {
            st.results = new.into_iter().map(Arc::new).collect();
            st.source = Some(out.source);
        } else if out.source == SearchSource::Local {
            // Went offline while paging and the page was never cached: a grey footer note.
            st.more_offline = true;
            return;
        } else {
            append_unique(&mut st.results, new);
        }
        st.page = page;
        st.has_next = out.has_next_page;
    }

    /// Ctrl+Enter (SRCH-05): titles in the list and cached anime only, with the filters.
    pub(crate) fn run_local_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.set_search_text(text, cx);
        let params = SearchParams::from_query(&self.search_query(cx), 1, PER_PAGE);
        let st = &mut self.pages.search;
        st.more_offline = false;
        st.generation += 1;
        st.busy = false;
        st.loading_more = false;
        st.error = None;
        st.local_only = true;
        let result = self.state.read(cx).services.sync.search_local(&params);
        match result {
            Ok(out) => self.apply_search_outcome(1, out, cx),
            Err(e) => self.pages.search.error = Some(e.to_string()),
        }
        cx.notify();
    }

    /// Browse one season's TV anime (the empty page's shortcuts).
    fn browse_season(&mut self, year: u16, season: SeasonName, cx: &mut Context<Self>) {
        self.update_query(Collection::Search, cx, |q| {
            q.year = Some(year);
            q.season = Some(season);
            q.format = Some(MediaFormat::Tv);
        });
    }

    /// The results with their list state; the list scope filters them here (SRCH-01).
    pub(crate) fn search_items(&mut self, cx: &mut Context<Self>) -> Shown {
        let scope = self.collection_query(Collection::Search, cx).list;
        let state = self.state.read(cx);
        let all = &self.pages.search.results;
        let items = all
            .iter()
            .filter(|a| {
                scope.is_none_or(|s| s.matches(state.row(a.id).map(|r| r.entry.status.group())))
            })
            .map(|a| match state.row(a.id) {
                Some(r) => Item::Listed(r.clone()),
                None => Item::Remote(a.clone()),
            })
            .collect();
        Shown {
            items,
            total: all.len(),
        }
    }

    /// Eyebrow, heading and "N results · sorted by"; where the results came from on the right.
    pub(crate) fn search_header(
        &mut self,
        theme: &Theme,
        controls: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let q = self.collection_query(Collection::Search, cx);
        let sort = self.sort_in_force(Collection::Search);
        let (shown, _) = self.collection_counts(Collection::Search);
        let now = crate::state::AppState::now();
        let st = &self.pages.search;
        let (busy, error, source, local_only) =
            (st.busy, st.error.is_some(), st.source, st.local_only);
        let query = st.query.clone();
        let blank = source.is_none() && !busy && !error;
        let sub = if blank {
            String::new()
        } else if error && shown == 0 {
            // The notice says what failed; "0 results" would read as "nothing exists" (C4).
            "Search didn't finish".to_string()
        } else if busy {
            format!("Searching... \u{b7} {}", sort_caption(sort))
        } else {
            format!("{} \u{b7} {}", count_label(shown), sort_caption(sort))
        };
        let source_label: Option<AnyElement> = if busy {
            Some(
                super::loading_row(theme, "search-busy", "Searching AniList...").into_any_element(),
            )
        } else {
            match source {
                Some(SearchSource::Remote) => Some(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_muted)
                        .child(div().size(px(7.0)).rounded_full().bg(theme.success))
                        .child("Live from AniList")
                        .into_any_element(),
                ),
                // Offline is a normal state: grey labels, never the yellow warning chip.
                Some(SearchSource::Cached { fetched_at }) => {
                    let when =
                        seiton_core::format::format_relative_time(fetched_at, now, "earlier");
                    Some(
                        quiet_label(theme, Icon::Cloud, format!("Offline \u{b7} saved {when}"))
                            .into_any_element(),
                    )
                }
                Some(SearchSource::Local) if local_only => Some(
                    quiet_label(theme, Icon::Folder, "Your list and stored anime")
                        .child(
                            btn_ghost(theme, "Search AniList")
                                .id("search-go-online")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_search(query.clone(), cx)
                                })),
                        )
                        .into_any_element(),
                ),
                Some(SearchSource::Local) => Some(
                    quiet_label(
                        theme,
                        Icon::Offline,
                        "Offline \u{b7} anime stored on this computer",
                    )
                    .into_any_element(),
                ),
                None => None,
            }
        };
        // The query box sits under the heading (UX.md N4); Ctrl+F focuses it.
        let field = self.page_filter_field(theme, if blank { 640.0 } else { 480.0 }, cx);
        // Nothing searched yet: this is simply Search, with nothing to sort or switch.
        let mut header = if blank {
            page_header("Search")
        } else {
            page_header(heading(&q)).eyebrow(eyebrow(local_only, q.has_text()))
        };
        if !sub.is_empty() {
            header = header.subtitle(sub);
        }
        let mut header = header
            .tabs(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(layout::SPACE_LG))
                    .child(field)
                    .when(!blank, |el| el.child(controls)),
            )
            .bottom(layout::SPACE_MD);
        if let Some(label) = source_label {
            header = header.action(label);
        }
        header.into_any_element()
    }

    /// A real error: red, with a way to try again (SRCH-06).
    pub(crate) fn search_notice(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(e) = self.pages.search.error.clone() else {
            // Field terms no pill holds filter only local collections (LIST-13, #112).
            let terms = self.collection_query(Collection::Search, cx).field_terms();
            return (!terms.is_empty()).then(|| {
                notice_chip(
                    theme,
                    true,
                    format!(
                        "Search ignores {}. These filter only the Anime List and Seasons.",
                        terms.join(" ")
                    ),
                )
                .into_any_element()
            });
        };
        Some(
            notice(
                theme,
                Severity::Error,
                "Couldn't search AniList",
                Some(e.into()),
            )
            .child(
                btn_ghost(theme, "Try again")
                    .id("search-retry")
                    .on_click(cx.listener(|this, _, _, cx| this.search_filters_changed(cx))),
            )
            .into_any_element(),
        )
    }

    /// Search's own empty states: nothing searched yet, searching, a failed search and
    /// results hidden by the list scope. `None` leaves "No anime match".
    pub(crate) fn search_empty(
        &mut self,
        theme: &Theme,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let st = &self.pages.search;
        let blank = st.source.is_none() && !st.busy && st.error.is_none();
        if blank {
            // Nothing to search yet: offer this season and the last one.
            let today = chrono::Local::now();
            let (y, s) = current_season(
                chrono::Datelike::year(&today),
                chrono::Datelike::month(&today),
            );
            let (py, ps) = previous_season(y, s);
            let recent = self.state.read(cx).session.recent_searches.clone();
            let group = |label: &str, buttons: Vec<gpui::Stateful<Div>>| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(layout::SPACE_SM))
                    .child(section_title(theme, label))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(layout::SPACE_XS))
                            .children(buttons),
                    )
            };
            let seasons = [(y, s), (py, ps)]
                .into_iter()
                .map(|(y, s)| {
                    btn_ghost(theme, format!("{} {y}", season_name(Some(s))))
                        .id(gpui::ElementId::NamedInteger(
                            "search-browse-season".into(),
                            u64::from(y) * 10 + s as u64,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.browse_season(y, s, cx)))
                })
                .collect();
            // Adult genres stay in the Genre filter, next to the Adult titles switch.
            let genres = GENRES
                .iter()
                .filter(|g| !matches!(**g, "Ecchi" | "Hentai"))
                .enumerate()
                .map(|(i, g)| {
                    btn_ghost(theme, *g)
                        .id(gpui::ElementId::NamedInteger(
                            "search-browse-genre".into(),
                            i as u64,
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_query(Collection::Search, cx, |q| {
                                q.genres = vec![(*g).to_string()];
                            })
                        }))
                })
                .collect();
            let recents: Vec<_> = recent
                .into_iter()
                .enumerate()
                .map(|(i, q)| {
                    btn_ghost(theme, q.clone())
                        .id(gpui::ElementId::NamedInteger(
                            "search-recent".into(),
                            i as u64,
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.search_for(q.clone(), false, window, cx);
                        }))
                })
                .collect();
            // Places to start, in line with the box and filters above them.
            return Some(
                div()
                    .px(px(PAGE_X))
                    .pt(px(layout::SPACE_LG))
                    .flex()
                    .flex_col()
                    .gap(px(layout::SPACE_XL))
                    .when(!recents.is_empty(), |el| {
                        el.child(group("Recent searches", recents))
                    })
                    .child(group("Browse a season", seasons))
                    .child(group("Browse a genre", genres))
                    .into_any_element(),
            );
        }
        if st.busy && total == 0 {
            // The shape of what is coming instead of a spinner (MOTION.md 4.6).
            return Some(
                div()
                    .px(px(PAGE_X))
                    .child(super::card_skeleton(theme, "search-skeleton"))
                    .into_any_element(),
            );
        }
        if st.busy || st.error.is_some() {
            // The header says it is searching; the notice holds the error and Try again.
            return Some(div().into_any_element());
        }
        let scoped = self.collection_query(Collection::Search, cx).list.is_some();
        if scoped && total > 0 {
            return Some(
                empty_state(
                    theme,
                    Icon::Search,
                    "Nothing here with this list status",
                    &format!("{} hidden by the list status filter.", count_label(total)),
                )
                .child(
                    btn_ghost(theme, format!("Show all {total}"))
                        .id("search-show-all")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_query(Collection::Search, cx, |q| q.list = None);
                        })),
                )
                .into_any_element(),
            );
        }
        None
    }

    /// The footer: how many are shown and the next page.
    pub(crate) fn search_footer(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (shown, _) = self.collection_counts(Collection::Search);
        let st = &self.pages.search;
        let foot = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .pt(px(12.0))
            .pb(px(PAGE_X))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint);
        let foot = if st.loading_more {
            foot.child(super::loading_row(theme, "search-more-busy", "Loading..."))
        } else if st.more_offline {
            foot.child(quiet_label(
                theme,
                Icon::Cloud,
                "More results need a connection.",
            ))
            .child(
                btn_ghost(theme, "Try again")
                    .id("search-more-retry")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.search.more_offline = false;
                        this.load_more_results(cx);
                    })),
            )
        } else if st.local_only {
            foot.child(quiet_label(
                theme,
                Icon::Folder,
                "Every match on this computer",
            ))
        } else if st.has_next {
            // Under an empty state (everything loaded is filtered out) only the button shows.
            foot.when(shown > 0, |el| el.child(format!("Showing {shown}")))
                .child(
                    btn_ghost(theme, format!("Load {PER_PAGE} more"))
                        .id("search-load-more")
                        .on_click(cx.listener(|this, _, _, cx| this.load_more_results(cx))),
                )
        } else if shown == 0 {
            foot
        } else {
            foot.child(if shown == 1 {
                "1 result".to_string()
            } else {
                format!("All {shown} results")
            })
        };
        foot.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::AiringStatus;
    use seiton_core::query::ListScope;

    // #98: the airing rows the Schedule page loads are found by `anime` but never shown here.
    #[test]
    fn shows_only_the_results() {
        let st = SearchState {
            results: vec![Anime::new(AnimeId(1)).into()],
            all_airing: vec![seiton_anilist::AiringEntry {
                id: 1,
                media_id: AnimeId(2),
                episode: 1,
                airing_at: 0,
                anime: Some(Anime::new(AnimeId(2))),
            }],
            ..Default::default()
        };
        assert!(st.shows(AnimeId(1)));
        assert!(st.anime(AnimeId(2)).is_some());
        assert!(!st.shows(AnimeId(2)));
    }

    #[test]
    fn seasonal_defaults() {
        assert_eq!(current_season(2026, 10), (2026, SeasonName::Fall));
        assert_eq!(current_season(2026, 1), (2026, SeasonName::Winter));
        // December belongs to next year's Winter.
        assert_eq!(current_season(2026, 12), (2027, SeasonName::Winter));
        let q = super::super::collection::default_search_query(2026, 4);
        assert_eq!(q.year, Some(2026));
        assert_eq!(q.season, Some(SeasonName::Spring));
        assert_eq!(q.format, Some(MediaFormat::Tv));
        assert_eq!(q.sort, Sort::new(SortKey::Average, false));
        assert!(has_criteria(&q));
        assert!(!has_criteria(&AnimeQuery::default()));
        // The list scope and adult titles alone are no search.
        assert!(!has_criteria(&AnimeQuery {
            list: Some(ListScope::InList),
            adult: true,
            ..Default::default()
        }));
    }

    #[test]
    fn params_carry_filters_and_sort() {
        let mut q = super::super::collection::default_search_query(2026, 10);
        let p = SearchParams::from_query(&q, 1, PER_PAGE);
        assert_eq!(p.year, Some(2026));
        assert_eq!(p.season, Some(SeasonName::Fall));
        assert_eq!(p.formats, vec![MediaFormat::Tv]);
        assert_eq!(p.adult, Some(false));
        assert_eq!(p.per_page, PER_PAGE);
        q.text = "frieren genre:fantasy".into();
        q.sort = Sort::by(SortKey::Relevance);
        let p = SearchParams::from_query(&q, 2, PER_PAGE);
        assert_eq!(p.text.as_deref(), Some("frieren"));
        assert_eq!(p.genres, vec!["Fantasy".to_string()]);
        assert_eq!(p.page, 2);
    }

    #[test]
    fn paging_appends_new_anime_only() {
        let a = |id| Anime::new(AnimeId(id));
        let mut v = vec![Arc::new(a(1)), Arc::new(a(2))];
        append_unique(&mut v, vec![a(2), a(3)]);
        assert_eq!(v.iter().map(|x| x.id.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn heading_names_the_query_or_filters() {
        let mut q = AnimeQuery::default();
        assert_eq!(heading(&q), "All anime");
        assert_eq!(eyebrow(false, false), "Browse AniList");
        q = super::super::collection::default_search_query(2023, 10);
        assert_eq!(heading(&q), "Fall 2023 TV");
        assert_eq!(sort_caption(q.sort), "sorted by average score, descending");
        q.genres = vec!["Fantasy".into()];
        q.status = Some(AiringStatus::Releasing);
        assert_eq!(heading(&q), "Fall 2023 Fantasy TV (airing)");
        q.format = None;
        q.season = None;
        assert_eq!(heading(&q), "2023 Fantasy anime (airing)");
        q.text = "frieren".into();
        assert_eq!(heading(&q), "\u{201c}frieren\u{201d}");
        assert_eq!(eyebrow(false, true), "Search AniList");
        assert_eq!(
            sort_caption(Sort::by(SortKey::Relevance)),
            "sorted by relevance"
        );
        assert_eq!(eyebrow(true, true), "Search this computer");
        assert_eq!(count_label(1), "1 result");
        assert_eq!(count_label(14), "14 results");
    }

    #[test]
    fn previous_seasons_wrap_the_year() {
        assert_eq!(
            previous_season(2026, SeasonName::Winter),
            (2025, SeasonName::Fall)
        );
        assert_eq!(
            previous_season(2026, SeasonName::Fall),
            (2026, SeasonName::Summer)
        );
    }
}
