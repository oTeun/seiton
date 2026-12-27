//! Airing schedule page (AIR-01..05): the week as the page title, then seven day columns from
//! today in local time, each a timeline of the cached schedule (list entries) or every airing
//! anime, with an "as of" stamp offline and prev/next week.
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the context menu, the global search box) through [`ScheduleEvent`]s.

use std::rc::Rc;

use chrono::{Datelike as _, Duration, Local, TimeZone as _};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Div, Element, ElementId, Entity,
    EventEmitter, GlobalElementId, InspectorElementId, InteractiveElement as _, IntoElement,
    LayoutId, ParentElement as _, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Style, Styled as _, Window, div, point,
    prelude::FluentBuilder as _, px, relative, size,
};
use gpui_base::input::InputState;
use seiton_core::{Anime, AnimeId, FuzzyDate, ListStatus};
use seiton_sync::Connectivity;
use seiton_ui::button::{btn_ghost, icon_button};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row};
use seiton_ui::notice::{Severity, notice};
use seiton_ui::page::page_header;
use seiton_ui::poster::{ASPECT, poster};
use seiton_ui::tabs::{segment, segment_track};
use seiton_ui::theme::{Theme, ink, layout, wash};
use seiton_ui::typography::{tabular, ui_size};

use seiton_ui::anime::{PreviewFn, with_preview};

use super::anime_item::{Collections, ItemHost, ItemScope};
use super::cards::CardHost as _;
use super::empty_state;
use crate::date_picker::{DatePickers, date_popover};
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// Statuses the schedule cache keeps airing times for (`SyncEngine::refresh_schedule`):
/// the status filter offers exactly these.
const STATUSES: [(ListStatus, &str); 3] = [
    (ListStatus::Current, "Watching"),
    (ListStatus::Planning, "Planning"),
    (ListStatus::Repeating, "Rewatching"),
];

/// How far ahead the header's "Next" looks; the cache holds three weeks.
const UP_NEXT_SECS: i64 = 14 * 86_400;
/// Width of an airing card's cover.
const COVER_W: f32 = 64.0;
/// From this day-column width the title fits beside the cover.
const COVER_BESIDE_COLUMN: f32 = 170.0;
/// From this day-column width the cover fits at all, above the title; below it cards are text.
const COVER_ABOVE_COLUMN: f32 = 110.0;
const COLUMN_GAP: f32 = 20.0;
/// The tallest text beside a cover at the default size: three title lines and two of meta.
const BESIDE_TEXT_H: f32 = 85.0;
/// Inset of an airing card, inside the hover wash.
const CARD_PAD: f32 = 4.0;
/// Space between a day's rail and its cards.
const RAIL_INSET: f32 = 12.0;
/// Upcoming episodes closer than this get the accent countdown.
pub(super) const SOON_SECS: i64 = 6 * 3600;
const STATUS_MENU: &str = "schedule-status";

/// One airing episode as the page shows it.
#[derive(Clone)]
struct Slot {
    id: AnimeId,
    title: SharedString,
    episode: u32,
    at: i64,
    /// Progress and status when the anime is on the list.
    entry: Option<(u32, ListStatus)>,
    cover: Option<String>,
}

/// How an airing card arranges its cover at the width of its day column.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CardFit {
    Beside,
    Above,
    Bare,
}

fn card_fit(column: f32) -> CardFit {
    if column >= COVER_BESIDE_COLUMN {
        CardFit::Beside
    } else if column >= COVER_ABOVE_COLUMN {
        CardFit::Above
    } else {
        CardFit::Bare
    }
}

/// Vertical overdraw (logical pixels) above and below the viewport when culling a day column.
const DAY_OVERDRAW_PX: f32 = 240.0;
/// Vertical gap between groups (and around the "now" line) on a day's rail.
const RAIL_GROUP_GAP: f32 = 18.0;
/// Vertical gap between a group's time label and its cards, and between cards in a group.
const GROUP_ITEM_GAP: f32 = 8.0;

/// The week's sizes, known before layout. Without them every card is measured several times a
/// frame: 118 episodes in All airing took 100 ms of layout with `flex_1` columns, 13 ms with these.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WeekLayout {
    column: f32,
    fit: CardFit,
    /// Height of a card with the title beside its cover. It follows the text size (UI-18).
    beside_h: f32,
    /// Height of a card with the cover above the title.
    above_h: f32,
    /// Height of a text-only card on narrow columns.
    bare_h: f32,
    /// Height of a time-group header (`"23:30 · in 2h"`).
    time_h: f32,
    /// Height of the "now" line on today's rail.
    now_h: f32,
}

impl WeekLayout {
    fn card_h(self) -> f32 {
        match self.fit {
            CardFit::Beside => self.beside_h,
            CardFit::Above => self.above_h,
            CardFit::Bare => self.bare_h,
        }
    }

    /// Layout height of a card slot inside a day column (cards carry `-CARD_PAD` margin so
    /// their hover wash extends outside their slot).
    fn card_slot_h(self) -> f32 {
        (self.card_h() - 2.0 * CARD_PAD).max(1.0)
    }
}

fn week_layout(content: f32, rem_size: f32) -> WeekLayout {
    let column = ((content - 6.0 * COLUMN_GAP) / 7.0).max(0.0);
    let text = f32::from(ui_size(BESIDE_TEXT_H).to_pixels(px(rem_size)));
    let cover_h = COVER_W / ASPECT;
    let time_h = f32::from(ui_size(20.0).to_pixels(px(rem_size)))
        .max(20.0)
        .round();
    let now_h = f32::from(ui_size(16.0).to_pixels(px(rem_size)))
        .max(16.0)
        .round();
    WeekLayout {
        column,
        fit: card_fit(column),
        beside_h: text.max(cover_h) + 2.0 * CARD_PAD,
        above_h: cover_h + 6.0 + text + 2.0 * CARD_PAD,
        bare_h: text + 2.0 * CARD_PAD,
        time_h,
        now_h,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct WeekCacheKey {
    week: i32,
    today: chrono::NaiveDate,
    all: bool,
    filter: SharedString,
    hidden: [bool; 3],
    list_version: u64,
    data_version: u64,
    titles_version: u64,
    title_language: seiton_core::TitleLanguage,
    all_airing_gen: u64,
}

struct CachedTimeGroup {
    at: i64,
    time_label: SharedString,
    own: bool,
    slots: Vec<Slot>,
}

struct CachedDay {
    d1: i64,
    is_today: bool,
    day_num: SharedString,
    head_label: SharedString,
    groups: Rc<[CachedTimeGroup]>,
}

struct CachedWeek {
    key: WeekCacheKey,
    bounds: [i64; 8],
    range_label: SharedString,
    total_count: usize,
    on_list_count: usize,
    days: [CachedDay; 7],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DayRowKind {
    TimeHeader(usize),
    NowLine,
    Card(usize, usize),
}

#[derive(Clone, Copy, Debug)]
struct DayRow {
    y: f32,
    h: f32,
    kind: DayRowKind,
}

/// Lay out a day's groups and optional "now" line into vertical slots `(rows, total_height)`.
fn layout_day_rows(
    groups: &[CachedTimeGroup],
    is_today: bool,
    now: i64,
    week: WeekLayout,
) -> (Vec<DayRow>, f32) {
    let card_h = week.card_slot_h();
    let mut rows = Vec::with_capacity(groups.len() * 3 + 1);
    let mut y = 0.0_f32;
    let mut now_drawn = !is_today;

    for (gi, group) in groups.iter().enumerate() {
        if !now_drawn && group.at > now {
            if !rows.is_empty() {
                y += RAIL_GROUP_GAP;
            }
            rows.push(DayRow {
                y,
                h: week.now_h,
                kind: DayRowKind::NowLine,
            });
            y += week.now_h;
            now_drawn = true;
        }
        if !rows.is_empty() {
            y += RAIL_GROUP_GAP;
        }
        rows.push(DayRow {
            y,
            h: week.time_h,
            kind: DayRowKind::TimeHeader(gi),
        });
        y += week.time_h;
        for si in 0..group.slots.len() {
            y += GROUP_ITEM_GAP;
            rows.push(DayRow {
                y,
                h: card_h,
                kind: DayRowKind::Card(gi, si),
            });
            y += card_h;
        }
    }
    if !now_drawn {
        if !rows.is_empty() {
            y += RAIL_GROUP_GAP;
        }
        rows.push(DayRow {
            y,
            h: week.now_h,
            kind: DayRowKind::NowLine,
        });
        y += week.now_h;
    }
    (rows, y)
}

/// Indices of `rows` overlapping `[view_top - DAY_OVERDRAW_PX, view_bottom + DAY_OVERDRAW_PX]`.
fn visible_day_rows(
    rows: &[DayRow],
    col_top: f32,
    view_top: f32,
    view_bottom: f32,
) -> std::ops::Range<usize> {
    if rows.is_empty() || view_bottom <= view_top {
        return 0..0;
    }
    let lo = view_top - DAY_OVERDRAW_PX - col_top;
    let hi = view_bottom + DAY_OVERDRAW_PX - col_top;
    let start = rows.partition_point(|r| r.y + r.h <= lo);
    let end = rows.partition_point(|r| r.y < hi);
    start..end.max(start)
}

type RenderDayRow = Box<dyn Fn(DayRowKind, &mut Window, &mut App) -> AnyElement>;

/// Viewport-culled day column inside the page's outer scroll container: only items intersecting
/// the visible viewport (+ overdraw) are built, laid out, painted, and request posters.
struct WindowedDay {
    rows: Vec<DayRow>,
    total_h: f32,
    render: RenderDayRow,
    built: Vec<AnyElement>,
}

impl Element for WindowedDay {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            flex_shrink: 0.0,
            ..Default::default()
        };
        style.size.width = relative(1.0).into();
        style.size.height = px(self.total_h).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = window.content_mask().bounds;
        let range = visible_day_rows(
            &self.rows,
            f32::from(bounds.top()),
            f32::from(view.top()),
            f32::from(view.bottom()),
        );
        self.built.clear();
        if range.is_empty() {
            return;
        }
        self.built.reserve(range.len());
        for row in &self.rows[range] {
            let mut el = (self.render)(row.kind, window, cx);
            let origin = bounds.origin + point(px(0.0), px(row.y));
            let space = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(px(row.h)),
            );
            el.prepaint_as_root(origin, space, window, cx);
            self.built.push(el);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for el in &mut self.built {
            el.paint(window, cx);
        }
    }
}

impl IntoElement for WindowedDay {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// "in 3h 20m", "in 2d 4h", "2h ago".
pub fn relative_airing(at: i64, now: i64) -> String {
    let d = at - now;
    let (abs, future) = (d.abs(), d >= 0);
    let text = if abs >= 86_400 {
        let d = abs / 86_400;
        let h = (abs % 86_400) / 3600;
        if h == 0 {
            format!("{d}d")
        } else {
            format!("{d}d {h}h")
        }
    } else if abs >= 3600 {
        let h = abs / 3600;
        let m = (abs % 3600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        format!("{}m", (abs / 60).max(1))
    };
    if future {
        format!("in {text}")
    } else {
        format!("{text} ago")
    }
}

fn local_date(t: i64) -> chrono::NaiveDate {
    Local
        .timestamp_opt(t, 0)
        .single()
        .unwrap_or_else(Local::now)
        .date_naive()
}

/// Unix seconds of local midnight on `date` (days are 23 or 25 hours around DST changes,
/// so day boundaries are never `start + n * 86_400`).
fn local_midnight(date: chrono::NaiveDate) -> i64 {
    // Zones that switch DST at midnight skip 00:00; the day then starts at 01:00.
    let midnight = date.and_time(chrono::NaiveTime::MIN);
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| {
            Local
                .from_local_datetime(&(midnight + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(|| midnight.and_utc().timestamp(), |t| t.timestamp())
}

/// Local midnights of the seven days `offset` weeks from today, and the midnight after them.
/// The week starts today, so today is always the first column of the current week.
fn week_bounds(now: i64, offset: i32) -> [i64; 8] {
    let first = local_date(now) + Duration::weeks(offset as i64);
    std::array::from_fn(|i| local_midnight(first + Duration::days(i as i64)))
}

/// AIR-02: whether the All airing week starting at `start` should be fetched now. Not while a
/// fetch runs, not when it is already loaded, and not after it failed: render calls this, so a
/// failed week would otherwise be requested again on every frame (#250).
fn all_airing_due(start: i64, loaded: Option<i64>, failed: Option<i64>, busy: bool) -> bool {
    !busy && loaded != Some(start) && failed != Some(start)
}

/// The anime `id` of the All airing rows.
fn airing_anime(rows: &[seiton_anilist::AiringEntry], id: AnimeId) -> Option<Anime> {
    rows.iter()
        .find(|e| e.media_id == id)
        .and_then(|e| e.anime.clone())
}

/// Why the All airing week starting at `start` could not load, when that is the week that
/// failed. Another week's failure says nothing about this one.
fn all_airing_error(start: i64, failed: Option<&(i64, Option<String>)>) -> Option<String> {
    failed
        .filter(|(week, _)| *week == start)
        .and_then(|(_, why)| why.clone())
}

/// Weeks from the current week to the week holding `date`.
fn week_offset(now: i64, date: FuzzyDate) -> Option<i32> {
    let picked =
        chrono::NaiveDate::from_ymd_opt(date.year.into(), date.month.into(), date.day.into())?;
    let days = (picked - local_date(now)).num_days();
    i32::try_from(days.div_euclid(7)).ok()
}

/// Aired episodes not watched yet, when that is more than the one that just aired.
fn behind(episode: u32, progress: u32) -> Option<u32> {
    if episode > progress.saturating_add(1) {
        Some(episode - progress)
    } else {
        None
    }
}

/// A card with nothing left to do: a watched episode, or an anime not on the list that aired or
/// shows in All airing. An aired episode you haven't watched stays bright.
fn is_quiet(episode: u32, aired: bool, progress: Option<u32>, all: bool) -> bool {
    match progress {
        Some(p) => aired && episode <= p,
        None => aired || all,
    }
}

fn local_format(t: i64, format: &str) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map_or(String::new(), |d| d.format(format).to_string())
}

/// Whether a list entry with `status` passes the status filter.
fn status_shown(hidden: &[bool; 3], status: ListStatus) -> bool {
    STATUSES
        .iter()
        .position(|(s, _)| *s == status)
        .is_some_and(|i| !hidden[i])
}

/// The shared click rules (#104: click opens the anime, AIR-05; right click its menu,
/// MEDIA-01) and the hover preview (#110). Airing cards keep their compact layout.
fn opens(
    el: Stateful<Div>,
    id: AnimeId,
    preview: PreviewFn,
    cx: &mut Context<SchedulePage>,
) -> Stateful<Div> {
    SchedulePage::item_events(with_preview(el, Some(preview)), id, ItemScope::Plain, cx)
}

/// A quiet dot-separated line of small text.
fn dotted(theme: &Theme, parts: Vec<AnyElement>) -> Div {
    let mut line = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted);
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            line = line.child(div().text_color(theme.text_faint).child("·"));
        }
        line = line.child(part);
    }
    line
}

/// What the Schedule asks of the [`Shell`] (#299). Emitted rather than called, so the page
/// never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum ScheduleEvent {
    /// Open the anime page.
    OpenDetails(AnimeId),
    /// Open the anime context menu.
    OpenMenu(ContextMenu),
    /// Empty the global search box and put the caret back in it (the field's x).
    ClearSearchBox,
}

/// The Schedule page as its own view (#299, like Torrents in #126): the week shown, the All
/// airing rows (AIR-01/02) and the open popovers.
pub struct SchedulePage {
    state: Entity<AppState>,
    /// The Shell's page scroll, shared so its Back/Forward scroll restore (UX.md N3) covers
    /// this page.
    scroll: ScrollHandle,
    /// The global search box (the Shell's), drawn in the toolbar (UX.md N4).
    search_box: Entity<InputState>,
    /// The search box text, lowercased, as the Shell last handed it over.
    filter: SharedString,
    /// The anime whose context menu the Shell shows, as it last handed it over.
    menu_anime: Option<AnimeId>,
    /// The status filter is open ([`STATUS_MENU`]).
    select_open: Option<&'static str>,
    /// The week picker.
    dates: DatePickers,
    /// For the shared click rules; a plain page never has a selection.
    items: Collections,
    /// Weeks from this one.
    week: i32,
    /// AIR-02: show every airing anime instead of the list only.
    show_all: bool,
    /// First midnight of the week the `all_airing` rows belong to.
    all_airing_week: Option<i64>,
    all_airing: Vec<seiton_anilist::AiringEntry>,
    /// Bumped whenever `all_airing` is replaced, to invalidate `cached_week`.
    all_airing_gen: u64,
    all_airing_busy: bool,
    /// The week (its first midnight) whose All airing fetch failed, and why; no reason when it
    /// was only offline. The page does not load that week again on its own: Try again, Refresh,
    /// F5, reopening the page, switching to All airing or a reconnect clears it (#250). The
    /// reason stays with its week, so nothing else can clear the notice and leave the failed
    /// week looking empty (UX.md C4).
    all_airing_failed: Option<(i64, Option<String>)>,
    /// Why the schedule of the list could not load; the page says so (UX.md C4).
    error: Option<String>,
    /// Statuses switched off: Watching, Planning, Rewatching (AIR-01).
    hidden: [bool; 3],
    /// Cached week bounds, day headers, and sorted time groups.
    cached_week: Option<Rc<CachedWeek>>,
    /// Snapshot of `AppState` fields this page depends on, so unrelated notifies skip redraws.
    seen_state: (
        u64,
        u64,
        u64,
        Connectivity,
        Option<i64>,
        bool,
        u32,
        seiton_core::TitleLanguage,
    ),
}

impl EventEmitter<ScheduleEvent> for SchedulePage {}

impl SchedulePage {
    pub fn new(
        state: Entity<AppState>,
        search_box: Entity<InputState>,
        scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let state_sig = |s: &AppState| {
            (
                s.list_version(),
                s.data_version,
                s.titles_version,
                s.connectivity,
                s.airing_fetched_at,
                s.sidebar_collapsed,
                s.sidebar_width.to_bits(),
                s.settings.app.title_language,
            )
        };
        let initial = state_sig(state.read(cx));
        // The cached schedule, the list, and the connection live in `AppState`; poster loads
        // arrive via `Shell::watch_posters`.
        cx.observe(&state, move |this, state, cx| {
            let sig = state_sig(state.read(cx));
            if sig != this.seen_state {
                this.seen_state = sig;
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            scroll,
            search_box,
            filter: SharedString::default(),
            menu_anime: None,
            select_open: None,
            dates: DatePickers::default(),
            items: Collections::default(),
            week: 0,
            show_all: false,
            all_airing_week: None,
            all_airing: Vec::new(),
            all_airing_gen: 0,
            all_airing_busy: false,
            all_airing_failed: None,
            error: None,
            hidden: [false; 3],
            cached_week: None,
            seen_state: initial,
        }
    }

    /// An anime of the All airing rows.
    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        airing_anime(&self.all_airing, id)
    }

    /// What the page reads from the Shell, set by the Shell before it draws the page. The
    /// page draws again only when one of them changed.
    fn sync_from_shell(
        &mut self,
        filter: &SharedString,
        menu_anime: Option<AnimeId>,
        cx: &mut Context<Self>,
    ) {
        if self.filter != *filter || self.menu_anime != menu_anime {
            self.filter = filter.clone();
            self.menu_anime = menu_anime;
            cx.notify();
        }
    }

    /// Another page is shown: drop the popovers, so Esc there does not act on one that is no
    /// longer drawn.
    pub(crate) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.close_dates(cx);
        self.close_select(cx);
    }

    /// Esc on the week picker: close it. True when it was open.
    pub(crate) fn close_dates(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.dates.close();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Esc on the status filter, or the palette opening: close it. True when it was open.
    pub(crate) fn close_select(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.select_open.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    /// The week range as the page title, opening a calendar that jumps to the week of the
    /// picked day.
    fn week_picker(
        &self,
        theme: &Theme,
        label: String,
        week_start: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        const KEY: &str = "schedule-week";
        let d = local_date(week_start);
        let first = FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8);
        let open = self.dates.view(KEY);
        div()
            .relative()
            .child(
                div()
                    .id(KEY)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .ml(px(-8.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(wash(0.06)))
                    .when(open.is_some(), |el| el.bg(wash(0.06)))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(label),
                    )
                    .child(
                        icon(Icon::ChevronDown)
                            .size(px(14.0))
                            .text_color(theme.text_faint),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dates.toggle(KEY, first);
                        cx.notify();
                    })),
            )
            .when_some(open, |el, view| {
                el.child(date_popover(
                    theme,
                    KEY,
                    view,
                    FuzzyDate::EMPTY,
                    false,
                    36.0,
                    |this: &mut Self| &mut this.dates,
                    |this, date, _, cx| {
                        if let Some(w) = week_offset(AppState::now(), date) {
                            this.week = w;
                            cx.notify();
                        }
                    },
                    cx,
                ))
            })
    }

    /// The page opened: read the cached schedule, and fetch it when stale.
    pub(crate) fn opened(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.reload_airing();
            cx.notify();
        });
        // Opening the page tries a failed All airing week once more (#250).
        self.all_airing_failed = None;
        self.refresh(false, cx);
    }

    /// Fetch the list's schedule when it is stale, or always with `force`. Home reads it too
    /// (NP-11).
    pub(crate) fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_schedule(force).await });
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.error = match result {
                    Ok(Err(e)) if !e.is_offline() => Some(e.to_string()),
                    Err(e) => Some(e.to_string()),
                    _ => None,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Forget the loaded All airing week and a failure, so the shown week is fetched again.
    pub(crate) fn reload_all_airing(&mut self) {
        self.all_airing_week = None;
        self.all_airing_failed = None;
    }

    /// AIR-02: fetch every airing anime of the shown week.
    fn load_all_airing(&mut self, cx: &mut Context<Self>) {
        let offset = self.week;
        let now = AppState::now();
        let bounds = week_bounds(now, offset);
        let start = bounds[0];
        if !all_airing_due(
            start,
            self.all_airing_week,
            self.all_airing_failed.as_ref().map(|f| f.0),
            self.all_airing_busy,
        ) {
            return;
        }
        let sync = self.state.read(cx).services.sync.clone();
        self.all_airing_busy = true;
        let task =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { sync.airing_all(bounds[0], bounds[7]).await },
            );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |st, cx| {
                st.all_airing_busy = false;
                match result {
                    Ok(Ok(entries)) => {
                        st.all_airing = entries;
                        st.all_airing_gen = st.all_airing_gen.wrapping_add(1);
                        st.all_airing_week = Some(start);
                        st.all_airing_failed = None;
                    }
                    // Remember the failed week so the next render does not ask again (#250).
                    // Offline is a normal state: the page falls back to the list.
                    Ok(Err(e)) if e.is_offline() => st.all_airing_failed = Some((start, None)),
                    Ok(Err(e)) => st.all_airing_failed = Some((start, Some(e.to_string()))),
                    Err(e) => st.all_airing_failed = Some((start, Some(e.to_string()))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Episodes airing in `[from, to)`, soonest first: every airing anime when `all`,
    /// otherwise the cached schedule of list entries passing the status filter.
    fn schedule_slots(&self, from: i64, to: i64, all: bool, cx: &App) -> Vec<Slot> {
        let state = self.state.read(cx);
        let filter = self.filter.clone();
        let hidden = self.hidden;
        let matches = |title: &SharedString| {
            filter.is_empty() || title.to_lowercase().contains(filter.as_ref())
        };
        let mut slots: Vec<Slot> = if all {
            self.all_airing
                .iter()
                .filter(|e| e.airing_at >= from && e.airing_at < to)
                .filter_map(|e| {
                    let row = state.row(e.media_id);
                    let title = row
                        .map(|r| r.title.clone())
                        .or_else(|| e.anime.as_ref().map(|a| state.title_of(a)))?;
                    let cover = row
                        .and_then(|r| r.anime.cover_url.clone())
                        .or_else(|| e.anime.as_ref().and_then(|a| a.cover_url.clone()));
                    matches(&title).then(|| Slot {
                        id: e.media_id,
                        title,
                        episode: e.episode,
                        at: e.airing_at,
                        entry: row.map(|r| (r.entry.progress, r.entry.status)),
                        cover,
                    })
                })
                .collect()
        } else {
            airing_between(&state.airing, from, to)
                .iter()
                .filter_map(|a| {
                    let r = state.row(a.anime_id)?;
                    (status_shown(&hidden, r.entry.status) && matches(&r.title)).then(|| Slot {
                        id: a.anime_id,
                        title: r.title.clone(),
                        episode: a.episode,
                        at: a.airing_at,
                        entry: Some((r.entry.progress, r.entry.status)),
                        cover: r.anime.cover_url.clone(),
                    })
                })
                .collect()
        };
        slots.sort_by_key(|s| s.at);
        slots
    }

    /// Cached week bounds, day headers, and time-grouped slots; recomputed only when week,
    /// filters, list/schedule data, or the local calendar day changes.
    fn prepared_week(&mut self, now: i64, all: bool, cx: &App) -> Rc<CachedWeek> {
        let state = self.state.read(cx);
        let today = local_date(now);
        let key = WeekCacheKey {
            week: self.week,
            today,
            all,
            filter: self.filter.clone(),
            hidden: self.hidden,
            list_version: state.list_version(),
            data_version: state.data_version,
            titles_version: state.titles_version,
            title_language: state.settings.app.title_language,
            all_airing_gen: self.all_airing_gen,
        };
        if let Some(cached) = &self.cached_week
            && cached.key == key
        {
            return cached.clone();
        }
        let bounds = week_bounds(now, self.week);
        let today_midnight = local_midnight(today);
        let range_label: SharedString = format!(
            "{} – {}",
            local_format(bounds[0], "%b %-d"),
            local_format(bounds[7] - 1, "%b %-d")
        )
        .into();
        let slots = self.schedule_slots(bounds[0], bounds[7], all, cx);
        let total_count = slots.len();
        let on_list_count = slots.iter().filter(|s| s.entry.is_some()).count();

        let mut day_buckets: [Vec<Slot>; 7] = Default::default();
        let mut day_ix = 0usize;
        for slot in slots {
            while day_ix < 7 && slot.at >= bounds[day_ix + 1] {
                day_ix += 1;
            }
            if day_ix < 7 && slot.at >= bounds[day_ix] {
                day_buckets[day_ix].push(slot);
            }
        }

        let days = std::array::from_fn(|day| {
            let (d0, d1) = (bounds[day], bounds[day + 1]);
            let is_today = d0 == today_midnight;
            let date = local_date(d0);
            let weekday = local_format(d0, "%a");
            let head_label: SharedString = if is_today {
                format!("{weekday} · Today").into()
            } else {
                weekday.into()
            };
            let bucket = std::mem::take(&mut day_buckets[day]);
            let mut groups: Vec<CachedTimeGroup> = Vec::new();
            for slot in bucket {
                if let Some(last) = groups.last_mut()
                    && last.at == slot.at
                {
                    if slot.entry.is_some() {
                        last.own = true;
                    }
                    last.slots.push(slot);
                } else {
                    let at = slot.at;
                    let own = slot.entry.is_some();
                    groups.push(CachedTimeGroup {
                        at,
                        time_label: local_format(at, "%H:%M").into(),
                        own,
                        slots: vec![slot],
                    });
                }
            }
            CachedDay {
                d1,
                is_today,
                day_num: date.day().to_string().into(),
                head_label,
                groups: groups.into(),
            }
        });

        let built = Rc::new(CachedWeek {
            key,
            bounds,
            range_label,
            total_count,
            on_list_count,
            days,
        });
        self.cached_week = Some(built.clone());
        built
    }

    /// The very next list episode airing within [`UP_NEXT_SECS`], found in one scan without
    /// cloning covers or sorting.
    fn next_up(&self, now: i64, cx: &App) -> Option<(SharedString, i64)> {
        let state = self.state.read(cx);
        let filter = self.filter.as_ref();
        let hidden = self.hidden;
        airing_between(&state.airing, now, now + UP_NEXT_SECS)
            .iter()
            .find_map(|a| {
                let r = state.row(a.anime_id)?;
                if !status_shown(&hidden, r.entry.status) {
                    return None;
                }
                if !filter.is_empty() && !r.title.to_lowercase().contains(filter) {
                    return None;
                }
                Some((r.title.clone(), a.airing_at))
            })
    }

    fn slot_poster(&self, theme: &Theme, slot: &Slot, width: f32, cx: &mut Context<Self>) -> Div {
        let source = slot
            .cover
            .as_deref()
            .and_then(|url| crate::posters::poster_for_url(&self.state, url, cx));
        poster(
            theme,
            ElementId::NamedInteger(
                "air-poster".into(),
                (u64::from(slot.id.0) << 20) | u64::from(slot.episode),
            ),
            source,
            width,
        )
    }

    /// The whole page: the notices under the header, then the week.
    fn page(&mut self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let now = AppState::now();
        let offset = self.week;
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let show_all = self.show_all;
        // AIR-02 needs AniList; offline the page shows the saved schedule of the list.
        let all = show_all && !offline;
        if offline {
            // Back online, the shown week loads once more (#250).
            self.all_airing_failed = None;
        }
        if all {
            self.load_all_airing(cx);
        }
        let prepared = self.prepared_week(now, all, cx);
        let start = prepared.bounds[0];
        let failed = self.all_airing_failed.as_ref();
        let loading =
            all && self.all_airing_week != Some(start) && failed.map(|f| f.0) != Some(start);
        let next = if offset == 0 && !loading {
            self.next_up(now, cx)
        } else {
            None
        };
        let content = f32::from(window.viewport_size().width)
            - Shell::sidebar_width_at_rest(self.state.read(cx), window)
            - 2.0 * layout::PAGE_GUTTER;
        let week = week_layout(content, f32::from(window.rem_size()));

        let header = self.schedule_header(theme, now, &prepared, next.as_ref(), loading, all, cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .px(px(layout::PAGE_GUTTER))
            .pb(px(36.0));
        if show_all && offline {
            page = page.child(
                notice(
                    theme,
                    Severity::Info,
                    "All airing is unavailable offline",
                    Some("Showing your saved list instead.".into()),
                )
                .child(
                    btn_ghost(theme, "Switch to My list")
                        .id("schedule-my-list")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_all = false;
                            cx.notify();
                        })),
                ),
            );
        }
        // A failed update never reads as an empty week: the saved schedule stays (C4).
        // All airing reports its own failure, kept with the week it belongs to (#250).
        let error = if all {
            all_airing_error(start, self.all_airing_failed.as_ref())
        } else {
            self.error.clone()
        };
        if let Some(e) = &error {
            let what = if all { "airing anime" } else { "the schedule" };
            let detail = match self.state.read(cx).airing_fetched_at {
                Some(f) if !all => format!(
                    "Showing the schedule from {}. {e}",
                    seiton_core::format::format_relative_time(f, now, "earlier")
                ),
                _ => e.clone(),
            };
            page = page.child(
                notice(
                    theme,
                    Severity::Error,
                    format!("Could not load {what}"),
                    Some(detail.into()),
                )
                .child(
                    btn_ghost(theme, "Try again")
                        .id("schedule-retry")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if all {
                                this.reload_all_airing();
                                this.load_all_airing(cx);
                            } else {
                                this.refresh(true, cx);
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        if !loading && prepared.total_count == 0 && error.is_none() {
            page = page.child(self.empty_week(theme, all, cx));
        } else if !loading && prepared.total_count == 0 {
            // The notice above explains; no "Nothing airing" under it.
        } else {
            page = page.child(self.week_columns(theme, now, &prepared, loading, all, week, cx));
        }
        let page = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(header)
            .child(page);
        seiton_ui::scroll::scroll_column("page-scroll", &self.scroll, page)
    }

    /// AIR-01: the week label and range (the picker), a summary line, then the toolbar.
    #[allow(clippy::too_many_arguments)]
    fn schedule_header(
        &mut self,
        theme: &Theme,
        now: i64,
        prepared: &CachedWeek,
        next: Option<&(SharedString, i64)>,
        loading: bool,
        all: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let range = prepared.range_label.to_string();

        let mut summary: Vec<AnyElement> = Vec::new();
        if loading {
            summary.push(div().child("Loading schedule\u{2026}").into_any_element());
        } else {
            let mut count = format!(
                "{} episode{}",
                prepared.total_count,
                if prepared.total_count == 1 { "" } else { "s" }
            );
            if all {
                count.push_str(&format!(" · {} on your list", prepared.on_list_count));
            }
            summary.push(div().child(count).into_any_element());
            if let Some((title, at)) = next {
                summary.push(
                    div()
                        .child(format!(
                            "Next: {title} \u{b7} {}",
                            relative_airing(*at, now)
                        ))
                        .into_any_element(),
                );
            }
        }

        // The title is the week (a date picker); the eyebrow names it (C1).
        let picker = self.week_picker(theme, range, prepared.bounds[0], cx);
        // The arrows come first: after the range they would jump as its width changes, away
        // from a pointer clicking through the weeks.
        let title = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(16.0))
            .child(self.week_nav(theme, cx))
            .child(picker);
        let tools = self.schedule_tools(theme, all, cx);
        let subtitle = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(div().flex_1().min_w(px(0.0)).child(dotted(theme, summary)))
            .child(self.schedule_stamp(theme, now, cx));
        div().child(
            page_header("Schedule")
                .title_slot(title)
                .action(tools)
                .subtitle(subtitle)
                .bottom(0.0),
        )
    }

    /// Previous week, back to today, next week: beside the week they move.
    fn week_nav(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let offset = self.week;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(
                icon_button(theme, Icon::ChevronLeft, true)
                    .id("week-prev")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.week -= 1;
                        cx.notify();
                    })),
            )
            .child(
                btn_ghost(theme, "Today")
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .id("week-today")
                    .when(offset == 0, |el| {
                        el.opacity(0.45).cursor(gpui::CursorStyle::Arrow)
                    })
                    .when(offset != 0, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            this.week = 0;
                            cx.notify();
                        }))
                    }),
            )
            .child(
                icon_button(theme, Icon::ChevronRight, true)
                    .id("week-next")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.week += 1;
                        cx.notify();
                    })),
            )
    }

    /// The status filter, the filter field and My list / All airing. The toolbar hangs from the
    /// right edge, so what changes width goes leftmost: the rest never moves under the pointer.
    fn schedule_tools(&mut self, theme: &Theme, all: bool, cx: &mut Context<Self>) -> Div {
        let show_all = self.show_all;

        let mode = segment_track(theme, "schedule-mode")
            .child(
                segment(theme, "schedule-mode", 0, "My list", !show_all)
                    .id("schedule-mine")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all = false;
                        cx.notify();
                    })),
            )
            .child(
                segment(theme, "schedule-mode", 1, "All airing", show_all)
                    .id("schedule-all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all_airing(cx);
                    })),
            );

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            // All airing ignores the statuses, but the button keeps its place (dimmed, inert)
            // so switching modes doesn't slide the toolbar under the pointer.
            .child(
                div()
                    .relative()
                    .child(self.status_filter(theme, all, cx))
                    .when(all, |el| {
                        el.opacity(0.4).child(
                            div()
                                .id("schedule-status-off")
                                .absolute()
                                .inset_0()
                                .occlude()
                                .tooltip(seiton_ui::dialog::text_tooltip(
                                    "Only applies to My list",
                                )),
                        )
                    }),
            )
            .child(crate::searchbox::filter_field(
                theme,
                &self.search_box,
                200.0,
                |_: &mut Self, _, cx| cx.emit(ScheduleEvent::ClearSearchBox),
                cx,
            ))
            .child(mode)
    }

    /// How fresh the schedule is, and the way to refresh it. Its text changes with the page's
    /// state, so it sits on the summary's row, where its width moves nothing else.
    fn schedule_stamp(&self, theme: &Theme, now: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = self.state.read(cx);
        let offline = state.connectivity == Connectivity::Offline;
        let fetched = state.airing_fetched_at;
        let busy = self.all_airing_busy;
        let refresh = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
            this.refresh(true, cx);
            // All airing reloads the shown week as well.
            this.reload_all_airing();
            cx.notify();
        });
        if !offline && !busy && super::is_fresh(fetched, now) {
            return super::refresh_button(
                theme,
                "schedule-refresh",
                seiton_core::format::freshness(fetched, now),
            )
            .on_click(refresh);
        }

        let stamp_text = if offline {
            match fetched {
                Some(f) => format!(
                    "Offline \u{b7} saved {}",
                    seiton_core::format::format_relative_time(f, now, "earlier")
                ),
                None => "Offline \u{b7} not saved".to_string(),
            }
        } else if busy {
            "Updating…".to_string()
        } else {
            format!(
                "{} \u{b7} Refresh",
                seiton_core::format::freshness(fetched, now)
            )
        };
        // The same freshness pill as Browse's header, so both pages say "how fresh" alike.
        div()
            .id("schedule-refresh")
            .flex_none()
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
            .child(
                icon(if offline { Icon::Offline } else { Icon::Sync })
                    .size(px(13.0))
                    .text_color(theme.text_faint),
            )
            .child(stamp_text)
            .when(!offline, |el| {
                let (text, strong) = (theme.text, theme.border_strong);
                el.cursor_pointer()
                    .hover(move |s| s.text_color(text).border_color(strong))
                    .on_click(refresh)
            })
    }

    /// Switch to All airing. The status menu closes too: its trigger turns inert in this mode,
    /// so an open menu would hang over a control that no longer applies.
    fn show_all_airing(&mut self, cx: &mut Context<Self>) {
        self.show_all = true;
        // Switching to All airing tries a failed week once more (#250).
        self.all_airing_failed = None;
        if self.select_open == Some(STATUS_MENU) {
            self.select_open = None;
        }
        cx.notify();
    }

    /// AIR-01: which list statuses the schedule shows.
    /// `all`: All airing is on, so the statuses do not apply and the trigger does nothing.
    fn status_filter(&mut self, theme: &Theme, all: bool, cx: &mut Context<Self>) -> Div {
        let hidden = self.hidden;
        let open = self.select_open == Some(STATUS_MENU);
        let shown: Vec<&str> = STATUSES
            .iter()
            .zip(hidden)
            .filter(|(_, h)| !h)
            .map(|((_, name), _)| *name)
            .collect();
        let label = match shown.len() {
            0 => "No statuses".to_string(),
            3 => "All".to_string(),
            _ => shown.join(", "),
        };
        let (muted, text) = (theme.text_muted, theme.text);
        div()
            .relative()
            .child(
                div()
                    .id("schedule-status-trigger")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(ui_size(layout::CONTROL_H))
                    // The collection toolbar's button recipe: radius 7, small text, a 1 px
                    // outline.
                    .rounded(px(layout::MENU_ITEM_RADIUS))
                    .border_1()
                    .border_color(theme.border_strong)
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if open { text } else { muted })
                    .when(open, |el| el.bg(wash(0.06)))
                    .hover(move |s| s.bg(wash(0.06)).text_color(text))
                    .child(icon(Icon::Filter).size(px(14.0)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all {
                            return;
                        }
                        this.select_open = if this.select_open == Some(STATUS_MENU) {
                            None
                        } else {
                            Some(STATUS_MENU)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card =
                    popover_card(theme)
                        .w(px(200.0))
                        .children(STATUSES.iter().enumerate().map(|(i, (_, name))| {
                            select_row(theme, *name, !hidden[i])
                                .id(ElementId::from(SharedString::from(format!(
                                    "schedule-status-{i}"
                                ))))
                                // Stays open so several statuses can be switched in a row.
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let hidden = &mut this.hidden;
                                    hidden[i] = !hidden[i];
                                    cx.notify();
                                }))
                        }));
                el.child(float(
                    "schedule-status-menu",
                    card,
                    layout::CONTROL_H + 4.0,
                    cx.listener(|this, _, _, cx| {
                        this.close_select(cx);
                    }),
                ))
            })
    }

    /// Nothing to show this week: the title, and the two ways out as buttons.
    fn empty_week(&self, theme: &Theme, all: bool, cx: &mut Context<Self>) -> Div {
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let filtered = !self.filter.is_empty();
        let title = if filtered {
            "No matches this week"
        } else {
            // The buttons below ("Show all airing", "Next week") say what to do next.
            "Nothing airing this week"
        };
        empty_state(theme, Icon::Calendar, title, "")
            .py(px(56.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .mt(px(6.0))
                    .when(!all && !offline, |el| {
                        el.child(
                            btn_ghost(theme, "Show all airing")
                                .id("empty-all")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_all_airing(cx);
                                })),
                        )
                    })
                    .child(
                        btn_ghost(theme, "Next week")
                            .id("empty-next")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.week += 1;
                                cx.notify();
                            })),
                    ),
            )
    }

    /// AIR-01: seven day columns, each a timeline on a rail; today carries the accent and a
    /// line at the current time.
    #[allow(clippy::too_many_arguments)]
    fn week_columns(
        &self,
        theme: &Theme,
        now: i64,
        prepared: &CachedWeek,
        loading: bool,
        all: bool,
        week: WeekLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut columns = Vec::with_capacity(7);
        for (day_ix, day) in prepared.days.iter().enumerate() {
            let is_today = day.is_today;
            let head = div()
                .flex()
                .flex_row()
                .items_end()
                .gap(px(6.0))
                .when(day.d1 <= now, |el| el.opacity(0.7))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .when(is_today, |el| el.text_color(theme.accent))
                        .child(day.day_num.clone()),
                )
                .child(
                    div()
                        .pb(px(2.0))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .whitespace_nowrap()
                        .text_color(if is_today {
                            theme.accent
                        } else {
                            theme.text_muted
                        })
                        .child(day.head_label.clone()),
                );
            let mut track = rail(theme);
            if loading {
                for _ in 0..1 + (day_ix * 5) % 3 {
                    track = track.child(
                        div()
                            .h(px(92.0))
                            .rounded(px(layout::CONTROL_RADIUS))
                            .bg(wash(0.05)),
                    );
                }
            } else {
                if day.groups.is_empty() {
                    track = track.child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_faint)
                            .child("No episodes"),
                    );
                }
                let (rows, total_h) = layout_day_rows(&day.groups, is_today, now, week);
                if !rows.is_empty() {
                    let groups = day.groups.clone();
                    let theme_c = theme.clone();
                    track = track.child(WindowedDay {
                        rows,
                        total_h,
                        render: Box::new(cx.processor(move |this, kind, _, cx| {
                            match kind {
                                DayRowKind::TimeHeader(gi) => this
                                    .airing_time_header(&theme_c, now, &groups[gi])
                                    .into_any_element(),
                                DayRowKind::NowLine => now_line(&theme_c, now).into_any_element(),
                                DayRowKind::Card(gi, si) => this
                                    .airing_card(
                                        &theme_c,
                                        now,
                                        &groups[gi].slots[si],
                                        all,
                                        week,
                                        cx,
                                    )
                                    .into_any_element(),
                            }
                        })),
                        built: Vec::new(),
                    });
                }
            }
            columns.push(
                div()
                    .flex_none()
                    .w(px(week.column))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(head)
                    .child(track)
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(COLUMN_GAP))
            .children(columns)
    }

    /// The time and countdown header on the rail for one airing group.
    fn airing_time_header(&self, theme: &Theme, now: i64, group: &CachedTimeGroup) -> Div {
        let at = group.at;
        let aired = at <= now;
        let dot = if group.own && !aired {
            theme.accent
        } else {
            theme.text_faint
        };
        div()
            .relative()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(rail_dot(dot))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_features(tabular())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .text_color(if aired { theme.text_muted } else { theme.text })
                    .child(group.time_label.clone()),
            )
            .when(!aired, |el| {
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_TINY))
                        .whitespace_nowrap()
                        .text_color(if at - now < SOON_SECS {
                            theme.accent
                        } else {
                            theme.text_faint
                        })
                        .child(relative_airing(at, now)),
                )
            })
    }

    /// AIR-03/05: cover, title, episode and its state (watched, behind, or on the list when
    /// every airing anime shows). Shows on the list stand out by a ringed cover in All airing.
    fn airing_card(
        &self,
        theme: &Theme,
        now: i64,
        slot: &Slot,
        all: bool,
        week: WeekLayout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fit = week.fit;
        let aired = slot.at <= now;
        let on_list = slot.entry.is_some();
        let progress = slot.entry.map(|(progress, _)| progress);
        let quiet = is_quiet(slot.episode, aired, progress, all);
        let mut meta = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .text_size(ui_size(layout::TEXT_TINY))
            .text_color(theme.text_faint)
            .child(format!("Ep {}", slot.episode));
        if all && on_list {
            meta = meta.child(
                div()
                    .text_color(theme.accent)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("In list"),
            );
        }
        if let Some((progress, _)) = slot.entry.filter(|_| aired) {
            if slot.episode <= progress {
                meta = meta.child(
                    icon(Icon::Check)
                        .size(px(11.0))
                        .text_color(theme.text_faint),
                );
            } else if let Some(n) = behind(slot.episode, progress) {
                meta = meta.child(
                    div()
                        .px(px(6.0))
                        .rounded_full()
                        .bg(theme.accent_strong)
                        .text_color(theme.on_accent)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("{n} behind")),
                );
            }
        }
        let body = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(17.0))
                    .line_clamp(3)
                    .text_ellipsis()
                    .text_color(if quiet { theme.text_muted } else { theme.text })
                    .when(!quiet, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .child(slot.title.clone()),
            )
            .child(meta);
        let card = div()
            .id(ElementId::NamedInteger(
                "air-card".into(),
                (u64::from(slot.id.0) << 20) | u64::from(slot.episode),
            ))
            .flex()
            .when(fit == CardFit::Beside, |el| {
                el.flex_row().items_start().gap(px(10.0))
            })
            .when(fit != CardFit::Beside, |el| el.flex_col().gap(px(6.0)))
            .h(px(week.card_h()))
            .overflow_hidden()
            .p(px(CARD_PAD))
            .m(px(-CARD_PAD))
            .rounded(px(layout::CONTROL_RADIUS))
            .hover(|s| s.bg(wash(0.06)))
            .when(fit != CardFit::Bare, |el| {
                el.child(
                    self.slot_poster(theme, slot, COVER_W, cx)
                        .when(aired && quiet, |p| p.opacity(0.65))
                        .when(all && on_list, |p| p.border_2().border_color(theme.accent)),
                )
            })
            .child(body);
        opens(card, slot.id, self.preview_fn(slot.id, cx), cx)
    }
}

impl ItemHost for SchedulePage {
    /// Dragging sideways is for moving through the days.
    const DRAGS_ITEMS: bool = false;

    fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    fn items(&self) -> &Collections {
        &self.items
    }

    fn items_mut(&mut self) -> &mut Collections {
        &mut self.items
    }

    /// The menu's item is the Shell's; nothing here is focused by the keyboard.
    fn focused_item(&self) -> Option<AnimeId> {
        None
    }

    fn set_focused_item(&mut self, _: Option<AnimeId>) {}

    fn menu_anime(&self) -> Option<AnimeId> {
        self.menu_anime
    }

    fn previews_blocked(&self) -> bool {
        self.menu_anime.is_some()
    }

    fn find_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.anime(id))
    }

    fn open_item(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        cx.emit(ScheduleEvent::OpenDetails(id));
    }

    fn open_item_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        cx.emit(ScheduleEvent::OpenMenu(menu));
    }
}

impl Render for SchedulePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        self.page(&theme, window, cx)
    }
}

impl Shell {
    /// The Schedule, cached: it draws again only when notified or when what
    /// [`SchedulePage::sync_from_shell`] hands over changed.
    pub(super) fn schedule_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (filter, menu) = (self.filter.clone(), self.menu.as_ref().map(|m| m.anime));
        self.schedule
            .update(cx, |p, cx| p.sync_from_shell(&filter, menu, cx));
        self.schedule
            .clone()
            .cached(gpui::StyleRefinement::default().size_full())
            .into_any_element()
    }

    /// Requests from the Schedule (#299).
    pub(crate) fn on_schedule_event(
        &mut self,
        ev: &ScheduleEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            ScheduleEvent::OpenDetails(id) => self.open_details(*id, cx),
            ScheduleEvent::OpenMenu(menu) => self.open_menu(menu.clone(), cx),
            ScheduleEvent::ClearSearchBox => {
                self.clear_search_box(window, cx);
                self.search.update(cx, |i, cx| i.focus(window, cx));
            }
        }
    }
}

/// A day's timeline: the vertical line its times hang on.
fn rail(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .pl(px(RAIL_INSET))
        .border_l_1()
        .border_color(theme.border_strong)
}

/// The dot on the rail for the row it sits in (which must be `relative`).
fn rail_dot(color: gpui::Hsla) -> Div {
    div()
        .absolute()
        .left(px(-(RAIL_INSET + 4.0)))
        .top(px(6.0))
        .size(px(7.0))
        .rounded_full()
        .bg(color)
}

/// The current time on today's rail, between what aired and what is coming.
fn now_line(theme: &Theme, now: i64) -> Div {
    div()
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .text_size(ui_size(layout::TEXT_TINY))
        .font_features(tabular())
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.accent)
        .child(rail_dot(theme.accent))
        .child(local_format(now, "%H:%M"))
        .child(div().flex_1().h(px(1.5)).rounded_full().bg(theme.accent))
}

/// The airings in `[from, to)` of a schedule sorted by time: one slice, no scan.
fn airing_between(
    airing: &[seiton_store::AiringRow],
    from: i64,
    to: i64,
) -> &[seiton_store::AiringRow] {
    let start = airing.partition_point(|a| a.airing_at < from);
    let end = airing.partition_point(|a| a.airing_at < to);
    &airing[start..end.max(start)]
}

#[cfg(test)]
mod tests {
    use super::{
        COLUMN_GAP, CachedTimeGroup, CardFit, DayRowKind, STATUSES, Slot, airing_anime,
        airing_between, all_airing_due, all_airing_error, behind, card_fit, is_quiet,
        layout_day_rows, local_date, local_midnight, relative_airing, status_shown,
        visible_day_rows, week_bounds, week_layout, week_offset,
    };

    #[test]
    fn day_column_culls_offscreen_cards() {
        let week = week_layout(1400.0, 14.0);
        let groups: Vec<CachedTimeGroup> = (0..15)
            .map(|i| CachedTimeGroup {
                at: 1000 + i * 3600,
                time_label: "12:00".into(),
                own: false,
                slots: vec![Slot {
                    id: seiton_core::AnimeId(i as u32 + 1),
                    title: "Show".into(),
                    episode: 1,
                    at: 1000 + i * 3600,
                    entry: None,
                    cover: None,
                }],
            })
            .collect();
        let (rows, total_h) = layout_day_rows(&groups, true, 5000, week);
        assert!(total_h > 1800.0);
        assert!(rows.iter().any(|r| r.kind == DayRowKind::NowLine));
        let top_slice = visible_day_rows(&rows, 100.0, 0.0, 700.0);
        assert!(top_slice.start == 0 && top_slice.end < rows.len());
        let off_bottom = visible_day_rows(&rows, 2000.0, 0.0, 700.0);
        assert!(off_bottom.is_empty());
    }
    use chrono::Datelike as _;
    use seiton_core::FuzzyDate;
    use seiton_core::ListStatus;

    // #98: the All airing rows are known to `find_anime` through the schedule's own state.
    #[test]
    fn all_airing_rows_are_found() {
        let rows = [seiton_anilist::AiringEntry {
            id: 1,
            media_id: seiton_core::AnimeId(2),
            episode: 1,
            airing_at: 0,
            anime: Some(seiton_core::Anime::new(seiton_core::AnimeId(2))),
        }];
        assert!(airing_anime(&rows, seiton_core::AnimeId(2)).is_some());
        assert!(airing_anime(&rows, seiton_core::AnimeId(1)).is_none());
    }

    #[test]
    fn all_airing_skips_a_failed_week() {
        // Nothing loaded yet: fetch.
        assert!(all_airing_due(100, None, None, false));
        // A fetch is running or the week is loaded: wait.
        assert!(!all_airing_due(100, None, None, true));
        assert!(!all_airing_due(100, Some(100), None, false));
        // The week failed: no retry from render until something clears it (#250).
        assert!(!all_airing_due(100, None, Some(100), false));
        // Another week is still due, whatever happened to the failed one.
        assert!(all_airing_due(200, Some(100), Some(100), false));
    }

    #[test]
    fn all_airing_error_belongs_to_its_week() {
        let failed = (100, Some("HTTP 500".to_string()));
        assert_eq!(
            all_airing_error(100, Some(&failed)).as_deref(),
            Some("HTTP 500")
        );
        // Another week shows no notice for it, and offline is not an error.
        assert_eq!(all_airing_error(200, Some(&failed)), None);
        assert_eq!(all_airing_error(100, Some(&(100, None))), None);
        assert_eq!(all_airing_error(100, None), None);
    }

    #[test]
    fn airing_slice_is_half_open() {
        use seiton_core::AnimeId;
        use seiton_store::AiringRow;
        let row = |at| AiringRow {
            anime_id: AnimeId(1),
            episode: 1,
            airing_at: at,
        };
        let airing = [row(10), row(20), row(20), row(30)];
        let at = |from, to| -> Vec<i64> {
            airing_between(&airing, from, to)
                .iter()
                .map(|a| a.airing_at)
                .collect()
        };
        assert_eq!(at(20, 30), [20, 20], "from included, to excluded");
        assert_eq!(at(0, 100), [10, 20, 20, 30]);
        assert_eq!(at(31, 100), Vec::<i64>::new());
        assert_eq!(at(30, 10), Vec::<i64>::new(), "from after to");
        assert!(airing_between(&[], 0, 100).is_empty());
    }

    #[test]
    fn week_is_seven_local_days_from_today() {
        let now = 1_727_700_000; // late September 2024
        let b = week_bounds(now, 0);
        assert_eq!(b[0], local_midnight(local_date(now)));
        assert!(b[0] <= now && now < b[1]);
        for w in b.windows(2) {
            let len = w[1] - w[0];
            assert!((82_800..=90_000).contains(&len), "day of {len} s");
        }
        assert_eq!(week_bounds(now, 1)[0], b[7]);
    }

    #[test]
    fn picked_day_maps_to_its_week() {
        let now = 1_727_700_000; // late September 2024
        let d = |t: i64| {
            let d = local_date(t);
            FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8)
        };
        for offset in [-60, -1, 0, 1, 3] {
            let b = week_bounds(now, offset);
            assert_eq!(week_offset(now, d(b[0])), Some(offset));
            assert_eq!(week_offset(now, d(b[6])), Some(offset));
        }
        assert_eq!(week_offset(now, FuzzyDate::new(2024, 2, 30)), None);
    }

    #[test]
    fn week_sizes_fit_the_content_and_follow_the_text_size() {
        let week = week_layout(1600.0, 16.0);
        assert_eq!(7.0 * week.column + 6.0 * COLUMN_GAP, 1600.0);
        assert_eq!(week.fit, CardFit::Beside);
        // The cover decides at the default size, the text at a large one.
        assert_eq!(week.beside_h, 104.0);
        assert_eq!(week_layout(1600.0, 24.0).beside_h, 135.5);
        assert_eq!(week_layout(0.0, 16.0).column, 0.0);
    }

    #[test]
    fn covers_give_way_as_columns_narrow() {
        assert_eq!(card_fit(224.0), CardFit::Beside);
        assert_eq!(card_fit(170.0), CardFit::Beside);
        assert_eq!(card_fit(144.0), CardFit::Above);
        assert_eq!(card_fit(110.0), CardFit::Above);
        assert_eq!(card_fit(96.0), CardFit::Bare);
    }

    #[test]
    fn only_watched_or_unlisted_episodes_are_quiet() {
        assert!(is_quiet(5, true, Some(5), false));
        assert!(!is_quiet(6, true, Some(5), false));
        assert!(!is_quiet(6, true, Some(5), true));
        assert!(!is_quiet(6, false, Some(5), true));
        assert!(is_quiet(6, true, None, true));
        assert!(is_quiet(6, false, None, true));
    }

    #[test]
    fn behind_counts_unwatched_aired_episodes() {
        // Only the episode that just aired is unwatched: not behind.
        assert_eq!(behind(6, 5), None);
        assert_eq!(behind(5, 5), None);
        assert_eq!(behind(6, 3), Some(3));
        assert_eq!(behind(1, 0), None);
        assert_eq!(behind(2, 0), Some(2));
    }

    #[test]
    fn status_filter() {
        let mut hidden = [false; 3];
        assert!(status_shown(&hidden, ListStatus::Current));
        assert!(status_shown(&hidden, ListStatus::Repeating));
        // Not in the schedule cache, so never shown.
        assert!(!status_shown(&hidden, ListStatus::Paused));
        hidden[1] = true;
        assert_eq!(STATUSES[1].0, ListStatus::Planning);
        assert!(!status_shown(&hidden, ListStatus::Planning));
        assert!(status_shown(&hidden, ListStatus::Current));
    }

    #[test]
    fn relative() {
        assert_eq!(relative_airing(3700, 0), "in 1h 1m");
        assert_eq!(relative_airing(10_800, 0), "in 3h");
        assert_eq!(relative_airing(0, 90_000), "1d 1h ago");
        assert_eq!(relative_airing(0, 172_800), "2d ago");
        assert_eq!(relative_airing(10, 0), "in 1m");
    }
}
