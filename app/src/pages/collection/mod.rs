//! The collection view (#111): one page frame for every collection of anime (the Anime List
//! and Browse). One toolbar with the filters the source supports; virtualised cards, table
//! rows or details tiles with an optional group-by (SEAS-03); the selection with its batch bar
//! and keyboard focus (#104); empty and offline states. Each collection keeps its sort, view,
//! group-by and columns in session.json, the list its filters too.
//!
//! Pages supply what differs ([`CollectionPage::collection_items`], the header above the toolbar, their
//! own empty states and the footer); everything else is shared.

mod columns;
mod filters;
mod host;
pub(crate) mod marquee;
mod page;
mod table;

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, DispatchPhase, Div, ElementId, HitboxBehavior,
    InteractiveElement as _, IntoElement as _, ListAlignment, ListState, MouseButton,
    MouseDownEvent, ParentElement as _, PinchEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, list, point,
    prelude::FluentBuilder as _, px,
};
use seiton_core::format::format_name;
use seiton_core::preview::episodes_label;
use seiton_core::query::{
    AnimeQuery, Capabilities, GroupBy, QueryField, QueryItem, Sort, SortKey, group_items,
};
use seiton_core::{Anime, AnimeId, FuzzyDate, ListEntry, ScoreFormat, Season, TitleLanguage};
use seiton_store::settings::{ColumnState, Session, ViewMode};
use seiton_ui::anime::{CARD_W, DETAILS_W, anime_details, card_height};
use seiton_ui::button::btn_ghost;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::score::score_text;
use seiton_ui::theme::{Theme, hairline, layout};
use seiton_ui::typography::ui_size;

pub(crate) use columns::Column;
use columns::{ColumnLayout, ColumnSet};
pub(crate) use filters::{bar_button, tag_field, tool_button};
pub(crate) use page::{CollectionEvent, CollectionPage};

use super::anime_item::{Collection, ItemHost as _, ItemScope};
use super::cards::{CardHost as _, CardSpec, Foot, next_episode_day};
use super::empty_state;
use super::list_actions::{BatchInput, MenuSub};
use crate::nav::{ListTab, Page};
use crate::shell::ContextMenu;
use crate::state::{AppState, Row};

/// Base card widths for the small, medium and large card sizes (MOTION.md G2): your own anime
/// get more room for the art, pages for browsing fit more titles.
const CARD_SIZES: [(f32, f32, &str); 3] = [
    (132.0, 112.0, "Small"),
    (160.0, CARD_W, "Medium"),
    (200.0, 180.0, "Large"),
];

/// The base width of card size `size` in `c` (1, medium, for anything unknown).
fn card_base(c: Collection, size: u8) -> f32 {
    let (own, browsing, _) = CARD_SIZES
        .get(usize::from(size))
        .copied()
        .unwrap_or(CARD_SIZES[1]);
    match c {
        Collection::List | Collection::Library => own,
        Collection::Browse => browsing,
    }
}

/// Cards stretch to share a line's width so the grid has no ragged right edge (UX.md D5),
/// up to a third larger than the `base` width so posters stay sharp.
fn grid_card_width(width: f32, per_line: usize, base: f32) -> u32 {
    line_share(width, per_line, CARD_GAP)
        .clamp(base, base * 1.33)
        .floor() as u32
}

/// The width of a details tile: its share of the line, whatever that is.
fn details_width(width: f32, per_line: usize) -> u32 {
    line_share(width, per_line, DETAILS_GAP_X)
        .max(DETAILS_W)
        .floor() as u32
}

/// `width` divided over `per_line` items with `gap` between them.
fn line_share(width: f32, per_line: usize, gap: f32) -> f32 {
    let n = per_line.max(1) as f32;
    (width - gap * (n - 1.0)) / n
}

/// Ctrl+wheel or pinch travel `travel` (one wheel notch is 1) applied to card size `size`:
/// the new size once the travel reaches a whole step, and the travel left over.
fn zoom_step(size: u8, travel: f32) -> (u8, f32) {
    if travel.abs() < 1.0 {
        return (size, travel);
    }
    let next = (i16::from(size) + travel.signum() as i16).clamp(0, CARD_SIZES.len() as i16 - 1);
    (next as u8, 0.0)
}

/// The glide key of the collection lists (one shows at a time).
const LIST_SCROLL: &str = "list-scroll";

/// Page margin left and right of the header, toolbar and cards.
pub(crate) const PAGE_X: f32 = layout::PAGE_GUTTER;
/// Table rows: the checkbox column sits a little left of the page margin.
const ROW_PL: f32 = 30.0;
const CARD_GAP: f32 = 26.0;
const CARD_ROW_GAP: f32 = 32.0;
const DETAILS_GAP_X: f32 = 20.0;
const DETAILS_GAP_Y: f32 = 16.0;

/// The local list without the list scope: the Anime List's tabs choose the status (a preset
/// with counts, #111).
const LIST_CAPS: Capabilities = Capabilities {
    fields: &[
        QueryField::Text,
        QueryField::Format,
        QueryField::Status,
        QueryField::Season,
        QueryField::Genre,
        QueryField::Tag,
        QueryField::MinScore,
        QueryField::OnDisk,
    ],
    sorts: &SortKey::ALL,
};

/// A season on Browse, evaluated locally (#113): like AniList's search, but its season lists
/// hold no adult titles.
const SEASON_CAPS: Capabilities = Capabilities {
    fields: &[
        QueryField::Text,
        QueryField::List,
        QueryField::Format,
        QueryField::Status,
        QueryField::Genre,
        QueryField::Tag,
        QueryField::MinScore,
        QueryField::OnDisk,
    ],
    sorts: Capabilities::ANILIST.sorts,
};

/// One anime in a collection: a list row, or an anime the list may not hold.
#[derive(Clone)]
pub(crate) enum Item {
    Listed(Arc<Row>),
    Remote(Arc<Anime>),
}

impl Item {
    pub fn anime(&self) -> &Anime {
        match self {
            Item::Listed(r) => &r.anime,
            Item::Remote(a) => a,
        }
    }

    pub fn id(&self) -> AnimeId {
        self.anime().id
    }
}

/// What a page shows: the items after its filters, in order, and how many there were before.
pub(crate) struct Shown {
    pub items: Vec<Item>,
    pub total: usize,
}

/// What resets the scroll position when it changes.
#[derive(Clone, PartialEq)]
struct Shape {
    page: Page,
    view: ViewMode,
    per_line: usize,
    group_by: Option<GroupBy>,
    /// Browse's season.
    season: Option<Season>,
    query: AnimeQuery,
}

/// What [`ShownItems`] were built from. Browse's anime are not in it: loading them drops
/// every cache instead ([`Views::invalidate`]).
#[derive(Clone, PartialEq)]
struct ItemsKey {
    query: AnimeQuery,
    /// The list tab is the page.
    page: Page,
    group_by: Option<GroupBy>,
    /// Airing-status groups depend on the date.
    today: FuzzyDate,
    state: StateInputs,
}

/// What the items read from `AppState` (#246). Any other change to it (a toast, navigation,
/// the playback position) keeps the items.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StateInputs {
    /// The list rows, per-anime settings and library index ([`AppState::list_version`]).
    list_version: u64,
    /// Titles of anime not on the list (list rows carry theirs).
    title_language: TitleLanguage,
    /// The minimum score filter and the score sort.
    score_format: ScoreFormat,
}

impl StateInputs {
    fn of(state: &AppState) -> Self {
        Self {
            list_version: state.list_version(),
            title_language: state.title_language(),
            score_format: state.score_format(),
        }
    }
}

/// A collection's items after its query and group-by, as last built (#117).
struct ShownItems {
    key: ItemsKey,
    items: Rc<Vec<Item>>,
    /// Ids in display order, built once per cache miss so render frames never collect `Vec<AnimeId>`.
    ids: Rc<[AnimeId]>,
    /// Label and length of every group, in order; one unnamed group without a group-by.
    groups: Vec<(Option<&'static str>, usize)>,
    /// Items before the filters.
    total: usize,
}

impl ShownItems {
    /// The same anime in the same order, as the list has them now.
    fn with_list_state(
        &self,
        state: StateInputs,
        row: impl Fn(AnimeId) -> Option<Arc<Row>>,
    ) -> Self {
        let items = self.items.iter().map(|it| match row(it.id()) {
            Some(r) => Item::Listed(r),
            None => Item::Remote(Arc::new(it.anime().clone())),
        });
        Self {
            key: ItemsKey {
                state,
                ..self.key.clone()
            },
            items: Rc::new(items.collect()),
            ids: self.ids.clone(),
            groups: self.groups.clone(),
            total: self.total,
        }
    }
}

/// Cached output of [`build_lines`] so scroll/hover/poster frames never reallocate `lines`.
struct BuiltLines {
    shown: Rc<ShownItems>,
    layout: Layout,
    has_footer: bool,
    lines: Rc<Vec<Line>>,
}

/// Compact key for factors that can change the height of `Line::Top`, so `remeasure_items(0..1)`
/// only runs when the header could actually have changed height.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TopHeightKey {
    filters_open: bool,
    sidebar_shows_statuses: bool,
    width_bucket: u32,
    rem_bits: u32,
    offline: bool,
    busy: bool,
    has_error: bool,
    local_only: bool,
    list_version: u64,
}

/// Compact key for factors that can change the height of `Line::Foot`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FootHeightKey {
    has_footer: bool,
    busy: bool,
    offline: bool,
    rem_bits: u32,
}

/// Query, view and scroll state of one collection (in `PageState`).
#[derive(Default)]
pub(crate) struct CollectionView {
    /// Filters and sort. The text is the global search box's, set when drawn.
    pub query: AnimeQuery,
    pub view: ViewMode,
    pub group_by: Option<GroupBy>,
    /// Whether the toolbar shows the filter pills.
    pub filters_open: bool,
    /// The sort and grouping from before text was searched for on Browse, restored when the
    /// text goes.
    pub before_text: Option<(Sort, Option<GroupBy>)>,
    loaded: bool,
    list: Option<ListState>,
    shape: Option<Shape>,
    /// The line each shown item sits on, for the keyboard (#104).
    item_line: Vec<usize>,
    /// Index of the first item of each card or details line.
    line_start: Vec<usize>,
    /// Card width of the last frame; a change measures the lines again.
    card_w: u32,
    /// Items shown and before the filters, as last drawn.
    counts: (usize, usize),
    items: Option<Rc<ShownItems>>,
    built_lines: Option<BuiltLines>,
    top_sig: Option<TopHeightKey>,
    foot_sig: Option<FootHeightKey>,
}

/// Every collection's view, indexed like [`Collection`].
#[derive(Default)]
pub(crate) struct Views([CollectionView; 3]);

impl Views {
    pub fn get(&self, c: Collection) -> &CollectionView {
        &self.0[c.index()]
    }

    pub fn get_mut(&mut self, c: Collection) -> &mut CollectionView {
        &mut self.0[c.index()]
    }

    /// Browse's anime changed: build every collection's items again.
    /// Changes in `AppState` need no call: [`ItemsKey`] carries what the items read there.
    pub fn invalidate(&mut self) {
        for v in &mut self.0 {
            v.items = None;
            v.built_lines = None;
        }
    }
}

/// How the items are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    view: ViewMode,
    per_line: usize,
    /// The page header and toolbar scroll with the items.
    top_scrolls: bool,
    /// Card width in whole pixels: cards share the line's width (UX.md D5).
    card_w: u32,
}

/// One virtualised line.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// The page header, toolbar and notice (when they scroll with the items).
    Top,
    /// The table's column headers.
    Head,
    Group(&'static str, usize),
    Cards(Range<usize>),
    Row(usize),
    Details(Range<usize>),
    Foot,
}

/// The views a collection offers, in toolbar order: Details not on the list (FEATURES.md
/// Decisions 15).
pub(crate) fn modes(c: Collection) -> &'static [ViewMode] {
    match c {
        Collection::List => &[ViewMode::Cards, ViewMode::Table],
        Collection::Browse | Collection::Library => {
            &[ViewMode::Cards, ViewMode::Table, ViewMode::Details]
        }
    }
}

/// The view a collection opens in until the user picks another.
pub(crate) fn default_view(c: Collection) -> ViewMode {
    match c {
        Collection::List => ViewMode::Table,
        _ => ViewMode::Cards,
    }
}

fn column_set(c: Collection) -> ColumnSet {
    match c {
        Collection::List => ColumnSet::List,
        _ => ColumnSet::Remote,
    }
}

/// The sort used when the query's is not available (relevance without text).
pub(crate) fn fallback_sort(c: Collection) -> Sort {
    match c {
        Collection::List => Sort::by(SortKey::Title),
        Collection::Browse | Collection::Library => Sort::by(SortKey::Popularity),
    }
}

// ---- session ------------------------------------------------------------------------------

/// The saved view of `c`; the list's with the pre-#111 fields as fallback.
fn saved_view(c: Collection, s: &Session) -> (AnimeQuery, ViewMode, Option<GroupBy>) {
    match c {
        Collection::List => {
            let l = &s.list;
            let query = l.query.clone().unwrap_or_else(|| AnimeQuery {
                sort: Sort::new(
                    SortKey::from_id(&l.sort_column).unwrap_or(SortKey::Title),
                    l.sort_ascending,
                ),
                ..Default::default()
            });
            (query, l.view_mode, l.group_by)
        }
        Collection::Browse | Collection::Library => {
            let v = &s.browse;
            let query = AnimeQuery {
                sort: v.sort,
                ..Default::default()
            };
            (query, v.view, GroupBy::from_id(&v.group_by))
        }
    }
}

/// The saved table columns of `c`.
fn saved_columns(state: &AppState, c: Collection) -> &[ColumnState] {
    match c {
        Collection::List => &state.session.list.columns,
        Collection::Browse | Collection::Library => &state.session.browse.columns,
    }
}

fn saved_columns_mut(state: &mut AppState, c: Collection) -> &mut Vec<ColumnState> {
    match c {
        Collection::List => &mut state.session.list.columns,
        Collection::Browse | Collection::Library => &mut state.session.browse.columns,
    }
}

/// Every table column of `c` (order, visibility, width) per the session (LIST-02).
pub(crate) fn column_layout(state: &AppState, c: Collection) -> Vec<ColumnLayout> {
    columns::resolve(column_set(c), saved_columns(state, c))
}

/// What a card says about the order it stands in ("2 days ago", "Fall 2023"), empty when the
/// card shows it anyway or it is unknown.
fn sorted_by(
    c: Collection,
    sort: SortKey,
    anime: &Anime,
    entry: Option<&ListEntry>,
    now: i64,
) -> String {
    let value = table::sort_text(sort, anime, entry, now);
    match (sort, value.as_str()) {
        (_, "") | (SortKey::Type, _) => String::new(),
        // In "3 / 12" on the cover.
        (SortKey::Episodes, _) if c == Collection::List => String::new(),
        (SortKey::Episodes, _) => episodes_label(anime),
        (SortKey::Popularity, "1") => "1 user".into(),
        (SortKey::Popularity, _) => format!("{value} users"),
        (SortKey::Rewatches, "1") => "1 rewatch".into(),
        (SortKey::Rewatches, _) => format!("{value} rewatches"),
        // A note can have line breaks; the caption is one line.
        (SortKey::Notes, _) => value.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => value,
    }
}

/// "TV · 84%" under a card's title: its format and what the cards are sorted by, else its
/// score (the list) or next episode.
fn caption(
    c: Collection,
    sort: SortKey,
    anime: &Anime,
    row: Option<&Row>,
    state: &AppState,
    now: i64,
) -> String {
    let format = anime
        .format
        .map_or(String::new(), |f| format_name(Some(f)).to_string());
    let sorted = sorted_by(c, sort, anime, row.map(|r| &r.entry), now);
    let parts: Vec<String> = match c {
        _ if !sorted.is_empty() => vec![format, sorted],
        Collection::List => {
            let score = match row {
                // On the cover already.
                Some(r) if super::cards::shows_score_badge(r) => String::new(),
                Some(r) if r.entry.score > 0 => state.score_format().format_or(r.entry.score, ""),
                _ => seiton_core::score::format_average(anime.average_score, ""),
            };
            vec![format, score]
        }
        Collection::Browse | Collection::Library => vec![
            format,
            next_episode_day(anime, now).unwrap_or_else(|| episodes_label(anime)),
        ],
    };
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// Lines for `groups` (or one unnamed group) laid out per `layout`, with the line of every
/// item and the first item of every card or details line.
fn build_lines(
    groups: &[(Option<&'static str>, usize)],
    layout: Layout,
    has_footer: bool,
) -> (Vec<Line>, Vec<usize>, Vec<usize>) {
    let total_items: usize = groups.iter().map(|(_, n)| *n).sum();
    let est_lines = match layout.view {
        ViewMode::Table => total_items + groups.len() + 3,
        ViewMode::Cards | ViewMode::Details => {
            total_items.div_ceil(layout.per_line.max(1)) + groups.len() + 3
        }
    };
    let mut lines = Vec::with_capacity(est_lines);
    let mut item_line = Vec::with_capacity(total_items);
    let mut line_start = Vec::with_capacity(est_lines);
    if layout.top_scrolls {
        lines.push(Line::Top);
        if layout.view == ViewMode::Table {
            lines.push(Line::Head);
        }
    }
    let mut start = 0;
    for &(label, len) in groups {
        if let Some(label) = label {
            lines.push(Line::Group(label, len));
        }
        let end = start + len;
        match layout.view {
            ViewMode::Table => {
                for i in start..end {
                    item_line.push(lines.len());
                    line_start.push(i);
                    lines.push(Line::Row(i));
                }
            }
            ViewMode::Cards | ViewMode::Details => {
                let per = layout.per_line.max(1);
                let mut i = start;
                while i < end {
                    let to = (i + per).min(end);
                    for _ in i..to {
                        item_line.push(lines.len());
                    }
                    line_start.push(i);
                    lines.push(if layout.view == ViewMode::Cards {
                        Line::Cards(i..to)
                    } else {
                        Line::Details(i..to)
                    });
                    i = to;
                }
            }
        }
        start = end;
    }
    if has_footer {
        lines.push(Line::Foot);
    }
    (lines, item_line, line_start)
}

impl CollectionPage {
    /// Glide the list of `page` back to its top (its sidebar row clicked again).
    pub(crate) fn scroll_to_top(&mut self, page: Page, cx: &mut Context<Self>) {
        seiton_ui::scroll::glide_to("page-scroll", &self.scroll, 0.0, cx);
        if let Some(c) = Collection::of(page)
            && let Some(list) = &self.views.get(c).list
        {
            seiton_ui::scroll::glide_to(LIST_SCROLL, list, 0.0, cx);
        }
        cx.notify();
    }

    /// Where the collection list of `page` is scrolled, if `page` is a collection.
    pub(crate) fn scroll_top(&self, page: Page) -> Option<gpui::ListOffset> {
        let c = Collection::of(page)?;
        Some(self.views.get(c).list.as_ref()?.logical_scroll_top())
    }

    /// Load the saved query and view of `c` once.
    pub(crate) fn load_collection(&mut self, c: Collection, cx: &mut Context<Self>) {
        if self.views.get(c).loaded {
            return;
        }
        let (query, view, group_by) = saved_view(c, &self.state.read(cx).session);
        let v = self.views.get_mut(c);
        v.query = query;
        v.view = view;
        v.group_by = group_by;
        v.loaded = true;
    }

    /// Write the view, group-by, sort and, on the list, the filters of `c` to session.json.
    pub(crate) fn save_collection(&mut self, c: Collection, cx: &mut Context<Self>) {
        let v = self.views.get(c);
        let view = v.view;
        let (sort, group_by) = v.before_text.unwrap_or((v.query.sort, v.group_by));
        let mut query = v.query.clone();
        self.state.update(cx, |s, _| {
            match c {
                Collection::List => {
                    // The text belongs to the search box (NAV-05); the list's tab is the page.
                    query.text.clear();
                    query.list = None;
                    let l = &mut s.session.list;
                    l.sort_column = sort.key.id().into();
                    l.sort_ascending = sort.ascending;
                    l.view_mode = view;
                    l.group_by = group_by;
                    l.query = Some(query);
                }
                Collection::Browse | Collection::Library => {
                    let v = &mut s.session.browse;
                    v.view = view;
                    v.group_by = group_by.map_or("", GroupBy::id).into();
                    v.sort = sort;
                }
            }
            s.save_session();
        });
    }

    /// Change the query of `c`: the selection goes, the session is saved and Browse asks
    /// AniList again when it is searching (#104, #112).
    pub(crate) fn update_query(
        &mut self,
        c: Collection,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut AnimeQuery),
    ) {
        self.load_collection(c, cx);
        let v = self.views.get_mut(c);
        let before = v.query.clone();
        f(&mut v.query);
        if v.query == before {
            cx.notify();
            return;
        }
        self.items.selection_mut(c).clear();
        self.save_collection(c, cx);
        if c == Collection::Browse {
            self.load_browse(cx);
        }
        cx.notify();
    }

    /// Set the view mode of `c`.
    fn set_view(&mut self, c: Collection, view: ViewMode, cx: &mut Context<Self>) {
        let v = self.views.get_mut(c);
        if v.view != view {
            v.view = view;
            self.save_collection(c, cx);
            cx.notify();
        }
    }

    fn set_group_by(&mut self, c: Collection, group_by: Option<GroupBy>, cx: &mut Context<Self>) {
        let v = self.views.get_mut(c);
        if v.group_by != group_by {
            v.group_by = group_by;
            self.save_collection(c, cx);
            cx.notify();
        }
    }

    /// A header click or the sort menu: the same key flips the direction, a new one uses its
    /// default (LIST-03).
    pub(crate) fn set_sort_key(&mut self, c: Collection, key: SortKey, cx: &mut Context<Self>) {
        let current = self.sort_in_force(c);
        self.update_query(c, cx, |q| {
            q.sort = if current.key == key {
                Sort::new(key, !current.ascending)
            } else {
                Sort::by(key)
            };
        });
    }

    /// The sort applied to `c` right now.
    pub(crate) fn sort_in_force(&self, c: Collection) -> Sort {
        let mut q = self.views.get(c).query.clone();
        q.text = self.collection_text(c);
        q.sort_in_force(fallback_sort(c))
    }

    /// What `c` supports.
    pub(crate) fn caps(&self, c: Collection) -> Capabilities {
        match c {
            Collection::List => LIST_CAPS,
            Collection::Browse if self.browse_season().is_none() => Capabilities::ANILIST,
            Collection::Browse | Collection::Library => SEASON_CAPS,
        }
    }

    /// The text of the global search box as `c` uses it: live on the list, once it is
    /// searched for on Browse.
    pub(crate) fn collection_text(&self, c: Collection) -> String {
        match c {
            Collection::Browse => self.browse.text.clone(),
            _ => self.filter.to_string(),
        }
    }

    /// The query of `c` with the search box's text.
    pub(crate) fn collection_query(&mut self, c: Collection, cx: &mut Context<Self>) -> AnimeQuery {
        self.load_collection(c, cx);
        let mut q = self.views.get(c).query.clone();
        q.text = self.collection_text(c);
        q
    }

    /// Cards (or details tiles) per line in the content width.
    fn per_line(
        &self,
        c: Collection,
        view: ViewMode,
        window: &Window,
        cx: &Context<Self>,
    ) -> usize {
        let (w, gap) = match view {
            ViewMode::Cards => (card_base(c, self.card_size(c, cx)), CARD_GAP),
            ViewMode::Details => (DETAILS_W, DETAILS_GAP_X),
            ViewMode::Table => return 1,
        };
        let width = self.content_width(window, cx);
        ((width + gap) / (w + gap)).floor().max(1.0) as usize
    }

    /// The card size of `c` (MOTION.md G2).
    fn card_size(&self, c: Collection, cx: &Context<Self>) -> u8 {
        let sizes = &self.state.read(cx).session.card_sizes;
        sizes.get(c.surface()).copied().unwrap_or(1)
    }

    /// Ctrl+wheel or pinch travel over `c`'s card grid: a whole step changes the card size,
    /// saves it and names it in a toast.
    fn zoom_cards(&mut self, c: Collection, travel: f32, cx: &mut Context<Self>) {
        let size = self.card_size(c, cx);
        let (next, left) = zoom_step(size, self.zoom_travel + travel);
        self.zoom_travel = left;
        if next == size {
            return;
        }
        self.state.update(cx, |s, _| {
            s.session.card_sizes.insert(c.surface().to_string(), next);
            s.save_session();
            s.flash(format!("Cards: {}", CARD_SIZES[usize::from(next)].2), false);
        });
        cx.notify();
    }

    /// G2 (MOTION.md 5): Ctrl+wheel with a mouse or a pinch on a touchpad over a card grid
    /// steps its card size. Ctrl+= / Ctrl+- stay the episode keys.
    fn density_gesture(&self, c: Collection, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let (wheel_weak, wheel_hitbox) = (weak.clone(), hitbox.clone());
                window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, window, cx| {
                    let m = ev.modifiers;
                    if phase != DispatchPhase::Capture
                        || !(m.control || m.platform)
                        || !wheel_hitbox.is_hovered(window)
                    {
                        return;
                    }
                    cx.stop_propagation();
                    let travel = match ev.delta {
                        ScrollDelta::Lines(l) => l.y,
                        ScrollDelta::Pixels(p) => f32::from(p.y) / 60.0,
                    };
                    let _ = wheel_weak.update(cx, |this, cx| this.zoom_cards(c, travel, cx));
                });
                window.on_mouse_event(move |ev: &PinchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.is_hovered(window) {
                        return;
                    }
                    cx.stop_propagation();
                    // A 20 % pinch is one step.
                    let _ = weak.update(cx, |this, cx| this.zoom_cards(c, ev.delta * 5.0, cx));
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// The width inside the page gutters.
    fn content_width(&self, window: &Window, cx: &Context<Self>) -> f32 {
        let sidebar = self.sidebar_rest_width(window, cx).max(8.0);
        f32::from(window.viewport_size().width) - sidebar - 10.0 - 2.0 * PAGE_X
    }

    /// What `c` shows, filtered, sorted and grouped (SEAS-03) in display order. Kept until
    /// its inputs change: a hover draws the page again, and redoing this for every item of a
    /// big list then costs frames (#117).
    fn shown_items(
        &mut self,
        c: Collection,
        page: Page,
        group_by: Option<GroupBy>,
        cx: &mut Context<Self>,
    ) -> Rc<ShownItems> {
        let key = ItemsKey {
            query: self.collection_query(c, cx),
            page,
            group_by,
            today: seiton_core::jst_today(AppState::now()),
            state: StateInputs::of(self.state.read(cx)),
        };
        // Until AniList answers, Browse keeps the anime it showed, with their list state.
        let waiting = c == Collection::Browse && !self.browse.answered;
        if let Some(cached) = self.views.get(c).items.clone() {
            if cached.key == key || (waiting && cached.key.state == key.state) {
                return cached;
            }
            if waiting {
                let state = self.state.read(cx);
                let shown = Rc::new(cached.with_list_state(key.state, |id| state.row(id).cloned()));
                self.views.get_mut(c).items = Some(shown.clone());
                return shown;
            }
        }
        let Shown { items, total } = self.collection_items(c, cx);
        let (items, groups) = match group_by {
            Some(by) => {
                let state = self.state.read(cx);
                let grouped = group_items(items, by, &key.today, |it: &Item| {
                    let group = match it {
                        Item::Listed(r) => Some(r.entry.status.group()),
                        Item::Remote(a) => state.row(a.id).map(|r| r.entry.status.group()),
                    };
                    (it.anime(), group)
                });
                let mut flat = Vec::new();
                let mut groups = Vec::new();
                for (label, group) in grouped {
                    groups.push((Some(label), group.len()));
                    flat.extend(group);
                }
                (flat, groups)
            }
            None => {
                let n = items.len();
                (items, vec![(None, n)])
            }
        };
        let ids: Rc<[AnimeId]> = items.iter().map(Item::id).collect();
        let shown = Rc::new(ShownItems {
            key,
            items: Rc::new(items),
            ids,
            groups,
            total,
        });
        self.views.get_mut(c).items = Some(shown.clone());
        shown
    }

    /// The whole collection page of `c` (#111).
    pub(crate) fn collection_page(
        &mut self,
        c: Collection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.load_collection(c, cx);
        let theme = Theme::of(cx).clone();
        let page = self.state.read(cx).page();
        let (view, group_by) = {
            let v = self.views.get(c);
            (v.view, effective_group_by(c, page, v.group_by))
        };
        let shown = self.shown_items(c, page, group_by, cx);
        let items = shown.items.clone();
        self.views.get_mut(c).counts = (items.len(), shown.total);
        let view = if modes(c).contains(&view) {
            view
        } else {
            default_view(c)
        };
        let per_line = self.per_line(c, view, window, cx);
        let width = self.content_width(window, cx);
        let layout = Layout {
            view,
            per_line,
            card_w: if view == ViewMode::Details {
                details_width(width, per_line)
            } else {
                grid_card_width(width, per_line, card_base(c, self.card_size(c, cx)))
            },
            // Every collection's header scrolls away with the items (UX.md D1).
            top_scrolls: true,
        };

        let keyboard_per_line = if view == ViewMode::Table {
            1
        } else {
            layout.per_line
        };
        self.items
            .set_order_rc(c, shown.ids.clone(), keyboard_per_line);

        let empty = items.is_empty();
        let body = if empty {
            self.empty_body(c, shown.total, layout, &theme, window, cx)
        } else {
            let shape = Shape {
                page,
                view,
                per_line: layout.per_line,
                group_by,
                season: self.browse_season().filter(|_| c == Collection::Browse),
                query: self.collection_query(c, cx),
            };
            self.items_body(c, &shown, shape, layout, window, cx)
        };

        let selected = self.items.selected(c);
        let mut page_el = div().size_full().relative().flex().flex_col();
        if !layout.top_scrolls {
            page_el = page_el.child(self.collection_top(c, layout, window, cx));
            if view == ViewMode::Table && !empty {
                page_el = page_el.child(self.table_header(c, &theme, cx));
            }
        }
        let compact = self.compact_bar(c, &theme, view, empty, cx);
        page_el
            .child(div().flex_1().min_h_0().child(body))
            .children(compact)
            .when(!selected.is_empty(), |el| {
                el.child(self.batch_bar(c, &theme, selected, cx))
            })
            .into_any_element()
    }

    /// Nothing to show: the header, the page's empty state (or No anime match) and, when
    /// loaded results are all hidden, the footer that offers the next page.
    fn empty_body(
        &mut self,
        c: Collection,
        total: usize,
        layout: Layout,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let empty_el = self
            .collection_empty(c, total, cx)
            .unwrap_or_else(|| self.no_match(c, total, theme, cx));
        let mut col = div().flex().flex_col();
        if layout.top_scrolls {
            col = col.child(self.collection_top(c, layout, window, cx));
        }
        col = col.child(empty_el);
        // Loaded results the list scope hides all of: the footer still offers the next
        // page, which may match.
        if self.collection_has_footer(c)
            && let Some(foot) = self.collection_footer(c, theme, cx)
        {
            col = col.child(foot);
        }
        seiton_ui::scroll::scroll_column("page-scroll", &self.scroll, col).into_any_element()
    }

    /// The virtualised lines of `shown`, with the card grid's zoom and marquee gestures.
    fn items_body(
        &mut self,
        c: Collection,
        shown: &Rc<ShownItems>,
        shape: Shape,
        layout: Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_footer = self.collection_has_footer(c);
        let top_sig = self.top_height_key(c, window, cx);
        let foot_sig = FootHeightKey {
            has_footer,
            busy: self.collection_busy(c),
            offline: self.state.read(cx).connectivity == seiton_sync::Connectivity::Offline,
            rem_bits: f32::from(window.rem_size()).to_bits(),
        };
        let lines = {
            let v = self.views.get_mut(c);
            let hit = v.built_lines.as_ref().filter(|b| {
                Rc::ptr_eq(&b.shown, shown) && b.layout == layout && b.has_footer == has_footer
            });
            if let Some(b) = hit {
                b.lines.clone()
            } else {
                let (built, item_line, line_start) = build_lines(&shown.groups, layout, has_footer);
                let lines = Rc::new(built);
                v.item_line = item_line;
                v.line_start = line_start;
                v.built_lines = Some(BuiltLines {
                    shown: shown.clone(),
                    layout,
                    has_footer,
                    lines: lines.clone(),
                });
                lines
            }
        };
        let state = self.sync_list(c, shape, lines.len(), layout, has_footer, top_sig, foot_sig);
        self.views.get_mut(c).card_w = layout.card_w;
        let items = shown.items.clone();
        let busy = self.collection_busy(c);
        let now = AppState::now();
        let table_columns: Rc<[(Column, f32)]> = if layout.view == ViewMode::Table {
            columns::visible(&column_layout(self.state.read(cx), c)).into()
        } else {
            Rc::from([])
        };
        div()
            .relative()
            .size_full()
            .child(
                list(
                    state.clone(),
                    cx.processor(move |this, ix: usize, window, cx| match lines.get(ix) {
                        Some(line) => this.collection_line(
                            c,
                            line,
                            &items,
                            layout,
                            busy,
                            &table_columns,
                            now,
                            window,
                            cx,
                        ),
                        None => div().into_any_element(),
                    }),
                )
                .size_full(),
            )
            .child(seiton_ui::scroll::smooth_wheel(LIST_SCROLL, state.clone()))
            .when(layout.view == ViewMode::Cards, |el| {
                // G5: drag on empty grid space to select (MOTION.md 5).
                el.child(self.density_gesture(c, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev, _, cx| this.marquee_down(c, ev, cx)),
                    )
                    .on_mouse_move(cx.listener(|this, ev, _, cx| this.marquee_move(ev, cx)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| this.marquee_up(ev, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, ev, _, cx| this.marquee_up(ev, cx)),
                    )
                    .children(self.marquee_rect(
                        c,
                        state.viewport_bounds().origin,
                        &Theme::of(cx).clone(),
                    ))
            })
            .into_any_element()
    }

    fn top_height_key(&self, c: Collection, window: &Window, cx: &Context<Self>) -> TopHeightKey {
        let s = self.state.read(cx);
        let width_bucket = (self.content_width(window, cx) / 16.0).round().max(0.0) as u32;
        let browse = c == Collection::Browse;
        TopHeightKey {
            filters_open: self.views.get(c).filters_open,
            sidebar_shows_statuses: c == Collection::List
                && self.sidebar_shows_statuses(window, cx),
            width_bucket,
            rem_bits: f32::from(window.rem_size()).to_bits(),
            offline: s.connectivity == seiton_sync::Connectivity::Offline,
            busy: browse && self.browse.busy,
            has_error: browse && self.browse.error.is_some(),
            local_only: browse && self.browse.local_only,
            list_version: if c == Collection::List {
                s.list_version()
            } else {
                0
            },
        }
    }

    /// The list state of `c` for `count` lines: reset (and put back where Back or Forward
    /// left it) when the shape changed, else grown or shrunk in place.
    #[allow(clippy::too_many_arguments)]
    fn sync_list(
        &mut self,
        c: Collection,
        shape: Shape,
        count: usize,
        layout: Layout,
        has_footer: bool,
        top_sig: TopHeightKey,
        foot_sig: FootHeightKey,
    ) -> ListState {
        let restore = self.list_restore.take().filter(|(p, _)| *p == shape.page);
        let v = self.views.get_mut(c);
        let state = v
            .list
            .get_or_insert_with(|| ListState::new(0, ListAlignment::Top, px(600.0)))
            .clone();
        if v.shape.as_ref() != Some(&shape) {
            state.reset(count);
            v.shape = Some(shape);
            v.top_sig = Some(top_sig);
            v.foot_sig = Some(foot_sig);
            // Back or Forward to this page: where it was left (UX.md N3).
            if let Some((_, top)) = restore {
                state.scroll_to(top);
            }
        } else {
            if v.card_w != layout.card_w {
                state.remeasure();
            }
            let old = state.item_count();
            if count > old {
                state.splice(old..old, count - old);
            } else if count < old {
                state.splice(count..old, 0);
            }
            // Remeasure header/footer only when something that can change their height changed.
            if layout.top_scrolls && v.top_sig != Some(top_sig) {
                v.top_sig = Some(top_sig);
                if count > 0 {
                    state.remeasure_items(0..1);
                }
            }
            if v.foot_sig != Some(foot_sig) {
                v.foot_sig = Some(foot_sig);
                if has_footer && count > 0 {
                    state.remeasure_items(count - 1..count);
                }
            }
        }
        state
    }

    /// Once the header has scrolled away: a 44 px bar with the title, counts, active filters
    /// and the view switch, and the table's column header (UX.md D1, the large title that
    /// collapses).
    fn compact_bar(
        &mut self,
        c: Collection,
        theme: &Theme,
        view: ViewMode,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let top = self.views.get(c).list.as_ref()?.logical_scroll_top();
        if empty || top.item_ix == 0 {
            return None;
        }
        let page = self.state.read(cx).page();
        let title: SharedString = match page {
            Page::AnimeList(ListTab::All) => "All anime".into(),
            Page::AnimeList(tab) => tab.name().into(),
            _ => self.season_label().into(),
        };
        let (shown, _) = self.collection_counts(c);
        let q = self.collection_query(c, cx);
        let filters = q.removable(&self.caps(c)).len();
        let switch = self.view_switch(c, theme, view, "compact-view", cx);
        let to_top = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(list) = &this.views.get(c).list {
                seiton_ui::scroll::glide_to(LIST_SCROLL, list, 0.0, cx);
            }
            cx.notify();
        };
        let row = div()
            .h(px(layout::COMPACT_BAR_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .px(px(PAGE_X))
            .child(
                div()
                    .id("compact-title")
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_TITLE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title)
                    .tooltip(text_tooltip("Back to top"))
                    .on_click(cx.listener(move |this, _, _, cx| to_top(this, cx))),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(format!("{shown} shown")),
            )
            .when(filters > 0, |el| {
                el.child(
                    seiton_ui::button::btn_ghost(theme, format!("Filters {filters}"))
                        .id("compact-filters")
                        .tooltip(text_tooltip("Show filters"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.views.get_mut(c).filters_open = true;
                            to_top(this, cx);
                        })),
                )
            })
            .child(div().flex_1())
            .child(switch);
        let mut bar_el = div()
            .flex()
            .flex_col()
            .bg(theme.panel())
            .border_b_1()
            .border_color(theme.border)
            .occlude()
            .child(row);
        // The column header goes with it once its own line has scrolled away too.
        if view == ViewMode::Table && top.item_ix >= 2 {
            bar_el = bar_el.child(self.table_header(c, theme, cx));
        }
        // `arrive` moves its element relatively, so it wraps the bar, not the anchor.
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(seiton_ui::motion::arrive(
                    ("compact-bar", c.index()),
                    bar_el,
                ))
                .into_any_element(),
        )
    }

    /// The page header, toolbar and notice of `c`.
    fn collection_top(
        &mut self,
        c: Collection,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let header = match c {
            Collection::List => self.list_header(&theme, window, cx),
            _ => self.browse_header(&theme, cx),
        };
        let toolbar = self.collection_toolbar(c, &theme, layout.view, cx);
        let notice = self.collection_notice(c, &theme, cx);
        // Full width: as a list item it is otherwise measured at its widest, and the filter
        // pills would never wrap.
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(header)
            .child(toolbar)
            .children(notice.map(|n| div().px(px(PAGE_X)).pb(px(14.0)).child(n)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)] // one line = its kind, the items and how they lay out
    #[allow(clippy::too_many_arguments)]
    fn collection_line(
        &mut self,
        c: Collection,
        line: &Line,
        items: &[Item],
        layout: Layout,
        busy: bool,
        table_columns: &[(Column, f32)],
        now: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let dim = |el: Div| el.when(busy, |el| el.opacity(0.45));
        match line {
            Line::Top => self.collection_top(c, layout, window, cx),
            Line::Head => self.table_header(c, &theme, cx).into_any_element(),
            Line::Group(label, n) => div()
                .px(px(PAGE_X))
                .pt(px(20.0))
                .pb(px(14.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(super::section_title(&theme, label))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(theme.text_faint)
                        .child(n.to_string()),
                )
                .into_any_element(),
            Line::Cards(range) => {
                dim(self.card_line(c, range, items, layout, &theme, cx)).into_any_element()
            }
            Line::Row(i) => {
                let row = self.collection_row(c, &theme, &items[*i], table_columns, now, cx);
                dim(div().child(row)).into_any_element()
            }
            Line::Details(range) => {
                dim(self.details_line(c, range, items, layout, &theme, cx)).into_any_element()
            }
            Line::Foot => self
                .collection_footer(c, &theme, cx)
                .unwrap_or_else(|| div().into_any_element()),
        }
    }

    /// A line of cards; they stagger in on the collection's first load (MOTION.md 4.11).
    fn card_line(
        &mut self,
        c: Collection,
        range: &Range<usize>,
        items: &[Item],
        layout: Layout,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let now = AppState::now();
        let sort = self.sort_in_force(c).key;
        let entrance = self.first_load(c.surface());
        let start = range.start;
        let cards: Vec<AnyElement> = items[range.clone()]
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let caption = {
                    let state = self.state.read(cx);
                    let row = match it {
                        Item::Listed(r) => Some(r.clone()),
                        Item::Remote(a) => state.row(a.id).cloned(),
                    };
                    caption(c, sort, it.anime(), row.as_deref(), state, now)
                };
                let spec = CardSpec {
                    key: "card",
                    width: layout.card_w as f32,
                    caption: caption.into(),
                    foot: if c == Collection::List {
                        Foot::Progress
                    } else {
                        Foot::Status
                    },
                    steps: c == Collection::List,
                };
                let card = self.anime_card_item(theme, it.anime(), &spec, ItemScope::In(c), cx);
                if entrance {
                    let id = ElementId::NamedInteger("card-in".into(), it.anime().id.0 as u64);
                    seiton_ui::motion::stagger_in(id, start + i, card)
                } else {
                    card
                }
            })
            .collect();
        div()
            .w_full()
            .h(px(card_height(layout.card_w as f32) + CARD_ROW_GAP))
            .px(px(PAGE_X))
            .flex()
            .flex_row()
            .gap(px(CARD_GAP))
            .children(cards)
    }

    /// A line of details tiles (SEAS-04).
    fn details_line(
        &mut self,
        c: Collection,
        range: &Range<usize>,
        items: &[Item],
        layout: Layout,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let tiles: Vec<AnyElement> = items[range.clone()]
            .iter()
            .map(|it| {
                let id = it.id();
                let m = self.details_model(it.anime(), "details", ItemScope::In(c), cx);
                let check = Self::check_slot(theme, id, c, m.state.checked, false, cx);
                let preview = self.preview_fn(id, cx);
                Self::item_events(
                    anime_details(theme, &m, layout.card_w as f32, Some(check), Some(preview)),
                    id,
                    ItemScope::In(c),
                    cx,
                )
                .into_any_element()
            })
            .collect();
        div()
            .w_full()
            .px(px(PAGE_X))
            .pb(px(DETAILS_GAP_Y))
            .flex()
            .flex_row()
            .gap(px(DETAILS_GAP_X))
            .children(tiles)
    }

    /// "No anime match": the filters a click drops, and the text (#111).
    fn no_match(
        &mut self,
        c: Collection,
        total: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.collection_query(c, cx);
        let removable = query.removable(&self.caps(c));
        // AniList has more: only the list scope or On disk hides what it found.
        let title = if total > 0 && c == Collection::Browse && self.browse_season().is_none() {
            format!("All {total} hidden by filters")
        } else {
            "No anime match".into()
        };
        let has_text = query.has_text();
        let hint = if !removable.is_empty() || !has_text {
            ""
        } else if c == Collection::List {
            "Press Enter to search AniList instead."
        } else {
            "Check the spelling, or try another title."
        };
        let mut fixes = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(6.0));
        for (i, (field, label)) in removable.into_iter().enumerate() {
            let value = label
                .split_once(": ")
                .map(|(_, v)| v.to_string())
                .unwrap_or_default();
            fixes = fixes.child(
                btn_ghost(theme, label)
                    .id(ElementId::NamedInteger("drop-filter".into(), i as u64))
                    .gap(px(6.0))
                    .child(
                        icon(Icon::Close)
                            .size(px(10.0))
                            .text_color(theme.text_muted),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_query(c, cx, |q| match field {
                            QueryField::Genre => q.clear_genre(&value),
                            QueryField::Tag => q.clear_tag(&value),
                            f => q.clear(f),
                        });
                    })),
            );
        }
        if has_text {
            fixes = fixes.child(
                btn_ghost(
                    theme,
                    format!("Clear \u{201c}{}\u{201d}", query.text.trim()),
                )
                .id("drop-text")
                .on_click(cx.listener(|this, _, _, cx| this.clear_search_box(cx))),
            );
        }
        empty_state(theme, Icon::Search, &title, hint)
            .child(fixes)
            .into_any_element()
    }

    /// The floating batch bar (MEDIA-06) while anything is selected: Status, Score and
    /// Episode open the batch edit menus at the button, More opens the batch menu.
    fn batch_bar(
        &mut self,
        c: Collection,
        theme: &Theme,
        ids: Vec<AnimeId>,
        cx: &mut Context<Self>,
    ) -> Div {
        let first = ids[0];
        let menu_button = |key, label, sub, cx: &mut Context<Self>| {
            Self::batch_menu_button(theme, key, label, sub, first, cx)
        };
        let separator = || div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(hairline(0.10));
        let any_listed = {
            let state = self.state.read(cx);
            ids.iter().any(|id| state.row(*id).is_some())
        };
        let episode_ids = ids.clone();
        let summary = self.selection_summary(&ids, cx);
        let bar = div()
            .id("selection-bar")
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .py(px(5.0))
            .rounded(px(layout::CARD_RADIUS))
            .bg(theme.float_bg())
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .child(
                div()
                    .mr(px(8.0))
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(score_text(theme, summary)),
            )
            .child(menu_button(
                "batch-bar-status",
                Some(if any_listed { "Status" } else { "Add to list" }),
                Some(MenuSub::BatchStatus),
                cx,
            ))
            .when(any_listed, |el| {
                el.child(menu_button(
                    "batch-bar-score",
                    Some("Score"),
                    Some(MenuSub::BatchScore),
                    cx,
                ))
                .child(
                    tool_button(theme, false)
                        .id("batch-bar-episode")
                        .text_color(theme.text)
                        .child("Progress\u{2026}")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(CollectionEvent::OpenBatchInput(
                                BatchInput::Episode,
                                episode_ids.clone(),
                            ));
                        })),
                )
            })
            .child(menu_button("batch-bar-more", None, None, cx))
            .child(separator())
            .child(
                tool_button(theme, false)
                    .id("batch-bar-clear")
                    .child(icon(Icon::Close).size(px(12.0)))
                    .child("Clear")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.items.selection_mut(c).clear();
                        cx.notify();
                    })),
            );
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(18.0))
            .flex()
            .flex_row()
            .justify_center()
            .child(bar)
    }

    /// A batch bar button that opens the Shell's context menu at itself, straight into `sub`
    /// (More: the batch menu's root).
    fn batch_menu_button(
        theme: &Theme,
        key: &'static str,
        label: Option<&'static str>,
        sub: Option<MenuSub>,
        first: AnimeId,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        tool_button(theme, false)
            .id(key)
            .text_color(theme.text)
            .when_some(label, |el, l| {
                el.child(l).child(
                    icon(Icon::ChevronDown)
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                )
            })
            .when(label.is_none(), |el| {
                el.child(icon(Icon::More).size(px(14.0)).text_color(theme.text_muted))
                    .tooltip(text_tooltip("More"))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    // The Shell's context menu, as just this list.
                    this.open_menu_at(
                        ContextMenu {
                            anime: first,
                            position: ev.position,
                        },
                        sub,
                        cx,
                    );
                }),
            )
    }

    /// NAV-06: the selection summary, from the listed entries among the selected.
    fn selection_summary(&self, ids: &[AnimeId], cx: &App) -> String {
        let state = self.state.read(cx);
        let entries: Vec<(u32, u8)> = ids
            .iter()
            .filter_map(|id| state.row(*id))
            .map(|r| (r.entry.progress, r.entry.score))
            .collect();
        seiton_core::selection::selection_summary(ids.len(), &entries, state.score_format())
    }

    /// Scroll the line of item `index` of `c` into view (#104 arrow keys).
    pub(crate) fn reveal_focus(&mut self, c: Collection, index: usize) {
        let v = self.views.get(c);
        if let (Some(list), Some(&line)) = (&v.list, v.item_line.get(index)) {
            list.scroll_to_reveal_item(line);
        }
    }

    /// Where Shift+F10 opens the menu of item `index`: inside its card or row, else `None`.
    pub(crate) fn item_position(&self, c: Collection, index: usize) -> Option<Point<Pixels>> {
        let v = self.views.get(c);
        let line = *v.item_line.get(index)?;
        let bounds = v.list.as_ref()?.bounds_for_item(line)?;
        let x = match v.view {
            ViewMode::Table => PAGE_X + 40.0,
            view => {
                let first = v
                    .line_start
                    .iter()
                    .rev()
                    .find(|&&s| s <= index)
                    .copied()
                    .unwrap_or(index);
                let gap = if view == ViewMode::Cards {
                    CARD_GAP
                } else {
                    DETAILS_GAP_X
                };
                PAGE_X + (index - first) as f32 * (v.card_w as f32 + gap) + 24.0
            }
        };
        Some(point(bounds.left() + px(x), bounds.top() + px(24.0)))
    }

    /// Change the table columns of `c`; `save` writes session.json (resizes save on drop).
    pub(crate) fn update_columns(
        &mut self,
        c: Collection,
        save: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Vec<ColumnLayout>) -> bool,
    ) {
        let changed = self.state.update(cx, |s, _| {
            let mut layout = column_layout(s, c);
            let changed = f(&mut layout);
            if changed {
                *saved_columns_mut(s, c) = columns::to_state(&layout);
                if save {
                    s.save_session();
                }
            }
            changed
        });
        // Only this page draws the columns: a resize changes them on every pointer move, so
        // the other `AppState` observers are left alone (#246).
        if changed {
            cx.notify();
        }
    }
}

/// One item as the local evaluator reads it.
struct Prepared {
    item: Item,
    row: Option<Arc<Row>>,
    title: SharedString,
    next_on_disk: bool,
}

fn query_item<'a>(state: &'a AppState, p: &'a Prepared) -> QueryItem<'a> {
    QueryItem {
        anime: p.item.anime(),
        entry: p.row.as_deref().map(|r| &r.entry),
        user: state.user.get(&p.item.id()),
        display_title: &p.title,
        score_format: state.score_format(),
        next_on_disk: p.next_on_disk,
    }
}

/// Filter and sort `items` by `query` locally (#107): the Anime List and Browse's season.
pub(crate) fn evaluate(
    state: &AppState,
    query: &AnimeQuery,
    fallback: Sort,
    items: Vec<Item>,
) -> Vec<Item> {
    let matcher = query.matcher();
    let sort = query.sort_in_force(fallback);
    let prepared: Vec<Prepared> = items
        .into_iter()
        .map(|item| {
            let row = match &item {
                Item::Listed(r) => Some(r.clone()),
                Item::Remote(a) => state.row(a.id).cloned(),
            };
            let title = row
                .as_ref()
                .map_or_else(|| state.title_of(item.anime()), |r| r.title.clone());
            let next_on_disk = row
                .as_ref()
                .is_some_and(|r| super::list_library::is_next_available(state, r));
            Prepared {
                item,
                row,
                title,
                next_on_disk,
            }
        })
        .collect();
    let mut kept: Vec<&Prepared> = prepared
        .iter()
        .filter(|p| matcher.matches(&query_item(state, p)))
        .collect();
    if sort.key == SortKey::Relevance {
        // Relevance per item once, not per comparison.
        kept.sort_by_cached_key(|p| {
            (
                std::cmp::Reverse(matcher.relevance(&query_item(state, p))),
                p.title.to_lowercase(),
            )
        });
    } else {
        kept.sort_by(|a, b| matcher.compare(sort, &query_item(state, a), &query_item(state, b)));
    }
    kept.into_iter().map(|p| p.item.clone()).collect()
}

impl CollectionPage {
    /// Items shown and before the filters, as last drawn.
    pub(crate) fn collection_counts(&self, c: Collection) -> (usize, usize) {
        self.views.get(c).counts
    }

    /// What `c` shows, filtered and in order.
    fn collection_items(&mut self, c: Collection, cx: &mut Context<Self>) -> Shown {
        match c {
            Collection::List => self.list_items(cx),
            Collection::Browse | Collection::Library => self.browse_items(cx),
        }
    }

    /// Between the toolbar and the items: Browse's error with Try again.
    fn collection_notice(
        &mut self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match c {
            Collection::Browse => self.browse_notice(theme, cx),
            _ => None,
        }
    }

    /// The page's own empty states; `None` leaves "No anime match".
    fn collection_empty(
        &mut self,
        c: Collection,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).clone();
        match c {
            Collection::List => self.list_empty(&theme, total, cx),
            Collection::Browse | Collection::Library => self.browse_empty(&theme, total, cx),
        }
    }

    fn collection_has_footer(&self, c: Collection) -> bool {
        c == Collection::Browse && self.browse.has_footer()
    }

    fn collection_footer(
        &mut self,
        c: Collection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (c == Collection::Browse).then(|| self.browse_footer(theme, cx))
    }

    /// Asking for something else keeps the old results, dimmed, so nothing jumps.
    fn collection_busy(&self, c: Collection) -> bool {
        c == Collection::Browse && self.browse.busy && !self.browse.answered
    }
}

/// The grouping a collection page shows (LIST-01): the Anime List's All tab groups by list
/// status unless another grouping is picked, and a status tab never does (it holds one).
pub(crate) fn effective_group_by(
    c: Collection,
    page: Page,
    stored: Option<GroupBy>,
) -> Option<GroupBy> {
    match (c, page, stored) {
        (Collection::List, Page::AnimeList(ListTab::All), None) => Some(GroupBy::ListStatus),
        (Collection::List, Page::AnimeList(ListTab::Group(_)), Some(GroupBy::ListStatus)) => None,
        _ => stored,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_name_the_value_they_are_sorted_by() {
        let now = 1_700_000_000;
        let mut a = Anime::new(AnimeId(1));
        a.popularity = Some(912_000);
        a.episodes = Some(12);
        a.duration = Some(24);
        let mut e = ListEntry::new(AnimeId(1));
        e.updated_at = now - 2 * 86_400;
        e.repeat = 1;
        e.notes = "Great\n\nwatch  again".into();
        let list = |k| sorted_by(Collection::List, k, &a, Some(&e), now);
        assert_eq!(list(SortKey::Updated), "2 days ago");
        assert_eq!(list(SortKey::Popularity), "912k users");
        assert_eq!(list(SortKey::Rewatches), "1 rewatch");
        assert_eq!(list(SortKey::Notes), "Great watch again");
        assert_eq!(list(SortKey::Duration), "24 min");
        // On the card already, or unknown: the usual caption.
        for k in [
            SortKey::Relevance,
            SortKey::Title,
            SortKey::Progress,
            SortKey::Score,
            SortKey::Type,
            SortKey::Episodes,
            SortKey::Started,
            SortKey::Average,
        ] {
            assert_eq!(list(k), "", "{k:?}");
        }
        let browse = |k| sorted_by(Collection::Browse, k, &a, None, now);
        assert_eq!(browse(SortKey::Episodes), "12 eps");
        assert_eq!(browse(SortKey::Updated), "");
    }

    #[test]
    fn the_all_tab_groups_by_status_and_status_tabs_never_do() {
        use crate::nav::ListGroup;
        let all = Page::AnimeList(ListTab::All);
        let paused = Page::AnimeList(ListGroup::Paused.into());
        let c = Collection::List;
        assert_eq!(effective_group_by(c, all, None), Some(GroupBy::ListStatus));
        assert_eq!(
            effective_group_by(c, all, Some(GroupBy::Type)),
            Some(GroupBy::Type)
        );
        assert_eq!(
            effective_group_by(c, paused, Some(GroupBy::ListStatus)),
            None
        );
        assert_eq!(
            effective_group_by(c, paused, Some(GroupBy::Type)),
            Some(GroupBy::Type)
        );
        assert_eq!(
            effective_group_by(Collection::Browse, Page::Browse, None),
            None
        );
    }

    /// #246: the items are kept across `AppState` notifies (toasts, navigation, playback)
    /// and built again for each change that reaches what they read.
    #[test]
    fn items_are_built_again_for_every_state_input() {
        let base = StateInputs {
            list_version: 7,
            title_language: TitleLanguage::Romaji,
            score_format: ScoreFormat::Point100,
        };
        let key = |state| ItemsKey {
            query: AnimeQuery::default(),
            page: Page::AnimeList(ListTab::All),
            group_by: None,
            today: FuzzyDate::default(),
            state,
        };
        assert!(key(base) == key(base), "nothing the items read changed");
        let changes = [
            // A list edit, Undo, a sync pull, refreshed metadata, an account switch, a
            // library scan or file action: `list_changed` bumps the version.
            StateInputs {
                list_version: 8,
                ..base
            },
            // Settings > General > Title language.
            StateInputs {
                title_language: TitleLanguage::English,
                ..base
            },
            // Another account's score format, or logging out (100-point scores).
            StateInputs {
                score_format: ScoreFormat::Point5,
                ..base
            },
        ];
        for state in changes {
            assert!(key(state) != key(base), "{state:?}");
        }
    }

    #[test]
    fn list_edits_show_on_anime_kept_for_a_search() {
        let state = |list_version| StateInputs {
            list_version,
            title_language: TitleLanguage::Romaji,
            score_format: ScoreFormat::Point100,
        };
        let row = |id, progress| {
            let mut entry = seiton_core::ListEntry::new(id);
            entry.progress = progress;
            Arc::new(Row {
                entry,
                anime: Anime::new(id),
                title: "".into(),
            })
        };
        let ids = [1, 2, 3].map(AnimeId);
        let kept = ShownItems {
            key: ItemsKey {
                query: AnimeQuery::default(),
                page: Page::Browse,
                group_by: None,
                today: FuzzyDate::default(),
                state: state(1),
            },
            items: Rc::new(vec![
                Item::Listed(row(ids[0], 4)),
                Item::Listed(row(ids[1], 1)),
                Item::Remote(Arc::new(Anime::new(ids[2]))),
            ]),
            ids: Rc::from(ids),
            groups: vec![(None, 3)],
            total: 3,
        };
        // +1 on the first, the second removed from the list, the third added.
        let now = kept.with_list_state(state(2), |id| match id.0 {
            1 => Some(row(id, 5)),
            3 => Some(row(id, 0)),
            _ => None,
        });
        let progress = now.items.iter().map(|it| match it {
            Item::Listed(r) => Some(r.entry.progress),
            Item::Remote(_) => None,
        });
        assert_eq!(progress.collect::<Vec<_>>(), [Some(5), None, Some(0)]);
        assert!(now.items.iter().map(Item::id).eq(ids));
        assert!(now.key.state == state(2));
    }

    fn layout(view: ViewMode, per_line: usize, top_scrolls: bool) -> Layout {
        Layout {
            view,
            per_line,
            top_scrolls,
            card_w: CARD_W as u32,
        }
    }

    #[test]
    fn cards_share_the_line() {
        // Five cards in 1000 px: (1000 - 4 * 26) / 5 = 179.
        assert_eq!(grid_card_width(1000.0, 5, CARD_W), 179);
        // Never narrower than the base width, never more than a third wider.
        assert_eq!(grid_card_width(100.0, 1, CARD_W), CARD_W as u32);
        assert_eq!(
            grid_card_width(2000.0, 1, CARD_W),
            (CARD_W * 1.33).floor() as u32
        );
        // Details tiles fill the line however wide that makes them.
        assert_eq!(details_width(1670.0, 4), 402);
        assert_eq!(details_width(1100.0, 2), 540);
        assert_eq!(details_width(300.0, 1), DETAILS_W as u32);
        assert_eq!(card_base(Collection::Browse, 2), 180.0);
        assert_eq!(card_base(Collection::Browse, 1), CARD_W);
        // Your own list keeps bigger art at the same size setting.
        assert!(card_base(Collection::List, 1) > card_base(Collection::Browse, 1));
    }

    #[test]
    fn zoom_steps_one_size_per_notch_within_bounds() {
        assert_eq!(zoom_step(1, 0.4), (1, 0.4));
        assert_eq!(zoom_step(1, 1.0), (2, 0.0));
        assert_eq!(zoom_step(1, -1.2), (0, 0.0));
        assert_eq!(zoom_step(2, 3.0), (2, 0.0));
        assert_eq!(zoom_step(0, -1.0), (0, 0.0));
        assert_eq!(card_base(Collection::Browse, 9), CARD_W);
    }

    #[test]
    fn cards_wrap_per_group() {
        let groups = [(Some("TV"), 5), (Some("Movie"), 2)];
        let (lines, item_line, starts) =
            build_lines(&groups, layout(ViewMode::Cards, 3, true), true);
        assert_eq!(
            lines,
            vec![
                Line::Top,
                Line::Group("TV", 5),
                Line::Cards(0..3),
                Line::Cards(3..5),
                Line::Group("Movie", 2),
                Line::Cards(5..7),
                Line::Foot,
            ]
        );
        assert_eq!(item_line, vec![2, 2, 2, 3, 3, 5, 5]);
        assert_eq!(starts, vec![0, 3, 5]);
    }

    #[test]
    fn table_rows_follow_the_header() {
        let (lines, item_line, _) =
            build_lines(&[(None, 2)], layout(ViewMode::Table, 1, true), false);
        assert_eq!(
            lines,
            vec![Line::Top, Line::Head, Line::Row(0), Line::Row(1)]
        );
        assert_eq!(item_line, vec![2, 3]);
        // A fixed header (the Anime List) leaves the rows alone.
        let (lines, _, _) = build_lines(&[(None, 1)], layout(ViewMode::Table, 1, false), false);
        assert_eq!(lines, vec![Line::Row(0)]);
    }

    #[test]
    fn saved_views() {
        let mut s = Session::default();
        s.list.sort_column = "score".into();
        s.list.sort_ascending = false;
        let (q, view, _) = saved_view(Collection::List, &s);
        assert_eq!(q.sort, Sort::new(SortKey::Score, false));
        assert_eq!(view, ViewMode::Table);

        // Browse: popularity, posters, not grouped (SEAS-03 defaults).
        let (q, view, group) = saved_view(Collection::Browse, &s);
        assert_eq!(q.sort, fallback_sort(Collection::Browse));
        assert!(!q.has_filters());
        assert_eq!(view, ViewMode::Cards);
        assert_eq!(group, None);
    }

    #[test]
    fn details_is_only_offered_on_browse() {
        assert!(modes(Collection::Browse).contains(&ViewMode::Details));
        assert!(!modes(Collection::List).contains(&ViewMode::Details));
        assert!(!LIST_CAPS.supports(QueryField::List));
        assert!(!SEASON_CAPS.supports(QueryField::Season));
    }
}
