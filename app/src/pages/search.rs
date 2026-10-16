//! Search page (SRCH-01..06): AniList search from the global search box, with filter pills, sort,
//! List/Cards views, "Load more" paging and a local list-status filter with counts. Results carry their
//! list state; offline falls back to cached/local results, Ctrl+Enter searches locally only.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_anilist::{GENRES, SearchParams, Sort, SortKey};
use seiton_core::format::{format_name, season_name};
use seiton_core::{AiringStatus, Anime, AnimeId, ListGroup, MediaFormat, SeasonName};
use seiton_store::settings::{SearchViewState, ViewMode};
use seiton_sync::{SearchOutcome, SearchSource};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, menu_list, popover_card, select_row, tracked_upper};
use seiton_ui::poster::poster;
use seiton_ui::theme::{Theme, grey, hairline, ink, layout, wash};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::ui_size;

use super::{empty_state, quiet_label};
use crate::shell::{ContextMenu, Shell};

/// Results per AniList page.
const PER_PAGE: u32 = 50;

/// Sort choices (SRCH-02). AniList has no season sort, so "Season / start" is the start date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchSort {
    /// Relevance to the text (`SEARCH_MATCH`); only offered with text.
    Relevance,
    Title,
    Duration,
    #[default]
    Average,
    Type,
    Started,
    Popularity,
}

impl SearchSort {
    /// Sorts offered while browsing without text.
    pub const BROWSE: [SearchSort; 6] = [
        SearchSort::Title,
        SearchSort::Duration,
        SearchSort::Average,
        SearchSort::Type,
        SearchSort::Started,
        SearchSort::Popularity,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SearchSort::Relevance => "relevance",
            SearchSort::Title => "title",
            SearchSort::Duration => "duration",
            SearchSort::Average => "average",
            SearchSort::Type => "type",
            SearchSort::Started => "started",
            SearchSort::Popularity => "popularity",
        }
    }

    /// Unknown ids (and relevance, which needs text) fall back to Average.
    pub fn from_id(s: &str) -> Self {
        Self::BROWSE
            .into_iter()
            .find(|k| k.id() == s)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            SearchSort::Relevance => "Relevance",
            SearchSort::Title => "Title",
            SearchSort::Duration => "Duration",
            SearchSort::Average => "Average",
            SearchSort::Type => "Type",
            SearchSort::Started => "Season / start",
            SearchSort::Popularity => "Popularity",
        }
    }

    /// Text-like keys sort ascending first, numbers descending (Taiga).
    pub fn default_ascending(self) -> bool {
        matches!(
            self,
            SearchSort::Title | SearchSort::Type | SearchSort::Relevance
        )
    }

    fn key(self) -> SortKey {
        match self {
            SearchSort::Relevance => SortKey::SearchMatch,
            SearchSort::Title => SortKey::Title,
            SearchSort::Duration => SortKey::Duration,
            SearchSort::Average => SortKey::AverageScore,
            SearchSort::Type => SortKey::Format,
            SearchSort::Started => SortKey::StartDate,
            SearchSort::Popularity => SortKey::Popularity,
        }
    }
}

/// The sort in force: the browse sort without text; with text the sort picked since the text
/// was entered, else relevance (SRCH-02: SEARCH_MATCH for text).
pub fn effective_sort(
    has_text: bool,
    browse: (SearchSort, bool),
    text: Option<(SearchSort, bool)>,
) -> (SearchSort, bool) {
    if has_text {
        text.unwrap_or((SearchSort::Relevance, true))
    } else if browse.0 == SearchSort::Relevance {
        (SearchSort::Average, false)
    } else {
        browse
    }
}

/// Local "List status" filter on the results (SRCH-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListFilter {
    InList,
    NotInList,
    Group(ListGroup),
}

impl ListFilter {
    pub fn all() -> Vec<ListFilter> {
        let mut v = vec![ListFilter::InList, ListFilter::NotInList];
        v.extend(ListGroup::ALL.map(ListFilter::Group));
        v
    }

    pub fn id(self) -> String {
        match self {
            ListFilter::InList => "in_list".into(),
            ListFilter::NotInList => "not_in_list".into(),
            ListFilter::Group(g) => g.name().to_lowercase(),
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::all().into_iter().find(|f| f.id() == s)
    }

    /// `group` is the result's list group, `None` when it is not in the list.
    pub fn matches(self, group: Option<ListGroup>) -> bool {
        match self {
            ListFilter::InList => group.is_some(),
            ListFilter::NotInList => group.is_none(),
            ListFilter::Group(g) => group == Some(g),
        }
    }
}

/// Season browsed by default: the current one (December is next year's Winter).
pub fn current_season(year: i32, month: u32) -> (u16, SeasonName) {
    if month == 12 {
        ((year + 1) as u16, SeasonName::Winter)
    } else {
        let season = SeasonName::from_month(month as u8).unwrap_or(SeasonName::Winter);
        (year as u16, season)
    }
}

/// SRCH-02 defaults: this season's TV anime by average score, as cards.
pub fn default_view(year: i32, month: u32) -> SearchViewState {
    let (year, season) = current_season(year, month);
    SearchViewState {
        year: Some(year),
        season: Some(season),
        format: Some(MediaFormat::Tv),
        ..Default::default()
    }
}

/// Comma-separated tags, trimmed, without blanks or case-insensitive duplicates.
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    }
    out
}

/// Append a further page, skipping anime already shown (pages shift while paging).
pub fn append_unique(results: &mut Vec<Anime>, more: Vec<Anime>) {
    for a in more {
        if !results.iter().any(|r| r.id == a.id) {
            results.push(a);
        }
    }
}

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
    pub genre: Option<String>,
    pub tags: Vec<String>,
    pub min_score: Option<u8>,
    /// Include adult titles (SRCH-04).
    pub adult: bool,
    pub list_filter: Option<ListFilter>,
    /// Browse sort and direction (persisted).
    pub sort: SearchSort,
    pub ascending: bool,
    /// Sort picked while the current text is in force (reset when the text changes).
    pub text_sort: Option<(SearchSort, bool)>,
    pub view: ViewMode,
    /// Last page loaded and whether AniList has more.
    pub page: u32,
    pub has_next: bool,
    pub loading_more: bool,
    /// The results come from Ctrl+Enter's local-only search (SRCH-05).
    pub local_only: bool,
    /// Paging failed offline: the footer says more results need a connection.
    pub more_offline: bool,
    /// The session state has been applied.
    loaded: bool,
    pub tag_input: Option<Entity<InputState>>,
    pub schedule_week: i32,
    /// AIR-02: show every airing anime instead of the list only.
    pub show_all_airing: bool,
    /// Week offset the `all_airing` rows belong to.
    pub all_airing_week: Option<i32>,
    pub all_airing: Vec<seiton_anilist::AiringEntry>,
    pub all_airing_busy: bool,
    /// Schedule statuses switched off: Watching, Planning, Rewatching (AIR-01).
    pub schedule_hidden: [bool; 3],
    generation: u64,
}

impl SearchState {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Tags, comma separated"));
        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let tags = parse_tags(&input.read(cx).value());
                if tags != this.pages.search.tags {
                    this.pages.search.tags = tags;
                    this.search_filters_changed(cx);
                }
            }
        })
        .detach();
        Self {
            tag_input: Some(input),
            ..Default::default()
        }
    }

    /// Whether the search results include `id`. Unlike [`Self::anime`], the airing rows the
    /// Schedule page loads do not count: Search never shows them (#98).
    pub fn shows(&self, id: AnimeId) -> bool {
        self.results.iter().any(|a| a.id == id)
    }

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

    fn has_text(&self) -> bool {
        !self.query.trim().is_empty()
    }

    pub fn sort_in_force(&self) -> (SearchSort, bool) {
        effective_sort(self.has_text(), (self.sort, self.ascending), self.text_sort)
    }

    /// Text or any AniList filter; without one there is nothing to search.
    pub fn has_criteria(&self) -> bool {
        self.has_text()
            || self.year.is_some()
            || self.season.is_some()
            || self.format.is_some()
            || self.status.is_some()
            || self.genre.is_some()
            || !self.tags.is_empty()
            || self.min_score.is_some()
    }

    /// Any AniList filter, tags or adult titles (what "Clear filters" resets).
    pub fn has_filters(&self) -> bool {
        self.year.is_some()
            || self.season.is_some()
            || self.format.is_some()
            || self.status.is_some()
            || self.genre.is_some()
            || self.min_score.is_some()
            || !self.tags.is_empty()
            || self.adult
    }

    /// The page heading: the quoted text, else the filters in words ("Fall 2023 TV").
    pub fn heading(&self) -> String {
        let text = self.query.trim();
        if !text.is_empty() {
            return format!("\u{201c}{text}\u{201d}");
        }
        let mut parts: Vec<String> = Vec::new();
        match (self.season, self.year) {
            (Some(s), Some(y)) => parts.push(format!("{} {y}", season_name(Some(s)))),
            (Some(s), None) => parts.push(season_name(Some(s)).to_string()),
            (None, Some(y)) => parts.push(y.to_string()),
            (None, None) => {}
        }
        if let Some(g) = &self.genre {
            parts.push(g.clone());
        }
        match self.format {
            Some(f) => parts.push(format_name(Some(f)).to_string()),
            None if parts.is_empty() => parts.push("All anime".into()),
            None => parts.push("anime".into()),
        }
        if let Some((_, label)) = STATUSES.iter().find(|(s, _)| Some(*s) == self.status) {
            parts.push(format!("({})", label.to_lowercase()));
        }
        parts.join(" ")
    }

    /// The small label above the heading.
    pub fn eyebrow(&self) -> &'static str {
        if self.local_only {
            "Search this computer"
        } else if self.has_text() {
            "Search AniList"
        } else {
            "Browse AniList"
        }
    }

    /// "sorted by average, descending" under the heading.
    pub fn sort_caption(&self) -> String {
        match self.sort_in_force() {
            (SearchSort::Relevance, _) => "sorted by relevance".into(),
            (sort, ascending) => format!(
                "sorted by {}, {}",
                sort.label().to_lowercase(),
                if ascending { "ascending" } else { "descending" }
            ),
        }
    }

    /// The filters a click can drop from the "No anime match" page: menu key and label.
    pub fn removable_filters(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        match (self.season, self.year) {
            (Some(s), Some(y)) => {
                out.push(("s-when", format!("Season: {} {y}", season_name(Some(s)))))
            }
            (Some(s), None) => out.push(("s-when", format!("Season: {}", season_name(Some(s))))),
            (None, Some(y)) => out.push(("s-when", format!("Year: {y}"))),
            (None, None) => {}
        }
        if let Some(f) = self.format {
            out.push(("s-format", format!("Type: {}", format_name(Some(f)))));
        }
        if let Some((_, label)) = STATUSES.iter().find(|(s, _)| Some(*s) == self.status) {
            out.push(("s-status", format!("Status: {label}")));
        }
        if let Some(g) = &self.genre {
            out.push(("s-genre", format!("Genre: {g}")));
        }
        if let Some(m) = self.min_score {
            out.push(("s-score", format!("Score: {m}%+")));
        }
        out
    }

    pub fn params(&self, page: u32) -> SearchParams {
        let (sort, ascending) = self.sort_in_force();
        let text = self.query.trim();
        SearchParams {
            text: (!text.is_empty()).then(|| text.to_string()),
            year: self.year,
            season: self.season,
            formats: self.format.into_iter().collect(),
            statuses: self.status.into_iter().collect(),
            genres: self.genre.clone().into_iter().collect(),
            tags: self.tags.clone(),
            min_score: self.min_score,
            adult: (!self.adult).then_some(false),
            sort: Some(Sort::new(sort.key(), !ascending)),
            page,
            per_page: PER_PAGE,
        }
    }

    pub fn apply_view(&mut self, v: &SearchViewState) {
        self.view = v.view_mode;
        self.sort = SearchSort::from_id(&v.sort);
        self.ascending = v.sort_ascending;
        self.year = v.year;
        self.season = v.season;
        self.format = v.format;
        self.status = v.status;
        self.list_filter = ListFilter::from_id(&v.list_filter);
        self.genre = v.genre.clone();
        self.tags = v.tags.clone();
        self.min_score = v.min_score;
        self.adult = v.adult;
    }

    pub fn to_view(&self) -> SearchViewState {
        SearchViewState {
            view_mode: self.view,
            sort: self.sort.id().into(),
            sort_ascending: self.ascending,
            year: self.year,
            season: self.season,
            format: self.format,
            status: self.status,
            list_filter: self.list_filter.map(|f| f.id()).unwrap_or_default(),
            genre: self.genre.clone(),
            tags: self.tags.clone(),
            min_score: self.min_score,
            adult: self.adult,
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
/// The Season menu's tiles with their months.
const SEASON_MONTHS: [(SeasonName, &str); 4] = [
    (SeasonName::Winter, "Jan - Mar"),
    (SeasonName::Spring, "Apr - Jun"),
    (SeasonName::Summer, "Jul - Sep"),
    (SeasonName::Fall, "Oct - Dec"),
];
/// Side padding of the page (roomier than the shared page frame).
const PAGE_PAD: f32 = 36.0;
/// Width of a result card's cover.
const CARD_W: f32 = 160.0;
const MIN_SCORES: [u8; 8] = [90, 85, 80, 75, 70, 60, 50, 40];

impl Shell {
    /// Apply the saved (or default) filters, sort and view once.
    pub(crate) fn load_search_session(&mut self, cx: &mut Context<Self>) {
        if self.pages.search.loaded {
            return;
        }
        let saved = self.state.read(cx).session.search.clone();
        let view = saved.unwrap_or_else(|| {
            let now = chrono::Local::now();
            default_view(chrono::Datelike::year(&now), chrono::Datelike::month(&now))
        });
        let st = &mut self.pages.search;
        st.apply_view(&view);
        st.loaded = true;
    }

    fn save_search_session(&mut self, cx: &mut Context<Self>) {
        let view = self.pages.search.to_view();
        self.state.update(cx, |s, _| {
            s.session.search = Some(view);
            s.save_session();
        });
    }

    /// The Search page opened: browse the saved filters once if nothing is shown yet.
    pub(crate) fn search_page_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_search_session(cx);
        let st = &self.pages.search;
        // Show the saved tags in their field.
        if let Some(input) = st.tag_input.clone()
            && input.read(cx).value().is_empty()
            && !st.tags.is_empty()
        {
            let text = st.tags.join(", ");
            input.update(cx, |i, cx| i.set_value(text, window, cx));
        }
        let st = &self.pages.search;
        if st.results.is_empty() && st.source.is_none() && !st.busy && st.error.is_none() {
            let text = st.query.clone();
            self.run_search(text, cx);
        }
    }

    /// A filter, sort or the tags changed: persist and search again (SRCH-01 "filter change
    /// triggers"), locally when the shown results are local-only.
    pub(crate) fn search_filters_changed(&mut self, cx: &mut Context<Self>) {
        self.save_search_session(cx);
        let text = self.pages.search.query.clone();
        if self.pages.search.local_only {
            self.run_local_search(text, cx);
        } else {
            self.run_search(text, cx);
        }
    }

    pub(crate) fn run_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.load_search_session(cx);
        let st = &mut self.pages.search;
        st.more_offline = false;
        if st.query.trim() != text.trim() {
            st.text_sort = None;
        }
        st.query = text;
        st.local_only = false;
        st.error = None;
        st.generation += 1;
        if !st.has_criteria() {
            st.busy = false;
            st.results.clear();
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
        let st = &mut self.pages.search;
        if page <= 1 {
            st.busy = true;
        } else {
            st.loading_more = true;
        }
        let generation = st.generation;
        let params = st.params(page);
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
        let new: Vec<Anime> = out.anime;
        if page <= 1 {
            st.results = new.clone();
            st.source = Some(out.source);
        } else if out.source == SearchSource::Local {
            // Went offline while paging and the page was never cached: a grey footer note.
            st.more_offline = true;
            return;
        } else {
            append_unique(&mut st.results, new.clone());
        }
        st.page = page;
        st.has_next = out.has_next_page;
        self.state
            .update(cx, |s, cx| s.request_posters(new.iter(), cx));
    }

    /// Ctrl+Enter (SRCH-05): titles in the list and cached anime only, with the filters.
    pub(crate) fn run_local_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.load_search_session(cx);
        let st = &mut self.pages.search;
        st.more_offline = false;
        if st.query.trim() != text.trim() {
            st.text_sort = None;
        }
        st.query = text;
        st.generation += 1;
        st.busy = false;
        st.loading_more = false;
        st.error = None;
        st.local_only = true;
        let params = st.params(1);
        let result = self.state.read(cx).services.sync.search_local(&params);
        match result {
            Ok(out) => self.apply_search_outcome(1, out, cx),
            Err(e) => self.pages.search.error = Some(e.to_string()),
        }
        cx.notify();
    }

    /// Esc with a search filter's menu open clears that filter (SRCH-02). Returns whether
    /// `key` was a search menu.
    pub(crate) fn clear_search_filter(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let st = &mut self.pages.search;
        let changed = match key {
            "s-when" => {
                let had = st.year.is_some() || st.season.is_some();
                st.year = None;
                st.season = None;
                had
            }
            "s-format" => st.format.take().is_some(),
            "s-status" => st.status.take().is_some(),
            "s-genre" => st.genre.take().is_some(),
            "s-score" => st.min_score.take().is_some(),
            // The list status is a local filter: back to "On my list", no new search.
            "s-list" => {
                if matches!(st.list_filter, Some(ListFilter::Group(_))) {
                    st.list_filter = Some(ListFilter::InList);
                    self.save_search_session(cx);
                    cx.notify();
                }
                return true;
            }
            "s-sort" | "s-more" => false,
            _ => return false,
        };
        if changed {
            self.search_filters_changed(cx);
        }
        true
    }

    fn set_search_sort(&mut self, sort: SearchSort, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        let ascending = sort.default_ascending();
        if st.has_text() {
            st.text_sort = Some((sort, ascending));
        } else {
            st.sort = sort;
            st.ascending = ascending;
        }
        self.search_filters_changed(cx);
    }

    fn toggle_search_direction(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        let (sort, ascending) = st.sort_in_force();
        if st.has_text() {
            st.text_sort = Some((sort, !ascending));
        } else {
            st.ascending = !ascending;
        }
        self.search_filters_changed(cx);
    }

    /// The pill's clear button: like Esc on its menu, but More also clears tags and adult.
    fn clear_pill(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.select_open = None;
        if key == "s-more" {
            let st = &mut self.pages.search;
            st.tags.clear();
            st.adult = false;
            if let Some(input) = st.tag_input.clone() {
                input.update(cx, |i, cx| i.set_value("", window, cx));
            }
            self.search_filters_changed(cx);
        } else {
            self.clear_search_filter(key, cx);
        }
        cx.notify();
    }

    /// "Clear filters": every AniList filter, tags and adult; the list status stays.
    fn clear_all_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        st.year = None;
        st.season = None;
        st.format = None;
        st.status = None;
        st.genre = None;
        st.min_score = None;
        st.tags.clear();
        st.adult = false;
        if let Some(input) = st.tag_input.clone() {
            input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        self.search_filters_changed(cx);
    }

    /// Browse one season's TV anime (the empty page's shortcuts).
    fn browse_season(&mut self, year: u16, season: SeasonName, cx: &mut Context<Self>) {
        let st = &mut self.pages.search;
        st.year = Some(year);
        st.season = Some(season);
        st.format = Some(MediaFormat::Tv);
        self.search_filters_changed(cx);
    }

    #[allow(clippy::too_many_arguments)] // one pill = trigger + options + setter
    fn filter_pill<T: Clone + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        label: &'static str,
        options: Vec<(T, String)>,
        current: Option<T>,
        set: fn(&mut SearchState, Option<T>),
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        let value = current
            .as_ref()
            .and_then(|c| options.iter().find(|(v, _)| v == c).map(|(_, l)| l.clone()));
        // Long lists (genres) lay out in three columns instead of scrolling.
        let wide = options.len() > 12;
        pill(theme, key, label, value, open, cx).when(open, |el| {
            let mut rows: Vec<AnyElement> = Vec::new();
            rows.push(
                select_row(
                    theme,
                    format!("Any {}", label.to_lowercase()),
                    current.is_none(),
                )
                .when(wide, |el| el.w(px(130.0)))
                .id(ElementId::from(SharedString::from(format!(
                    "filter-{key}-any"
                ))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_open = None;
                    set(&mut this.pages.search, None);
                    this.search_filters_changed(cx);
                }))
                .into_any_element(),
            );
            for (i, (v, l)) in options.into_iter().enumerate() {
                let selected = current.as_ref() == Some(&v);
                rows.push(
                    select_row(theme, l, selected)
                        .when(wide, |el| el.w(px(130.0)))
                        .id(ElementId::from(SharedString::from(format!(
                            "filter-{key}-{i}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            set(&mut this.pages.search, Some(v.clone()));
                            this.search_filters_changed(cx);
                        }))
                        .into_any_element(),
                );
            }
            let list = if wide {
                div()
                    .w(px(394.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(2.0))
                    .children(rows)
                    .into_any_element()
            } else {
                menu_list(ElementId::from(SharedString::from(format!(
                    "filter-{key}-list"
                ))))
                .children(rows)
                .into_any_element()
            };
            let card = popover_card(theme)
                .min_w(px(180.0))
                .child(list)
                .child(esc_hint(theme));
            el.child(float(
                ElementId::from(SharedString::from(format!("{key}-menu"))),
                card,
                34.0,
                Shell::dismiss_select(cx),
            ))
        })
    }

    /// Year and season in one pill: a year list beside the four seasons.
    fn when_pill(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key = "s-when";
        let open = self.select_open == Some(key);
        let (year, season) = (self.pages.search.year, self.pages.search.season);
        let value = match (season, year) {
            (Some(s), Some(y)) => Some(format!("{} {y}", season_name(Some(s)))),
            (Some(s), None) => Some(season_name(Some(s)).to_string()),
            (None, Some(y)) => Some(y.to_string()),
            (None, None) => None,
        };
        let this_year = chrono::Datelike::year(&chrono::Local::now()) as u16;
        pill(theme, key, "Season", value, open, cx).when(open, |el| {
            let mut years = menu_list("when-years").w(px(92.0)).max_h(px(236.0)).child(
                select_row(theme, "Any year", year.is_none())
                    .id("when-year-any")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.search.year = None;
                        this.search_filters_changed(cx);
                    })),
            );
            for y in (1940..=this_year + 1).rev() {
                years = years.child(
                    select_row(theme, y.to_string(), year == Some(y))
                        .id(ElementId::from(SharedString::from(format!(
                            "when-year-{y}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pages.search.year = Some(y);
                            this.search_filters_changed(cx);
                        })),
                );
            }
            let mut seasons = div()
                .w(px(200.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0));
            for (i, (s, months)) in SEASON_MONTHS.iter().enumerate() {
                let s = *s;
                seasons = seasons.child(
                    season_tile(theme, season_name(Some(s)), months, season == Some(s))
                        .w(px(97.0))
                        .id(ElementId::from(SharedString::from(format!(
                            "when-season-{i}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_open = None;
                            this.pages.search.season = Some(s);
                            this.search_filters_changed(cx);
                        })),
                );
            }
            seasons = seasons.child(
                season_tile(theme, "Whole year", "Any season", season.is_none())
                    .w_full()
                    .id("when-season-any")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = None;
                        this.pages.search.season = None;
                        this.search_filters_changed(cx);
                    })),
            );
            let card = popover_card(theme)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(years)
                        .child(div().w(px(1.0)).bg(theme.border))
                        .child(seasons),
                )
                .child(esc_hint(theme));
            el.child(float("s-when-menu", card, 34.0, Shell::dismiss_select(cx)))
        })
    }

    /// Tags and adult titles, rarely changed, behind one pill.
    fn more_pill(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let key = "s-more";
        let open = self.select_open == Some(key);
        let st = &self.pages.search;
        let set = st.tags.len() + usize::from(st.adult);
        let adult = st.adult;
        let input = st.tag_input.clone();
        let value = (set > 0).then(|| set.to_string());
        pill(theme, key, "More", value, open, cx).when(open, |el| {
            let card = popover_card(theme)
                .w(px(280.0))
                .p(px(12.0))
                .gap(px(12.0))
                .children(input.map(|input| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_faint)
                                .child("Tags, comma separated. Enter applies them."),
                        )
                        .child(seiton_ui::input::search_field(theme, &input))
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div().flex().flex_col().child("Adult titles").child(
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.text_faint)
                                    .child("Hidden unless turned on"),
                            ),
                        )
                        .child(
                            toggle_switch(theme, "search-adult", adult)
                                .id("search-adult-toggle")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pages.search.adult = !this.pages.search.adult;
                                    this.search_filters_changed(cx);
                                })),
                        ),
                );
            el.child(float("s-more-menu", card, 34.0, Shell::dismiss_select(cx)))
        })
    }

    fn search_filters(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let st = &self.pages.search;
        let (format, status, genre, score) = (st.format, st.status, st.genre.clone(), st.min_score);
        let any = st.has_filters();
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(self.when_pill(theme, cx))
            .child(
                self.filter_pill(
                    theme,
                    "s-format",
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
            .child(self.filter_pill(
                theme,
                "s-status",
                "Status",
                STATUSES.iter().map(|(s, l)| (*s, l.to_string())).collect(),
                status,
                |s, v| s.status = v,
                cx,
            ))
            .child(
                self.filter_pill(
                    theme,
                    "s-genre",
                    "Genre",
                    GENRES
                        .iter()
                        .map(|g| (g.to_string(), g.to_string()))
                        .collect(),
                    genre,
                    |s, v| s.genre = v,
                    cx,
                ),
            )
            .child(
                self.filter_pill(
                    theme,
                    "s-score",
                    "Score",
                    MIN_SCORES
                        .iter()
                        .map(|m| (*m, format!("{m}% or higher")))
                        .collect(),
                    score,
                    |s, v| s.min_score = v,
                    cx,
                ),
            )
            .child(self.more_pill(theme, cx))
            .when(any, |el| {
                el.child(div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(theme.border))
                    .child(
                        btn_ghost(theme, "Clear filters")
                            .id("search-clear-filters")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_all_filters(window, cx)
                            })),
                    )
            })
    }

    /// List status (local, with counts), sort and view.
    fn search_toolbar(
        &mut self,
        theme: &Theme,
        total: usize,
        in_list: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let st = &self.pages.search;
        let view = st.view;
        let (sort, ascending) = st.sort_in_force();
        let has_text = st.has_text();
        let list_filter = st.list_filter;
        let segment = ListSegment::of(list_filter);
        let sort_open = self.select_open == Some("s-sort");
        let group_open = self.select_open == Some("s-list");

        // SRCH-01: the list status filters the shown results only, no new search.
        let set_segment = |seg: ListSegment| {
            move |this: &mut Shell, _: &ClickEvent, _: &mut Window, cx: &mut Context<Shell>| {
                let st = &mut this.pages.search;
                if ListSegment::of(st.list_filter) == seg {
                    return;
                }
                st.list_filter = match seg {
                    ListSegment::All => None,
                    ListSegment::In => Some(ListFilter::InList),
                    ListSegment::Out => Some(ListFilter::NotInList),
                };
                this.save_search_session(cx);
                cx.notify();
            }
        };
        let segments = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(
                segment_button(theme, "All", total, segment == ListSegment::All)
                    .id("search-seg-all")
                    .on_click(cx.listener(set_segment(ListSegment::All))),
            )
            .child(
                segment_button(theme, "On my list", in_list, segment == ListSegment::In)
                    .id("search-seg-in")
                    .on_click(cx.listener(set_segment(ListSegment::In))),
            )
            .child(
                segment_button(
                    theme,
                    "Not on my list",
                    total - in_list,
                    segment == ListSegment::Out,
                )
                .id("search-seg-out")
                .on_click(cx.listener(set_segment(ListSegment::Out))),
            );

        let current_group = match list_filter {
            Some(ListFilter::Group(g)) => Some(g),
            _ => None,
        };
        let group_pill = (segment == ListSegment::In).then(|| {
            pill(
                theme,
                "s-list",
                "Status",
                current_group.map(|g| g.name().to_string()),
                group_open,
                cx,
            )
            .when(group_open, |el| {
                let mut card = popover_card(theme).w(px(170.0)).child(
                    select_row(theme, "Any status", current_group.is_none())
                        .id("search-group-any")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.select_open = None;
                            this.pages.search.list_filter = Some(ListFilter::InList);
                            this.save_search_session(cx);
                            cx.notify();
                        })),
                );
                for g in ListGroup::ALL {
                    card = card.child(
                        select_row(theme, g.name(), current_group == Some(g))
                            .id(ElementId::from(SharedString::from(format!(
                                "search-group-{}",
                                g.name()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.pages.search.list_filter = Some(ListFilter::Group(g));
                                this.save_search_session(cx);
                                cx.notify();
                            })),
                    );
                }
                el.child(float(
                    "search-group-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
        });

        let mut sorts: Vec<SearchSort> = SearchSort::BROWSE.to_vec();
        if has_text {
            sorts.insert(0, SearchSort::Relevance);
        }
        let sort_select = div()
            .relative()
            .child(
                div()
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text)
                    .when(sort_open, |el| el.bg(wash(0.06)))
                    .hover(|s| s.bg(wash(0.06)))
                    .child(div().text_color(theme.text_faint).child("Sort"))
                    .child(sort.label())
                    .child(
                        icon(Icon::ChevronDown)
                            .size(px(12.0))
                            .text_color(theme.text_faint),
                    )
                    .id("search-sort-trigger")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_open = if this.select_open == Some("s-sort") {
                            None
                        } else {
                            Some("s-sort")
                        };
                        cx.notify();
                    })),
            )
            .when(sort_open, |el| {
                let card = popover_card(theme)
                    .w(px(170.0))
                    .children(sorts.into_iter().map(|k| {
                        select_row(theme, k.label(), k == sort)
                            .id(ElementId::from(SharedString::from(format!(
                                "search-sort-{}",
                                k.id()
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                this.set_search_sort(k, cx);
                            }))
                    }));
                el.child(float(
                    "search-sort-menu",
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            });

        let set_view = |mode: ViewMode| {
            move |this: &mut Shell, _: &ClickEvent, _: &mut Window, cx: &mut Context<Shell>| {
                if this.pages.search.view != mode {
                    this.pages.search.view = mode;
                    this.save_search_session(cx);
                    cx.notify();
                }
            }
        };
        let view_button = |glyph: Icon, active: bool| {
            icon_button(theme, glyph, true).when(active, |el| el.bg(wash(0.08)))
        };

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(segments)
                    .children(group_pill),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(sort_select)
                    .when(sort != SearchSort::Relevance, |el| {
                        el.child(
                            icon_button(
                                theme,
                                if ascending {
                                    Icon::ChevronUp
                                } else {
                                    Icon::ChevronDown
                                },
                                true,
                            )
                            .id("search-sort-direction")
                            .tooltip(text_tooltip("Reverse order"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_search_direction(cx)),
                            ),
                        )
                    })
                    .child(div().w(px(8.0)))
                    .child(
                        view_button(Icon::Grid, view == ViewMode::Cards)
                            .id("search-view-cards")
                            .tooltip(text_tooltip("Cards"))
                            .on_click(cx.listener(set_view(ViewMode::Cards))),
                    )
                    .child(
                        view_button(Icon::List, view == ViewMode::Table)
                            .id("search-view-list")
                            .tooltip(text_tooltip("List"))
                            .on_click(cx.listener(set_view(ViewMode::Table))),
                    ),
            )
    }

    /// The Search page (redesign): its own header and padding, in the page scroll column.
    pub(crate) fn search_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let body = self.search_body(&theme, cx);
        seiton_ui::scroll::scroll_column("page-scroll", &self.scroll, body).into_any_element()
    }

    fn search_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.load_search_session(cx);
        let filters = self.search_filters(theme, cx);

        // Results with their list state and progress, then the local list-status filter.
        let st = &self.pages.search;
        let state = self.state.read(cx);
        let all: Vec<(Anime, Option<(ListGroup, u32)>)> = st
            .results
            .iter()
            .map(|a| {
                let row = state
                    .row(a.id)
                    .map(|r| (r.entry.status.group(), r.entry.progress));
                (a.clone(), row)
            })
            .collect();
        let total = all.len();
        let in_list = all.iter().filter(|(_, r)| r.is_some()).count();
        let shown: Vec<(Anime, Option<(ListGroup, u32)>)> = all
            .into_iter()
            .filter(|(_, r)| st.list_filter.is_none_or(|f| f.matches(r.map(|(g, _)| g))))
            .collect();
        let now = crate::state::AppState::now();
        let heading = st.heading();
        let eyebrow = st.eyebrow();
        let sort_caption = st.sort_caption();
        let (busy, error, source, local_only, view) =
            (st.busy, st.error.clone(), st.source, st.local_only, st.view);
        let (has_next, loading_more, more_offline, has_filters) = (
            st.has_next,
            st.loading_more,
            st.more_offline,
            st.has_filters(),
        );
        let query = st.query.clone();
        let hidden_by_list = st.list_filter.is_some() && total > 0;
        let removable = st.removable_filters();
        let toolbar = self.search_toolbar(theme, total, in_list, cx);

        // Header: what is shown, how many and how sorted; where it came from on the right.
        let blank = source.is_none() && !busy && error.is_none();
        let sub = if blank {
            "Type a title in the search box, or pick a filter".to_string()
        } else if busy {
            format!("Searching... · {sort_caption}")
        } else {
            format!("{} · {sort_caption}", count_label(shown.len()))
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
                        quiet_label(theme, Icon::Cloud, format!("Offline · saved {when}"))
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
                        "Offline · anime stored on this computer",
                    )
                    .into_any_element(),
                ),
                None => None,
            }
        };
        let header = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap(px(20.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_TINY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_faint)
                            .child(tracked_upper(eyebrow)),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .truncate()
                            .child(heading),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_BODY))
                            .text_color(theme.text_muted)
                            .child(sub),
                    ),
            )
            .children(source_label);

        let mut body = div()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD))
            .pt(px(30.0))
            .pb(px(PAGE_PAD))
            .child(header)
            .child(div().pt(px(20.0)).pb(px(18.0)).child(filters));

        // A real error: red, with a way to try again.
        if let Some(e) = error.clone() {
            body =
                body.child(div().pb(px(18.0)).child(
                    notice_chip(theme, false, e).child(div().flex_1()).child(
                        btn_ghost(theme, "Try again").id("search-retry").on_click(
                            cx.listener(|this, _, _, cx| this.search_filters_changed(cx)),
                        ),
                    ),
                ));
        }

        if shown.is_empty() {
            if blank {
                // Nothing to search yet: offer this season and the last one.
                let today = chrono::Local::now();
                let (y, s) = current_season(
                    chrono::Datelike::year(&today),
                    chrono::Datelike::month(&today),
                );
                let (py, ps) = previous_season(y, s);
                return body.child(
                    empty_state(
                        theme,
                        Icon::Search,
                        "Search AniList",
                        "Type a title in the search box, or browse a season. Results you have \
                         seen keep working offline.",
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .pt(px(4.0))
                            .child(
                                btn_ghost(theme, format!("{} {y}", season_name(Some(s))))
                                    .id("search-browse-current")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.browse_season(y, s, cx)
                                    })),
                            )
                            .child(
                                btn_ghost(theme, format!("{} {py}", season_name(Some(ps))))
                                    .id("search-browse-previous")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.browse_season(py, ps, cx)
                                    })),
                            ),
                    ),
                );
            }
            if busy || error.is_some() {
                return body;
            }
            body = body.child(toolbar);
            if hidden_by_list {
                return body.child(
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
                                this.pages.search.list_filter = None;
                                this.save_search_session(cx);
                                cx.notify();
                            })),
                    ),
                );
            }
            let hint = if has_filters {
                "Remove a filter to widen the search."
            } else {
                "Check the spelling, or try another title."
            };
            let mut fixes = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(6.0));
            for (key, label) in removable {
                fixes = fixes.child(
                    btn_ghost(theme, label)
                        .id(ElementId::from(SharedString::from(format!(
                            "search-drop-{key}"
                        ))))
                        .gap(px(6.0))
                        .child(
                            icon(Icon::Close)
                                .size(px(10.0))
                                .text_color(theme.text_muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_search_filter(key, cx);
                        })),
                );
            }
            return body
                .child(empty_state(theme, Icon::Search, "No anime match", hint).child(fixes));
        }

        let shown_len = shown.len();
        let results = if view == ViewMode::Table {
            self.search_rows(theme, shown, cx)
        } else {
            div().flex().flex_row().flex_wrap().gap(px(24.0)).children(
                shown
                    .into_iter()
                    .map(|(a, row)| self.search_card(theme, a, row, cx)),
            )
        };
        body = body.child(toolbar).child(
            div()
                .pt(px(22.0))
                // Searching again keeps the old results, dimmed, so nothing jumps.
                .when(busy, |el| el.opacity(0.45))
                .child(results),
        );

        // Footer: how many are shown and the next page.
        let foot = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .pt(px(28.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint);
        let foot = if loading_more {
            foot.child(super::loading_row(theme, "search-more-busy", "Loading..."))
        } else if more_offline {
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
        } else if local_only {
            foot.child(quiet_label(
                theme,
                Icon::Folder,
                "Every match on this computer",
            ))
        } else if has_next {
            foot.child(format!("Showing {shown_len}")).child(
                btn_ghost(theme, format!("Load {PER_PAGE} more"))
                    .id("search-load-more")
                    .on_click(cx.listener(|this, _, _, cx| this.load_more_results(cx))),
            )
        } else {
            foot.child(if shown_len == 1 {
                "1 result".to_string()
            } else {
                format!("All {shown_len} results")
            })
        };
        body.child(foot)
    }

    /// Cards view (redesign, SRCH-03): cover with the average score and, when listed, the status
    /// and progress; format, episodes and studio under the title; ⋯ opens the context menu.
    fn search_card(
        &mut self,
        theme: &Theme,
        anime: Anime,
        row: Option<(ListGroup, u32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = anime.id;
        let title = self.state.read(cx).title_of(&anime);
        let source = self.poster_of(&anime, cx);
        let playing = super::list_library::is_playing(self.state.read(cx), id);
        let group = SharedString::from(format!("sr-card-{}", id.0));
        let meta = card_meta(&anime);
        let radius = px(CARD_W * 0.06);
        let badge_bg = grey(0).opacity(0.62);
        let cover = div()
            .relative()
            .w(px(CARD_W))
            .h(px(CARD_W * 1.5))
            .rounded(radius)
            .overflow_hidden()
            .child(poster(
                theme,
                ElementId::from(SharedString::from(format!("sr-poster-{}", id.0))),
                source,
                CARD_W,
            ))
            .when_some(anime.average_score, |el, s| {
                el.child(
                    div()
                        .absolute()
                        .top(px(7.0))
                        .left(px(if playing { 34.0 } else { 7.0 }))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .bg(badge_bg)
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(grey(255))
                        .child(format!("{s}%")),
                )
            })
            .when_some(row, |el, (g, p)| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .px(px(8.0))
                        .pt(px(20.0))
                        .pb(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(grey(0).opacity(0.0), 0.0),
                            linear_color_stop(grey(0).opacity(0.72), 1.0),
                        ))
                        .text_size(ui_size(layout::TEXT_TINY))
                        .text_color(grey(255))
                        .child(
                            div()
                                .size(px(7.0))
                                .flex_none()
                                .rounded_full()
                                .bg(group_color(theme, g, true)),
                        )
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).child(g.name()))
                        .child(div().flex_1())
                        .children(progress_text(g, p, anime.episodes)),
                )
            })
            .when(playing, |el| {
                el.child(super::list_library::playing_badge(theme))
            })
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .size(px(26.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(badge_bg)
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
                    .child(icon(Icon::More).size(px(14.0)).text_color(grey(255)))
                    .id(ElementId::from(SharedString::from(format!(
                        "sr-more-{}",
                        id.0
                    ))))
                    .tooltip(text_tooltip("Actions"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_menu(
                            ContextMenu {
                                anime: id,
                                position: window.mouse_position(),
                            },
                            cx,
                        );
                    })),
            );
        div()
            .id(ElementId::from(SharedString::from(format!("sr-{}", id.0))))
            .group(group)
            .w(px(CARD_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .pb(px(8.0))
            .cursor_pointer()
            .child(cover)
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(17.0))
                    // Two lines, always: the meta lines line up across a row.
                    .h(ui_size(34.0))
                    .overflow_hidden()
                    .child(title),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_faint)
                    .truncate()
                    .child(meta),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select(id, cx);
                this.open_details(id, cx);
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
                    );
                }),
            )
            .into_any_element()
    }

    /// List view (SRCH-02): a small cover and the native title, with sortable columns.
    fn search_rows(
        &mut self,
        theme: &Theme,
        shown: Vec<(Anime, Option<(ListGroup, u32)>)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (sort, ascending) = self.pages.search.sort_in_force();
        let text = theme.text;
        let cell = |w: f32| div().w(px(w)).flex_none().truncate();
        let mut header = div()
            .h(px(36.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint);
        for (i, (label, width, key, right)) in COLUMNS.into_iter().enumerate() {
            let active = key == Some(sort);
            let c = match width {
                Some(w) => div().w(px(w)).flex_none(),
                None => div().flex_1().min_w_0(),
            }
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .when(right, |el| el.justify_end())
            .when(active, |el| el.text_color(text))
            .child(label)
            .when(active, |el| {
                el.child(
                    icon(if ascending {
                        Icon::ChevronUp
                    } else {
                        Icon::ChevronDown
                    })
                    .size(px(10.0))
                    .text_color(text),
                )
            });
            header = header.child(match key {
                Some(k) => c
                    .cursor_pointer()
                    .hover(move |s| s.text_color(text))
                    .id(ElementId::from(SharedString::from(format!("sr-col-{i}"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.pages.search.sort_in_force().0 == k {
                            this.toggle_search_direction(cx);
                        } else {
                            this.set_search_sort(k, cx);
                        }
                    }))
                    .into_any_element(),
                None => c.into_any_element(),
            });
        }
        let mut list = div().flex().flex_col().child(header);
        for (a, row) in shown {
            let id = a.id;
            let selected = self.selected == Some(id);
            let title = self.state.read(cx).title_of(&a);
            let source = self.poster_of(&a, cx);
            let native = a.titles.native.clone();
            let line = div()
                .id(ElementId::from(SharedString::from(format!(
                    "sr-row-{}",
                    id.0
                ))))
                .py(px(7.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(hairline(0.05))
                .text_size(ui_size(layout::TEXT_BODY))
                .cursor_pointer()
                .when(selected, |el| el.bg(theme.selected_bg()))
                .when(!selected, |el| el.hover(|s| s.bg(wash(0.04))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(poster(
                            theme,
                            ElementId::from(SharedString::from(format!("sr-thumb-{}", id.0))),
                            source,
                            30.0,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(title))
                                .when(!native.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_size(ui_size(layout::TEXT_SMALL))
                                            .text_color(theme.text_faint)
                                            .child(native),
                                    )
                                }),
                        ),
                )
                .child(
                    cell(70.0)
                        .text_color(theme.text_muted)
                        .child(format_name(a.format)),
                )
                .child(
                    cell(80.0)
                        .flex()
                        .justify_end()
                        .text_color(theme.text_muted)
                        .child(episodes_label(&a)),
                )
                .child(
                    cell(110.0)
                        .text_color(theme.text_muted)
                        .child(seiton_core::format::format_season(&a.season_info(), "TBA")),
                )
                .child(
                    cell(70.0)
                        .flex()
                        .justify_end()
                        .text_color(theme.text)
                        .child(a.average_score.map_or("-".into(), |s| format!("{s}%"))),
                )
                .child(cell(140.0).child(list_cell(theme, row, a.episodes)))
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    this.select(id, cx);
                    if ev.click_count() >= 2 {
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
                        );
                    }),
                );
            list = list.child(line);
        }
        list
    }
}

/// List view columns: label, width (`None` fills), the sort a click picks, right-aligned.
const COLUMNS: [(&str, Option<f32>, Option<SearchSort>, bool); 6] = [
    ("Title", None, Some(SearchSort::Title), false),
    ("Type", Some(70.0), Some(SearchSort::Type), false),
    ("Episodes", Some(80.0), None, true),
    ("Season", Some(110.0), Some(SearchSort::Started), false),
    ("Average", Some(70.0), Some(SearchSort::Average), true),
    ("My list", Some(140.0), None, false),
];

/// The list-status control's three segments; picking a status narrows "On my list".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListSegment {
    All,
    In,
    Out,
}

impl ListSegment {
    fn of(filter: Option<ListFilter>) -> Self {
        match filter {
            None => ListSegment::All,
            Some(ListFilter::NotInList) => ListSegment::Out,
            Some(_) => ListSegment::In,
        }
    }
}

/// A filter pill (redesign): a set filter is filled, shows its value and has a clear button;
/// an unset one is a quiet label with a chevron. The caller mounts the popover when `open`.
fn pill(
    theme: &Theme,
    key: &'static str,
    label: &'static str,
    value: Option<String>,
    open: bool,
    cx: &mut Context<Shell>,
) -> Div {
    let on = value.is_some();
    let trigger = div()
        .h(px(28.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pl(px(11.0))
        .pr(px(if on { 4.0 } else { 10.0 }))
        .cursor_pointer()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(label)
        .map(|el| match value {
            Some(v) => el.child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(v),
            ),
            None => el.child(
                icon(Icon::ChevronDown)
                    .size(px(12.0))
                    .text_color(theme.text_faint),
            ),
        })
        .id(ElementId::from(SharedString::from(format!("pill-{key}"))))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_open = if this.select_open == Some(key) {
                None
            } else {
                Some(key)
            };
            cx.notify();
        }));
    let fill = if on {
        theme
            .accent
            .opacity(if theme.is_dark() { 0.14 } else { 0.09 })
    } else {
        ink(0.04)
    };
    let border = if on {
        theme.accent.opacity(0.45)
    } else if open {
        theme.border_strong
    } else {
        theme.border.opacity(0.0)
    };
    div()
        .relative()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(fill)
        .child(trigger)
        .when(on, |el| {
            el.child(
                div()
                    .mr(px(4.0))
                    .size(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(wash(0.10)))
                    .child(
                        icon(Icon::Close)
                            .size(px(10.0))
                            .text_color(theme.text_muted),
                    )
                    .id(ElementId::from(SharedString::from(format!(
                        "pill-{key}-clear"
                    ))))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.clear_pill(key, window, cx)),
                    ),
            )
        })
}

/// The last line of a filter menu.
fn esc_hint(theme: &Theme) -> Div {
    div()
        .px(px(8.0))
        .pt(px(4.0))
        .pb(px(2.0))
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(theme.text_faint)
        .child("Esc clears this filter")
}

/// A season choice in the Season menu: name and months.
fn season_tile(theme: &Theme, title: &str, months: &str, selected: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if selected {
            theme.accent.opacity(0.45)
        } else {
            theme.border
        })
        .cursor_pointer()
        .when(selected, |el| {
            el.bg(theme
                .accent
                .opacity(if theme.is_dark() { 0.14 } else { 0.09 }))
        })
        .when(!selected, |el| el.hover(|s| s.bg(wash(0.06))))
        .child(
            div()
                .text_size(ui_size(layout::TEXT_BODY))
                .text_color(theme.text)
                .child(SharedString::from(title.to_string())),
        )
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_faint)
                .child(SharedString::from(months.to_string())),
        )
}

/// One segment of the list-status control: label and count.
fn segment_button(theme: &Theme, label: &'static str, count: usize, active: bool) -> Div {
    let text = theme.text;
    div()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(if active { theme.text } else { theme.text_muted })
        .when(active, |el| el.bg(wash(0.07)))
        .when(!active, |el| el.hover(move |s| s.text_color(text)))
        .child(label)
        .child(
            div()
                .text_size(ui_size(layout::TEXT_TINY))
                .text_color(theme.text_faint)
                .child(count.to_string()),
        )
}

/// The list status cell of List view: a coloured dot, the status and progress.
fn list_cell(theme: &Theme, row: Option<(ListGroup, u32)>, episodes: Option<u32>) -> Div {
    match row {
        Some((g, p)) => div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text)
            .child(
                div()
                    .size(px(7.0))
                    .flex_none()
                    .rounded_full()
                    .bg(group_color(theme, g, false)),
            )
            .child(match progress_text(g, p, episodes) {
                Some(t) => format!("{} · {t}", g.name()),
                None => g.name().to_string(),
            }),
        None => div()
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child("Not on list"),
    }
}

/// The dot colour of a list status; `on_cover` is the dark strip over a poster.
fn group_color(theme: &Theme, group: ListGroup, on_cover: bool) -> Hsla {
    match group {
        ListGroup::Watching => theme.accent,
        ListGroup::Completed => theme.success,
        ListGroup::Dropped => theme.danger,
        ListGroup::Paused | ListGroup::Planning if on_cover => grey(190),
        ListGroup::Paused | ListGroup::Planning => theme.text_faint,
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

/// Episodes in List view: "28", "28 × 2m" for shorts, "?" when unknown.
pub fn episodes_label(anime: &Anime) -> String {
    match (anime.episodes, anime.duration) {
        (Some(e), Some(d)) if d < 10 => format!("{e} \u{d7} {d}m"),
        (Some(e), _) => e.to_string(),
        (None, _) => "?".into(),
    }
}

/// The line under a card's title: format, episodes and the main studio.
pub fn card_meta(anime: &Anime) -> String {
    let mut parts: Vec<String> = Vec::new();
    if anime.format.is_some() {
        parts.push(format_name(anime.format).to_string());
    }
    match (anime.episodes, anime.duration) {
        (Some(e), Some(d)) if d < 10 => parts.push(format!("{e} \u{d7} {d} min")),
        (Some(1), _) => parts.push("1 ep".into()),
        (Some(e), _) => parts.push(format!("{e} eps")),
        (None, _) => {}
    }
    if let Some(studio) = anime.studios.first() {
        parts.push(studio.clone());
    }
    parts.join(" \u{b7} ")
}

/// Progress shown next to a list status, for the statuses where it means something.
pub fn progress_text(group: ListGroup, progress: u32, episodes: Option<u32>) -> Option<String> {
    let counts = matches!(
        group,
        ListGroup::Watching | ListGroup::Paused | ListGroup::Dropped
    );
    (counts && progress > 0).then(|| match episodes {
        Some(total) => format!("{progress} / {total}"),
        None => progress.to_string(),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    // #98: the airing rows the Schedule page loads are found by `anime` but never shown here.
    #[test]
    fn shows_only_the_results() {
        let st = SearchState {
            results: vec![Anime::new(AnimeId(1))],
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
    fn sort_in_force_follows_text() {
        let browse = (SearchSort::Average, false);
        assert_eq!(effective_sort(false, browse, None), browse);
        // Text: relevance unless a sort was picked for it.
        assert_eq!(
            effective_sort(true, browse, None),
            (SearchSort::Relevance, true)
        );
        let picked = Some((SearchSort::Title, true));
        assert_eq!(
            effective_sort(true, browse, picked),
            (SearchSort::Title, true)
        );
        assert_eq!(effective_sort(false, browse, picked), browse);
        // Relevance never applies without text.
        assert_eq!(
            effective_sort(false, (SearchSort::Relevance, true), None),
            (SearchSort::Average, false)
        );
    }

    #[test]
    fn sort_ids_round_trip() {
        for s in SearchSort::BROWSE {
            assert_eq!(SearchSort::from_id(s.id()), s);
        }
        assert_eq!(SearchSort::from_id("relevance"), SearchSort::Average);
        assert_eq!(SearchSort::from_id("bogus"), SearchSort::Average);
    }

    #[test]
    fn list_filter_matches_and_ids() {
        use ListGroup::*;
        assert!(ListFilter::InList.matches(Some(Paused)));
        assert!(!ListFilter::InList.matches(None));
        assert!(ListFilter::NotInList.matches(None));
        assert!(ListFilter::Group(Watching).matches(Some(Watching)));
        assert!(!ListFilter::Group(Watching).matches(Some(Planning)));
        for f in ListFilter::all() {
            assert_eq!(ListFilter::from_id(&f.id()), Some(f));
        }
        assert_eq!(ListFilter::from_id(""), None);
    }

    #[test]
    fn seasonal_defaults() {
        assert_eq!(current_season(2026, 10), (2026, SeasonName::Fall));
        assert_eq!(current_season(2026, 1), (2026, SeasonName::Winter));
        // December belongs to next year's Winter.
        assert_eq!(current_season(2026, 12), (2027, SeasonName::Winter));
        let v = default_view(2026, 4);
        assert_eq!(v.year, Some(2026));
        assert_eq!(v.season, Some(SeasonName::Spring));
        assert_eq!(v.format, Some(MediaFormat::Tv));
        assert_eq!(v.view_mode, ViewMode::Cards);
        assert_eq!((v.sort.as_str(), v.sort_ascending), ("average", false));
    }

    #[test]
    fn params_carry_filters_and_sort() {
        let mut st = SearchState::default();
        st.apply_view(&default_view(2026, 10));
        assert!(st.has_criteria());
        let p = st.params(1);
        assert_eq!(p.year, Some(2026));
        assert_eq!(p.season, Some(SeasonName::Fall));
        assert_eq!(p.formats, vec![MediaFormat::Tv]);
        assert_eq!(p.adult, Some(false));
        assert_eq!(p.sort, Some(Sort::new(SortKey::AverageScore, true)));
        assert_eq!(p.per_page, PER_PAGE);

        st.query = " frieren ".into();
        st.genre = Some("Fantasy".into());
        st.tags = vec!["Elf".into()];
        st.min_score = Some(80);
        st.adult = true;
        let p = st.params(2);
        assert_eq!(p.text.as_deref(), Some("frieren"));
        assert_eq!(p.genres, vec!["Fantasy".to_string()]);
        assert_eq!(p.tags, vec!["Elf".to_string()]);
        assert_eq!(p.min_score, Some(80));
        assert_eq!(p.adult, None);
        assert_eq!(p.page, 2);
        assert_eq!(p.sort, Some(Sort::new(SortKey::SearchMatch, false)));

        // Round trip through the session.
        let mut back = SearchState::default();
        back.apply_view(&st.to_view());
        assert_eq!(back.to_view(), st.to_view());

        assert!(!SearchState::default().has_criteria());
    }

    #[test]
    fn tags_and_paging_helpers() {
        assert_eq!(
            parse_tags(" Isekai, ,elf,ISEKAI ,Time Skip"),
            vec!["Isekai", "elf", "Time Skip"]
        );
        assert!(parse_tags("  ").is_empty());
        let a = |id| Anime::new(AnimeId(id));
        let mut v = vec![a(1), a(2)];
        append_unique(&mut v, vec![a(2), a(3)]);
        assert_eq!(v.iter().map(|x| x.id.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn heading_names_the_query_or_filters() {
        let mut st = SearchState::default();
        assert_eq!(st.heading(), "All anime");
        assert_eq!(st.eyebrow(), "Browse AniList");
        st.apply_view(&default_view(2023, 10));
        assert_eq!(st.heading(), "Fall 2023 TV");
        assert_eq!(st.sort_caption(), "sorted by average, descending");
        st.genre = Some("Fantasy".into());
        st.status = Some(AiringStatus::Releasing);
        assert_eq!(st.heading(), "Fall 2023 Fantasy TV (airing)");
        st.format = None;
        st.season = None;
        assert_eq!(st.heading(), "2023 Fantasy anime (airing)");
        assert_eq!(
            st.removable_filters()
                .iter()
                .map(|(k, _)| *k)
                .collect::<Vec<_>>(),
            vec!["s-when", "s-status", "s-genre"]
        );
        st.query = "frieren".into();
        assert_eq!(st.heading(), "\u{201c}frieren\u{201d}");
        assert_eq!(st.eyebrow(), "Search AniList");
        assert_eq!(st.sort_caption(), "sorted by relevance");
        st.local_only = true;
        assert_eq!(st.eyebrow(), "Search this computer");
    }

    #[test]
    fn card_lines_and_progress() {
        let mut a = Anime::new(AnimeId(1));
        a.format = Some(MediaFormat::Tv);
        a.episodes = Some(28);
        a.duration = Some(24);
        a.studios = vec!["Madhouse".into(), "Aniplex".into()];
        assert_eq!(card_meta(&a), "TV \u{b7} 28 eps \u{b7} Madhouse");
        assert_eq!(episodes_label(&a), "28");
        a.duration = Some(2);
        assert_eq!(card_meta(&a), "TV \u{b7} 28 \u{d7} 2 min \u{b7} Madhouse");
        assert_eq!(episodes_label(&a), "28 \u{d7} 2m");
        assert_eq!(card_meta(&Anime::new(AnimeId(2))), "");
        assert_eq!(
            progress_text(ListGroup::Watching, 18, Some(28)).as_deref(),
            Some("18 / 28")
        );
        assert_eq!(
            progress_text(ListGroup::Paused, 4, None).as_deref(),
            Some("4")
        );
        assert_eq!(progress_text(ListGroup::Completed, 24, Some(24)), None);
        assert_eq!(progress_text(ListGroup::Watching, 0, Some(12)), None);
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
        assert_eq!(ListSegment::of(None), ListSegment::All);
        assert_eq!(
            ListSegment::of(Some(ListFilter::NotInList)),
            ListSegment::Out
        );
        assert_eq!(
            ListSegment::of(Some(ListFilter::Group(ListGroup::Paused))),
            ListSegment::In
        );
    }
}
