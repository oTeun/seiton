//! Search page (SRCH-01..06): AniList search from the global search box, with filters, sort,
//! List/Cards views, "Load more" paging and a local list-status filter. Results carry their
//! list state; offline falls back to cached/local results, Ctrl+Enter searches locally only.

use gpui::{
    AppContext as _, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_anilist::{GENRES, SearchParams, Sort, SortKey};
use seiton_core::format::format_name;
use seiton_core::{AiringStatus, Anime, AnimeId, ListGroup, MediaFormat, SeasonName};
use seiton_store::settings::{SearchViewState, ViewMode};
use seiton_sync::{SearchOutcome, SearchSource};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::Icon;
use seiton_ui::menu::{float, menu_list, popover_card, select_row, select_trigger};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::empty_state;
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

    pub fn label(self) -> &'static str {
        match self {
            ListFilter::InList => "In my list",
            ListFilter::NotInList => "Not in my list",
            ListFilter::Group(g) => g.name(),
        }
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
const SEASONS: [SeasonName; 4] = [
    SeasonName::Winter,
    SeasonName::Spring,
    SeasonName::Summer,
    SeasonName::Fall,
];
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
            // Went offline while paging and the page was never cached.
            st.error = Some("Offline: more results are not available.".into());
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
    /// `key` was a search filter.
    pub(crate) fn clear_search_filter(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let st = &mut self.pages.search;
        let changed = match key {
            "s-year" => st.year.take().is_some(),
            "s-season" => st.season.take().is_some(),
            "s-format" => st.format.take().is_some(),
            "s-status" => st.status.take().is_some(),
            "s-genre" => st.genre.take().is_some(),
            "s-score" => st.min_score.take().is_some(),
            "s-list" => st.list_filter.take().is_some(),
            "s-sort" => false,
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

    #[allow(clippy::too_many_arguments)] // one select = trigger + options + setter
    fn filter_select<T: Clone + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        placeholder: &'static str,
        options: Vec<(T, String)>,
        current: Option<T>,
        set: fn(&mut SearchState, Option<T>),
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.select_open == Some(key);
        let label = current
            .as_ref()
            .and_then(|c| options.iter().find(|(v, _)| v == c).map(|(_, l)| l.clone()))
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
                // Long lists (years back to 1940) scroll inside the popover.
                let mut list = menu_list(ElementId::from(SharedString::from(format!(
                    "filter-{key}-list"
                ))))
                .child(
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
                        this.search_filters_changed(cx);
                    })),
                );
                for (i, (v, l)) in options.into_iter().enumerate() {
                    let selected = current.as_ref() == Some(&v);
                    list = list.child(
                        select_row(theme, l, selected)
                            .id(ElementId::from(SharedString::from(format!(
                                "filter-{key}-{i}"
                            ))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_open = None;
                                set(&mut this.pages.search, Some(v.clone()));
                                this.search_filters_changed(cx);
                            })),
                    );
                }
                let card = popover_card(theme).w(px(170.0)).child(list);
                el.child(float(
                    ("filter-menu", key.len()),
                    card,
                    34.0,
                    Shell::dismiss_select(cx),
                ))
            })
    }

    fn search_filters(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this_year = chrono::Datelike::year(&chrono::Local::now()) as u16;
        let years: Vec<(u16, String)> = (1940..=this_year + 1)
            .rev()
            .map(|y| (y, y.to_string()))
            .collect();
        let st = &self.pages.search;
        let (year, season, format, status) = (st.year, st.season, st.format, st.status);
        let (genre, score, list_filter, adult) =
            (st.genre.clone(), st.min_score, st.list_filter, st.adult);
        let tag_input = st.tag_input.clone();
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(self.filter_select(theme, "s-year", "Year", years, year, |s, v| s.year = v, cx))
            .child(
                self.filter_select(
                    theme,
                    "s-season",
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
            .child(self.filter_select(
                theme,
                "s-status",
                "Status",
                STATUSES.iter().map(|(s, l)| (*s, l.to_string())).collect(),
                status,
                |s, v| s.status = v,
                cx,
            ))
            .child(
                self.filter_select(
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
                self.filter_select(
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
            .child(
                self.filter_select(
                    theme,
                    "s-list",
                    "List status",
                    ListFilter::all()
                        .into_iter()
                        .map(|f| (f, f.label().to_string()))
                        .collect(),
                    list_filter,
                    |s, v| s.list_filter = v,
                    cx,
                ),
            )
            .children(tag_input.map(|input| {
                div()
                    .w(px(190.0))
                    .child(seiton_ui::input::search_field(theme, &input))
            }))
            .child(
                div().w(px(130.0)).child(
                    select_trigger(
                        theme,
                        if adult {
                            "Adult: included"
                        } else {
                            "Adult: hidden"
                        },
                        false,
                    )
                    .id("filter-adult")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.search.adult = !this.pages.search.adult;
                        this.search_filters_changed(cx);
                    })),
                ),
            )
    }

    fn search_toolbar(&mut self, theme: &Theme, shown: usize, cx: &mut Context<Self>) -> Div {
        let st = &self.pages.search;
        let view = st.view;
        let (sort, ascending) = st.sort_in_force();
        let has_text = st.has_text();
        let open = self.select_open == Some("s-sort");
        let count = match (shown, st.source) {
            (_, None) => String::new(),
            (1, _) => "1 result".into(),
            (n, _) => format!("{n} results"),
        };
        let set_view = |mode: ViewMode| {
            move |this: &mut Shell, _: &ClickEvent, _: &mut Window, cx: &mut Context<Shell>| {
                if this.pages.search.view != mode {
                    this.pages.search.view = mode;
                    this.save_search_session(cx);
                    cx.notify();
                }
            }
        };
        let switcher = tab_bar()
            .child(
                tab(theme, "List", view == ViewMode::Table)
                    .id("search-view-list")
                    .on_click(cx.listener(set_view(ViewMode::Table))),
            )
            .child(
                tab(theme, "Cards", view == ViewMode::Cards)
                    .id("search-view-cards")
                    .on_click(cx.listener(set_view(ViewMode::Cards))),
            );
        let mut sorts: Vec<SearchSort> = SearchSort::BROWSE.to_vec();
        if has_text {
            sorts.insert(0, SearchSort::Relevance);
        }
        let sort_select = div()
            .relative()
            .w(px(150.0))
            .child(
                select_trigger(theme, sort.label(), open)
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
            .when(open, |el| {
                let card = popover_card(theme)
                    .w(px(150.0))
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
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(switcher)
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(count),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child("Sort"),
                    )
                    .child(sort_select)
                    .when(sort != SearchSort::Relevance, |el| {
                        el.child(
                            seiton_ui::button::icon_button(
                                theme,
                                if ascending {
                                    Icon::ChevronUp
                                } else {
                                    Icon::ChevronDown
                                },
                                true,
                            )
                            .id("search-sort-direction")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toggle_search_direction(cx)),
                            ),
                        )
                    }),
            )
    }

    pub(crate) fn search_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        self.load_search_session(cx);
        let filters = self.search_filters(theme, cx);

        // Results with their list state, after the local list-status filter.
        let st = &self.pages.search;
        let state = self.state.read(cx);
        let shown: Vec<(Anime, Option<ListGroup>)> = st
            .results
            .iter()
            .map(|a| (a.clone(), state.row(a.id).map(|r| r.entry.status.group())))
            .filter(|(_, g)| st.list_filter.is_none_or(|f| f.matches(*g)))
            .collect();
        let toolbar = self.search_toolbar(theme, shown.len(), cx);

        let st = &self.pages.search;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(
                        "Type in the search box at the top and press Enter to search AniList, \
                         or Ctrl+Enter to search only this computer.",
                    ),
            )
            .child(filters)
            .child(toolbar);
        if st.busy {
            body = body.child(super::loading_row(theme, "search-busy", "Searching..."));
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
            Some(SearchSource::Local) if st.local_only => {
                body = body.child(notice_chip(
                    theme,
                    true,
                    "Local search: titles in your list and anime stored on this computer.",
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
        if shown.is_empty() {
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
        let (view, has_next, loading_more, local_only) =
            (st.view, st.has_next, st.loading_more, st.local_only);
        let results = if view == ViewMode::Table {
            self.search_rows(theme, shown, cx)
        } else {
            self.search_cards(theme, shown, cx)
        };
        body = body.child(results);
        if has_next && !local_only {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_center()
                    .child(if loading_more {
                        super::loading_row(theme, "search-more-busy", "Loading...")
                            .into_any_element()
                    } else {
                        btn_ghost(theme, "Load more")
                            .id("search-load-more")
                            .on_click(cx.listener(|this, _, _, cx| this.load_more_results(cx)))
                            .into_any_element()
                    }),
            );
        }
        body
    }

    fn search_cards(
        &mut self,
        theme: &Theme,
        shown: Vec<(Anime, Option<ListGroup>)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let items: Vec<(AnimeId, SharedString, SharedString)> = shown
            .iter()
            .map(|(a, group)| {
                let title = self.state.read(cx).title_of(a);
                let caption = match group {
                    Some(g) => format!("In list: {}", g.name()),
                    None => format!(
                        "{} · {}",
                        format_name(a.format),
                        seiton_core::format::format_season(&a.season_info(), "TBA")
                    ),
                };
                (a.id, title, caption.into())
            })
            .collect();
        div().flex().flex_row().flex_wrap().gap(px(16.0)).children(
            items
                .into_iter()
                .map(|(id, t, c)| self.anime_card(theme, "sr", id, t, c, cx)),
        )
    }

    /// List view (SRCH-02): one row per result with its list state.
    fn search_rows(
        &mut self,
        theme: &Theme,
        shown: Vec<(Anime, Option<ListGroup>)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let cell = |w: f32| div().w(px(w)).flex_none().truncate();
        let header = div()
            .h(px(30.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint)
            .child(div().flex_1().min_w_0().child("Title"))
            .child(cell(70.0).child("Type"))
            .child(cell(60.0).child("Episodes"))
            .child(cell(110.0).child("Season"))
            .child(cell(60.0).child("Average"))
            .child(cell(100.0).child("My list"));
        let mut list = div().flex().flex_col().child(header);
        for (a, group) in shown {
            let id = a.id;
            let selected = self.selected == Some(id);
            let title = self.state.read(cx).title_of(&a);
            let row = div()
                .id(ElementId::from(SharedString::from(format!(
                    "sr-row-{}",
                    id.0
                ))))
                .h(px(36.0))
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
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    cell(70.0)
                        .text_color(theme.text_muted)
                        .child(format_name(a.format)),
                )
                .child(
                    cell(60.0)
                        .text_color(theme.text_muted)
                        .child(a.episodes.map_or("?".into(), |e| e.to_string())),
                )
                .child(
                    cell(110.0)
                        .text_color(theme.text_muted)
                        .child(seiton_core::format::format_season(&a.season_info(), "TBA")),
                )
                .child(
                    cell(60.0)
                        .text_color(theme.text_muted)
                        .child(a.average_score.map_or("-".into(), |s| format!("{s}%"))),
                )
                .child(
                    cell(100.0)
                        .text_color(if group.is_some() {
                            theme.text
                        } else {
                            theme.text_faint
                        })
                        .child(group.map_or("Not in list", |g| g.name())),
                )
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
            list = list.child(row);
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
