//! Browse page (SRCH-01..06, SEAS-02..05): one AniList season, or an AniList search over all
//! seasons, on the collection view; [`shown_season`] decides which. A season is downloaded
//! whole and cached by the sync engine (`season_cached`), so it renders offline, and is
//! filtered and sorted here. A search is filtered and sorted by AniList (the query becomes
//! `SearchParams`) and paged with "Load more"; offline it falls back to cached and local
//! results, and Ctrl+Enter searches this computer only.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Task,
    div, prelude::FluentBuilder as _, px,
};
use seiton_anilist::SearchParams;
use seiton_core::format::{format_relative_time, format_season};
use seiton_core::query::{AnimeQuery, Sort, SortKey};
use seiton_core::{Anime, AnimeId, FuzzyDate, Season, SeasonName};
use seiton_sync::{Connectivity, SearchOutcome, SearchSource, SeasonOutcome};
use seiton_ui::badge::notice_chip;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::loader::spinner;
use seiton_ui::menu::{float, menu_heading, menu_row, popover_card, select_row};
use seiton_ui::notice::{Severity, notice};
use seiton_ui::page::page_header;
use seiton_ui::tabs::tab;
use seiton_ui::theme::{Theme, ink, layout};
use seiton_ui::typography::ui_size;

use super::anime_item::Collection;
use super::collection::{
    CollectionEvent, CollectionPage, Item, PAGE_X, Shown, bar_button, evaluate, fallback_sort,
};
use super::list_library::is_next_available;
use super::{empty_state, quiet_label};
use crate::state::AppState;

/// Results per AniList page.
const PER_PAGE: u32 = 50;
/// Oldest year listed on its own in the season picker, and the oldest decade.
const FIRST_YEAR: u16 = 2010;
const FIRST_DECADE: u16 = 1960;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const SEASON_LABELS: [&str; 4] = ["Winter", "Spring", "Summer", "Fall"];

/// The season Browse shows: the one picked, unless there is text to search for. `None`:
/// AniList answers, over all seasons.
fn shown_season(picked: Option<Season>, text: &str) -> Option<Season> {
    picked.filter(|_| text.trim().is_empty())
}

/// The season picked once the filters changed: All seasons without text or filters left goes
/// back to `today`'s.
fn season_after_filters(
    picked: Option<Season>,
    text: &str,
    last_filter_gone: bool,
    today: Season,
) -> Option<Season> {
    picked.or((last_filter_gone && text.trim().is_empty()).then_some(today))
}

/// How long typing pauses before `text` is searched. One or two letters wait for Enter.
fn typing_pause(text: &str) -> Option<Duration> {
    match text.trim().chars().count() {
        0 => Some(Duration::ZERO),
        1 | 2 => None,
        _ => Some(Duration::from_millis(500)),
    }
}

/// Months a season covers: "Sep – Nov 2023", or "Dec 2023 – Feb 2024" across a new year.
fn month_span(season: Season) -> Option<String> {
    let (from, to) = season.date_range()?;
    let month = |d: &FuzzyDate| MONTHS.get(usize::from(d.month).checked_sub(1)?).copied();
    let (a, b) = (month(&from)?, month(&to)?);
    Some(if from.year == to.year {
        format!("{a} \u{2013} {b} {}", to.year)
    } else {
        format!("{a} {} \u{2013} {b} {}", from.year, to.year)
    })
}

/// Append a further page, skipping anime already shown (pages shift while paging).
fn append_unique(results: &mut Vec<Arc<Anime>>, more: Vec<Anime>) {
    for a in more {
        if !results.iter().any(|r| r.id == a.id) {
            results.push(Arc::new(a));
        }
    }
}

fn current_season() -> Season {
    Season::from_date(&AppState::today())
}

/// What Browse shows and where it comes from (owned by the collection page entity, #302).
#[derive(Default)]
pub struct BrowseState {
    /// The season picked; `None` is All seasons.
    season: Option<Season>,
    /// The text searched for. The field may be ahead of it.
    pub text: String,
    anime: Vec<Arc<Anime>>,
    /// The last thing asked for: a season, or the first page of a search.
    asked: Option<SearchParams>,
    /// `anime` answers `asked`. Until then the page keeps what it showed before.
    pub answered: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// Where the search results came from.
    source: Option<SearchSource>,
    /// The last search page loaded and whether AniList has more.
    page: u32,
    has_next: bool,
    loading_more: bool,
    /// Paging failed offline: the footer says more results need a connection.
    more_offline: bool,
    /// Ctrl+Enter's search of this computer only (SRCH-05).
    pub local_only: bool,
    /// When the season was downloaded.
    fetched_at: Option<i64>,
    /// Decade expanded in the season picker.
    decade_open: Option<u16>,
    /// Searches once typing pauses.
    typing: Option<Task<()>>,
    /// The answer on its way. Asking for something else replaces it, so no older answer can
    /// arrive after a newer one.
    request: Option<Task<()>>,
}

impl BrowseState {
    pub fn new() -> Self {
        Self {
            season: Some(current_season()),
            ..Default::default()
        }
    }

    /// Whether something follows the search results: more pages, or why there are none.
    pub fn has_footer(&self) -> bool {
        self.has_next || self.loading_more || self.more_offline
    }

    pub fn anime(&self, id: AnimeId) -> Option<&Arc<Anime>> {
        self.anime.iter().find(|a| a.id == id)
    }
}

impl CollectionPage {
    pub(crate) fn browse_season(&self) -> Option<Season> {
        shown_season(self.browse.season, &self.browse.text)
    }

    /// "Fall 2026", or "All seasons".
    pub(crate) fn season_label(&self) -> String {
        self.browse_season()
            .map_or("All seasons".into(), |s| format_season(&s, ""))
    }

    /// What Browse asks for: the whole season, or the first page of the search.
    fn browse_params(&mut self, cx: &mut Context<Self>) -> SearchParams {
        if let Some(season) = self.browse_season() {
            return SearchParams {
                season: season.name,
                year: Some(season.year),
                ..Default::default()
            };
        }
        let mut q = self.collection_query(Collection::Browse, cx);
        q.sort = q.sort_in_force(fallback_sort(Collection::Browse));
        SearchParams::from_query(&q, 1, PER_PAGE)
    }

    /// Search for `text`; empty shows the season again. Text ranks by relevance, ungrouped,
    /// and without it the sort and grouping from before come back (SRCH-02).
    fn set_browse_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.load_collection(Collection::Browse, cx);
        self.browse.typing = None;
        if self.browse.text == text {
            return;
        }
        self.browse.text = text;
        self.items.selection_mut(Collection::Browse).clear();
        let has_text = !self.browse.text.trim().is_empty();
        let v = self.views.get_mut(Collection::Browse);
        if !has_text {
            if let Some((sort, group_by)) = v.before_text.take() {
                v.query.sort = sort;
                v.group_by = group_by;
            }
        } else if v.before_text.is_none() {
            v.before_text = Some((v.query.sort, v.group_by.take()));
            v.query.sort = Sort::by(SortKey::Relevance);
        }
    }

    /// The page opened: as it was left. A season is refreshed when it is stale.
    pub(crate) fn browse_opened(&mut self, cx: &mut Context<Self>) {
        let stale = !super::is_fresh(self.browse.fetched_at, AppState::now());
        if self.browse_season().is_some() && stale && !self.browse.busy {
            self.ask(false, cx);
        } else {
            self.load_browse(cx);
        }
    }

    /// The field's text changed.
    pub(crate) fn browse_typed(&mut self, text: String, cx: &mut Context<Self>) {
        self.browse.typing = match typing_pause(&text) {
            None => None,
            Some(Duration::ZERO) => return self.search_now(text, false, cx),
            Some(pause) => Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(pause).await;
                let _ = this.update(cx, |this, cx| this.search_now(text, false, cx));
            })),
        };
    }

    /// Search for `text` at once: Enter, or Ctrl+Enter for this computer only (SRCH-05).
    pub(crate) fn search_now(&mut self, text: String, local: bool, cx: &mut Context<Self>) {
        self.set_browse_text(text, cx);
        let st = &mut self.browse;
        // Results that are not AniList's own are asked for again.
        if local || st.source.is_some_and(|s| s != SearchSource::Remote) {
            st.asked = None;
        }
        st.local_only = local;
        self.load_browse(cx);
    }

    /// Set up Browse for one filter over all seasons (the anime page's genre and tag chips).
    pub(crate) fn browse_all(
        &mut self,
        filter: impl FnOnce(&mut AnimeQuery),
        cx: &mut Context<Self>,
    ) {
        self.set_browse_text(String::new(), cx);
        self.browse.season = None;
        self.browse.local_only = false;
        let v = self.views.get_mut(Collection::Browse);
        v.filters_open = true;
        v.query.clear_filters();
        filter(&mut v.query);
    }

    /// Show `season` (SEAS-02), or All seasons. Text in the field gives way to a season.
    fn pick_season(&mut self, season: Option<Season>, cx: &mut Context<Self>) {
        self.select_open = None;
        self.items.selection_mut(Collection::Browse).clear();
        self.browse.season = season;
        self.browse.local_only = false;
        if season.is_some() {
            self.set_browse_text(String::new(), cx);
            cx.emit(CollectionEvent::ClearSearchBox { focus: false });
        }
        self.load_browse(cx);
        cx.notify();
    }

    /// The filters or the sort changed (`last_filter_gone`: to none).
    pub(crate) fn browse_query_changed(&mut self, last_filter_gone: bool, cx: &mut Context<Self>) {
        let st = &mut self.browse;
        st.season = season_after_filters(st.season, &st.text, last_filter_gone, current_season());
        self.load_browse(cx);
    }

    /// Load what the season, the text and the filters ask for, unless Browse has it already or
    /// is waiting for it.
    fn load_browse(&mut self, cx: &mut Context<Self>) {
        let params = Some(self.browse_params(cx));
        let failed = self.browse.error.is_some() && !self.browse.answered;
        if self.browse.asked != params || failed {
            self.ask(false, cx);
        }
    }

    /// Ask again; `force` (F5, Try again) passes over a fresh cache.
    pub(crate) fn ask(&mut self, force: bool, cx: &mut Context<Self>) {
        let params = self.browse_params(cx);
        let season = self.browse_season();
        let st = &mut self.browse;
        if st.asked.as_ref() != Some(&params) {
            st.answered = false;
            st.fetched_at = None;
        }
        st.asked = Some(params.clone());
        st.busy = true;
        st.error = None;
        st.source = None;
        st.has_next = false;
        st.loading_more = false;
        st.more_offline = false;
        st.request = None;
        match season {
            Some(season) => self.load_season(season, force, cx),
            None if st.local_only => {
                let found = self.state.read(cx).services.sync.search_local(&params);
                self.answer(found.map_err(|e| e.to_string()), cx, |this, out, cx| {
                    this.show_results(1, out, cx)
                });
            }
            None => self.fetch_page(params, force, cx),
        }
        cx.notify();
    }

    /// Render the cached season at once, then refresh it when stale (or `force`, F5).
    fn load_season(&mut self, season: Season, force: bool, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let sync2 = sync.clone();
        let cached = gpui_tokio::Tokio::spawn(cx, async move { sync.season_cached(season) });
        // On the runtime itself: a download goes on, and is cached, when another season is
        // picked meanwhile.
        let fresh = gpui_tokio::Tokio::handle(cx)
            .spawn(async move { sync2.refresh_season(season, force).await });
        self.browse.request = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(out)) = cached.await {
                let _ = this.update(cx, |this, cx| {
                    this.show_season(out);
                    cx.notify();
                });
            }
            let result = flatten(fresh.await);
            let _ = this.update(cx, |this, cx| {
                this.answer(result, cx, |this, out, _| this.show_season(out));
            });
        }));
    }

    fn show_season(&mut self, out: SeasonOutcome) {
        let st = &mut self.browse;
        st.anime = out.anime.into_iter().map(Arc::new).collect();
        st.fetched_at = out.fetched_at;
        st.answered = true;
        self.views.invalidate();
    }

    /// "Load more" (SRCH-01): the next page, appended.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.browse;
        let Some(asked) = st.asked.clone().filter(|_| st.has_next && !st.busy) else {
            return;
        };
        st.loading_more = true;
        st.more_offline = false;
        let page = st.page + 1;
        self.fetch_page(SearchParams { page, ..asked }, false, cx);
        cx.notify();
    }

    fn fetch_page(&mut self, params: SearchParams, force: bool, cx: &mut Context<Self>) {
        let page = params.page;
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.search(&params, force).await });
        self.browse.request = Some(cx.spawn(async move |this, cx| {
            let result = flatten(task.await);
            let _ = this.update(cx, |this, cx| {
                this.answer(result, cx, |this, out, cx| this.show_results(page, out, cx));
            });
        }));
    }

    fn show_results(&mut self, page: u32, out: SearchOutcome, cx: &mut Context<Self>) {
        self.state
            .update(cx, |s, cx| s.request_posters(out.anime.iter(), cx));
        let st = &mut self.browse;
        if page <= 1 {
            st.anime = out.anime.into_iter().map(Arc::new).collect();
            st.source = Some(out.source);
            st.answered = true;
        } else if out.source == SearchSource::Local {
            // Went offline while paging and the page was never cached: a grey footer note.
            st.more_offline = true;
            return;
        } else {
            append_unique(&mut st.anime, out.anime);
        }
        st.page = page;
        st.has_next = out.has_next_page;
        self.views.invalidate();
    }

    /// The answer to what was asked last. When a search fails (AniList's rate limit) the last
    /// results stay; another season's anime do not.
    fn answer<T>(
        &mut self,
        result: Result<T, String>,
        cx: &mut Context<Self>,
        show: impl FnOnce(&mut Self, T, &mut Context<Self>),
    ) {
        self.browse.busy = false;
        self.browse.loading_more = false;
        match result {
            Ok(out) => show(self, out, cx),
            Err(e) => {
                self.browse.error = Some(e);
                if self.browse_season().is_some() && !self.browse.answered {
                    self.browse.anime.clear();
                    self.views.invalidate();
                }
            }
        }
        cx.notify();
    }

    /// The anime with their list state. A season is filtered and sorted here. AniList did that
    /// for a search; only what it does not know is left (SRCH-01).
    pub(crate) fn browse_items(&mut self, cx: &mut Context<Self>) -> Shown {
        let q = self.collection_query(Collection::Browse, cx);
        let state = self.state.read(cx);
        let all = &self.browse.anime;
        let items = all.iter().map(|a| match state.row(a.id) {
            Some(r) => Item::Listed(r.clone()),
            None => Item::Remote(a.clone()),
        });
        let items = if self.browse_season().is_some() {
            evaluate(
                state,
                &q,
                fallback_sort(Collection::Browse),
                items.collect(),
            )
        } else {
            items
                .filter(|it| {
                    let row = state.row(it.id());
                    q.list
                        .is_none_or(|s| s.matches(row.map(|r| r.entry.status.group())))
                        && (!q.on_disk || row.is_some_and(|r| is_next_available(state, r)))
                })
                .collect()
        };
        Shown {
            items,
            total: all.len(),
        }
    }

    /// Title, the season's months, "N anime · M on your list" and how fresh they are.
    pub(crate) fn browse_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut facts: Vec<String> = self
            .browse_season()
            .and_then(month_span)
            .into_iter()
            .collect();
        let anime = &self.browse.anime;
        if self.browse.answered && !anime.is_empty() {
            let state = self.state.read(cx);
            let on_list = anime.iter().filter(|a| state.row(a.id).is_some()).count();
            let more = if self.browse.has_next { "+" } else { "" };
            facts.push(format!("{}{more} anime", anime.len()));
            facts.push(format!("{on_list} on your list"));
        }
        let status = if self.browse_season().is_some() {
            Some(self.freshness_pill(theme, cx).into_any_element())
        } else {
            self.search_status(theme, cx)
        };
        page_header("Browse")
            .summary(facts.join(" \u{b7} "))
            .action(div().children(status))
            .bottom(layout::SPACE_MD)
            .into_any_element()
    }

    /// Where the search results came from. Offline is a normal state: grey labels, never the
    /// yellow warning chip.
    fn search_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let st = &self.browse;
        if st.busy {
            let row = super::loading_row(theme, "search-busy", "Searching\u{2026}");
            return Some(row.into_any_element());
        }
        Some(match st.source? {
            SearchSource::Remote => return None,
            SearchSource::Cached { fetched_at } => {
                let when = format_relative_time(fetched_at, AppState::now(), "earlier");
                quiet_label(theme, Icon::Cloud, format!("Offline \u{b7} saved {when}"))
                    .into_any_element()
            }
            SearchSource::Local if st.local_only => btn_ghost(theme, "Search AniList")
                .id("search-go-online")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.search_now(this.browse.text.clone(), false, cx);
                }))
                .into_any_element(),
            SearchSource::Local => {
                quiet_label(theme, Icon::Offline, "Offline \u{b7} saved locally").into_any_element()
            }
        })
    }

    /// "Updated from AniList 2 hours ago"; grey "Offline · saved ..." without a network,
    /// a spinner while downloading. Clicking refreshes (F5).
    fn freshness_pill(&self, theme: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let now = AppState::now();
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let st = &self.browse;
        let (busy, fetched_at, failed) = (st.busy, st.fetched_at, st.error.is_some());
        if !offline && !busy && !failed && super::is_fresh(fetched_at, now) {
            return super::refresh_button(
                theme,
                "season-refresh",
                seiton_core::format::freshness(fetched_at, now),
            )
            .on_click(cx.listener(|this, _, _, cx| this.ask(true, cx)));
        }
        let when = fetched_at.map(|f| format_relative_time(f, now, "earlier"));
        let (glyph, label) = match (offline, busy, &when) {
            (true, _, Some(w)) => (Icon::Offline, format!("Offline · saved {w}")),
            (true, _, None) => (Icon::Offline, "Offline · not downloaded".to_string()),
            (false, true, None) => (Icon::Spinner, "Loading\u{2026}".to_string()),
            (false, true, Some(_)) => (Icon::Spinner, "Updating\u{2026}".to_string()),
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
                    .tooltip(text_tooltip("Refresh (F5)"))
                    .on_click(cx.listener(|this, _, _, cx| this.ask(true, cx)))
            })
    }

    /// SEAS-02: the season between its arrows; clicking it opens the picker.
    pub(crate) fn season_control(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "c-season";
        let shown = self.browse_season();
        let open = self.select_open == Some(KEY);
        let from = shown.unwrap_or_else(current_season);
        let step = |id: &'static str, glyph, tip, to: Season, cx: &mut Context<Self>| {
            icon_button(theme, glyph, true)
                .size(ui_size(layout::CONTROL_H))
                .id(id)
                .tooltip(text_tooltip(tip))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_season(Some(to), cx)))
        };
        let label = self.season_label();
        let picker = open.then(|| {
            float(
                "season-menu",
                self.season_picker(theme, shown, cx),
                layout::CONTROL_H + 4.0,
                CollectionPage::dismiss_select(cx),
            )
        });
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_2XS))
            .child(step(
                "season-prev",
                Icon::ChevronLeft,
                "Previous season",
                from.prev(),
                cx,
            ))
            .child(
                div()
                    .relative()
                    .child(
                        bar_button(theme, open)
                            .id("season-trigger")
                            .child(
                                div()
                                    .text_color(theme.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(
                                icon(Icon::ChevronDown)
                                    .size(px(12.0))
                                    .text_color(theme.text_faint),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_select(KEY, cx))),
                    )
                    .children(picker),
            )
            .child(step(
                "season-next",
                Icon::ChevronRight,
                "Next season",
                from.next(),
                cx,
            ))
    }

    /// All seasons, the latest seasons, per-year rows back to 2010, then decades.
    fn season_picker(
        &mut self,
        theme: &Theme,
        shown: Option<Season>,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = current_season();
        let sel = Season::selector(current, FIRST_YEAR, FIRST_DECADE);
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_2XS))
            .child(
                select_row(theme, "All seasons", shown.is_none())
                    .id("season-all")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_season(None, cx))),
            )
            .child(menu_heading(theme, "Latest"));
        for (i, s) in sel.latest.iter().copied().enumerate() {
            let mut label = format_season(&s, "");
            if s == current {
                label.push_str(" \u{b7} current");
            }
            list = list.child(
                select_row(theme, label, Some(s) == shown)
                    .id(("season-latest", i))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_season(Some(s), cx))),
            );
        }
        list = list.child(menu_heading(theme, "By year"));
        for (year, seasons) in sel.years {
            list = list.child(Self::year_chips(theme, year, seasons, shown, current, cx));
        }
        list = list.child(menu_heading(theme, "Older"));
        for (decade, years) in sel.decades {
            let expanded = self.browse.decade_open == Some(decade);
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
                        this.browse.decade_open = (!expanded).then_some(decade);
                        cx.notify();
                    })),
            );
            for year in years.into_iter().filter(|_| expanded) {
                let seasons = [
                    SeasonName::Winter,
                    SeasonName::Spring,
                    SeasonName::Summer,
                    SeasonName::Fall,
                ]
                .map(|n| Season::new(n, year))
                .to_vec();
                list = list.child(Self::year_chips(theme, year, seasons, shown, current, cx));
            }
        }
        popover_card(theme).w(px(340.0)).child(
            div()
                .id("season-menu-scroll")
                .max_h(px(420.0))
                .overflow_y_scroll()
                .child(list),
        )
    }

    /// One row of a year with its season chips (the picker).
    fn year_chips(
        theme: &Theme,
        year: u16,
        seasons: Vec<Season>,
        shown: Option<Season>,
        current: Season,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_2XS))
            .px(px(layout::SPACE_SM))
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
                tab(theme, label, Some(s) == shown)
                    .relative()
                    // Today's season carries an accent dot, like a calendar's today.
                    .when(s == current, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(3.0))
                                .size(px(4.0))
                                .rounded_full()
                                .bg(theme.accent),
                        )
                    })
                    .id(ElementId::from(SharedString::from(format!(
                        "season-pick-{}",
                        s.to_key().unwrap_or_default()
                    ))))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_season(Some(s), cx))),
            );
        }
        row
    }

    /// A real error: red, with a way to try again (SRCH-06). Offline is the grey label.
    pub(crate) fn browse_notice(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(e) = self.browse.error.clone() else {
            // Field terms no pill holds filter only local collections (LIST-13, #112).
            let terms = self.collection_query(Collection::Browse, cx).field_terms();
            return (!terms.is_empty()).then(|| {
                notice_chip(theme, true, format!("Ignored: {}", terms.join(", ")))
                    .into_any_element()
            });
        };
        let title = match self.browse_season() {
            Some(s) => format!("Could not load {}", format_season(&s, "this season")),
            None => "Could not search AniList".into(),
        };
        Some(
            notice(theme, Severity::Error, title, Some(e.into()))
                .child(
                    btn_ghost(theme, "Try again")
                        .id("browse-retry")
                        .on_click(cx.listener(|this, _, _, cx| this.ask(true, cx))),
                )
                .into_any_element(),
        )
    }

    /// Browse's own empty states: loading, failed and a season without anime (SEAS-04). `None`
    /// leaves "No anime match".
    pub(crate) fn browse_empty(
        &mut self,
        theme: &Theme,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let season = self.browse_season();
        let st = &self.browse;
        if st.busy && (total == 0 || !st.answered) {
            // The shape of what is coming instead of a spinner (MOTION.md 4.6).
            return Some(
                div()
                    .px(px(PAGE_X))
                    .child(super::card_skeleton(theme, "browse-skeleton"))
                    .into_any_element(),
            );
        }
        if total > 0 {
            return None;
        }
        if st.error.is_some() {
            // The notice holds the error and Try again (C4).
            return Some(div().into_any_element());
        }
        let season = season?;
        let label = format_season(&season, "this season");
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let (glyph, title, hint) = if offline && st.fetched_at.is_none() {
            (
                Icon::Offline,
                format!("{label} isn't saved offline"),
                "Connect to load this season.",
            )
        } else if season > current_season() {
            (Icon::Grid, "No anime announced yet".to_string(), "")
        } else {
            (Icon::Grid, format!("No anime in {label}"), "")
        };
        Some(empty_state(theme, glyph, &title, hint).into_any_element())
    }

    /// Under the search results: the next page.
    pub(crate) fn browse_footer(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.browse;
        // Full width: a list item is otherwise as wide as its content.
        let foot = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(layout::SPACE_MD))
            .pt(px(layout::SPACE_MD))
            .pb(px(PAGE_X))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_faint);
        let more = |label: &'static str, cx: &mut Context<Self>| {
            btn_ghost(theme, label)
                .id("browse-load-more")
                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
        };
        let foot = if st.loading_more {
            foot.child(super::loading_row(
                theme,
                "browse-more-busy",
                "Loading\u{2026}",
            ))
        } else if st.more_offline {
            foot.child(quiet_label(
                theme,
                Icon::Cloud,
                "Offline \u{2014} connect to load more",
            ))
            .child(more("Try again", cx))
        } else {
            foot.child(more("Load more", cx))
        };
        foot.into_any_element()
    }
}

/// The outcome of a task on the tokio runtime, its errors as text.
fn flatten<T, E: ToString, J: ToString>(result: Result<Result<T, E>, J>) -> Result<T, String> {
    result
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_or_all_seasons_asks_anilist() {
        let fall = Season::new(SeasonName::Fall, 2026);
        assert_eq!(shown_season(Some(fall), ""), Some(fall));
        assert_eq!(shown_season(Some(fall), "frieren"), None);
        // Clearing the text, blanks included, returns to the season picked.
        assert_eq!(shown_season(Some(fall), "  "), Some(fall));
        assert_eq!(shown_season(None, ""), None);
        assert_eq!(shown_season(None, "frieren"), None);
    }

    #[test]
    fn losing_the_last_filter_leaves_all_seasons() {
        let today = Season::new(SeasonName::Fall, 2026);
        let picked = Some(Season::new(SeasonName::Spring, 2020));
        assert_eq!(season_after_filters(None, "", true, today), Some(today));
        // All seasons picked by hand, a filter left, or text to search for.
        assert_eq!(season_after_filters(None, "", false, today), None);
        assert_eq!(season_after_filters(None, "frieren", true, today), None);
        assert_eq!(season_after_filters(picked, "", true, today), picked);
    }

    #[test]
    fn typing_searches_from_three_letters() {
        assert_eq!(typing_pause("  "), Some(Duration::ZERO));
        assert_eq!(typing_pause(" fr "), None);
        assert_eq!(typing_pause("fri"), Some(Duration::from_millis(500)));
        assert_eq!(
            typing_pause("\u{30ca}\u{30eb}\u{30c8}"),
            typing_pause("fri")
        );
    }

    #[test]
    fn paging_appends_new_anime_only() {
        let a = |id| Anime::new(AnimeId(id));
        let mut v = vec![Arc::new(a(1)), Arc::new(a(2))];
        append_unique(&mut v, vec![a(2), a(3)]);
        assert_eq!(v.iter().map(|x| x.id.0).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn month_spans() {
        let fall = Season::new(SeasonName::Fall, 2023);
        let winter = Season::new(SeasonName::Winter, 2024);
        assert!(month_span(fall).is_some_and(|s| s.starts_with("Sep") && s.ends_with("2023")));
        assert!(month_span(winter).is_some_and(|s| s.contains("2023") && s.ends_with("2024")));
    }
}
