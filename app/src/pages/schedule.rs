//! Airing schedule page (AIR-01..05): the days as the page title, then a strip of day columns in
//! local time, each a timeline of the cached schedule (list entries) or every airing anime, with
//! an "as of" stamp offline. Three days are in view, or seven; the strip is dragged sideways
//! ([`strip`]).
//!
//! The page is its own view (#299): it asks the [`Shell`] for app-wide things (the anime page,
//! the context menu, the global search box) through [`ScheduleEvent`]s.

pub(super) mod card;
pub(super) mod strip;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use chrono::{Datelike as _, Duration, Local, TimeZone as _};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, CursorStyle, DispatchPhase, Div, Element,
    ElementId, Entity, EventEmitter, GlobalElementId, InspectorElementId, InteractiveElement as _,
    IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Render, ScrollDelta, ScrollHandle, ScrollWheelEvent, SharedString,
    Stateful, StatefulInteractiveElement as _, Style, Styled as _, Window, canvas, div, point,
    prelude::FluentBuilder as _, px, relative, size,
};
use gpui_base::input::InputState;
use seiton_core::schedule::{STATUSES, on_schedule};
use seiton_core::{Anime, AnimeId, FuzzyDate, ListStatus};
use seiton_mapping::AnimeMapping;
use seiton_sync::Connectivity;
use seiton_torrent::follow::whole_show;
use seiton_ui::button::{SplitButtonParts, btn_ghost, icon_button, split_button};
use seiton_ui::clip;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::episode::foot_bar;
use seiton_ui::frost::strip_faded;
use seiton_ui::hover::{blend, hover_amount, hover_listener};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::{float, popover_card, select_row};
use seiton_ui::notice::{Severity, notice};
use seiton_ui::page::page_header;
use seiton_ui::poster::{self, ASPECT, poster};
use seiton_ui::tabs::{segment, segment_icon, segment_track};
use seiton_ui::theme::{Theme, grey, ink, layout, wash, wash_level};
use seiton_ui::typography::{tabular, ui_size};

use seiton_ui::anime::{PreviewFn, with_preview};

pub(super) use self::card::SOON_SECS;
use self::card::{
    ButtonSpec, CardInput, CardView, PosterMode, RailDot, SplitAction, card_view, render_dl_row,
    render_status,
};
use self::strip::Strip;
use super::anime_item::{Collections, ItemHost, Step};
use super::cards::CardHost as _;
use super::empty_state;
use super::releases::{EpisodeRef, Place, episode_label, in_view, track};
use crate::date_picker::{DatePickers, date_popover};
use crate::shell::{ContextMenu, Shell};
use crate::state::{AppState, Row};

/// How far ahead the header's "Next" looks; the cache holds three weeks.
const UP_NEXT_SECS: i64 = 14 * 86_400;
/// Days before today and after it in My list: back as far as All airing, ahead what the schedule
/// cache holds (`SCHEDULE_FUTURE_SECS`).
const LIST_DAYS: (i32, i32) = (-364, 21);
/// The same for All airing, which AniList answers for any week.
const ALL_DAYS: (i32, i32) = (-364, 364);
/// Height of a day's header, and the space under it (32 px so the 16 px "now" line has 8 px
/// above and 8 px below it).
const HEAD_H: f32 = 28.0;
const HEAD_GAP: f32 = layout::SPACE_2XL;
/// Height of a card that is still loading.
const SKELETON_H: f32 = 136.0;
/// Space under the days.
const PAGE_BOTTOM: f32 = 36.0;
/// The Shell's page scroll container.
const PAGE_SCROLL: &str = "page-scroll";
/// How far Up and Down scroll the page.
const KEY_SCROLL: f32 = 120.0;
/// Pixels per line of a sideways mouse wheel; a notch is three lines.
const WHEEL_LINE: f32 = 48.0;
/// Width of an airing card's cover with seven days in view.
const COVER_W: f32 = 64.0;
/// From this day-column width the title fits beside the cover (7-day view).
const COVER_BESIDE_COLUMN: f32 = 170.0;
/// From this day-column width the cover fits at all, above the title; below it cards are text.
const COVER_ABOVE_COLUMN: f32 = 110.0;
/// Space between day columns in seven-day view, and in three-day view (wide / 1320 / compact).
const COLUMN_GAP: f32 = 20.0;
const COLUMN_GAP_WIDE: f32 = layout::SPACE_2XL;
const COLUMN_GAP_NARROW: f32 = layout::SPACE_XL;
const COLUMN_GAP_COMPACT: f32 = layout::SPACE_LG;
/// Room for the text beside a cover in seven-day view at the default size.
const BESIDE_TEXT_H: f32 = 85.0;
/// Inset of a seven-day airing card, inside the hover wash.
const CARD_PAD: f32 = layout::SPACE_XS;
/// Space between a day's rail left edge and its cards (exact 16 px in design B3).
const RAIL_INSET: f32 = layout::SPACE_LG;
const STATUS_MENU: &str = "schedule-status";

/// One airing episode as the page shows it.
#[derive(Clone)]
struct Slot {
    id: AnimeId,
    title: SharedString,
    /// The episode, or the first one of a show that comes out at once.
    episode: u32,
    /// The last episode of such a show.
    last: Option<u32>,
    /// "Ep 5", "Ep 1–10" or "Movie".
    label: SharedString,
    at: i64,
    /// Progress and status when the anime is on the list.
    entry: Option<(u32, ListStatus)>,
    cover: Option<String>,
}

impl Slot {
    fn end(&self) -> u32 {
        self.last.unwrap_or(self.episode)
    }

    /// The episode a click on the cover plays: of a whole show the next one to watch.
    fn play(&self) -> u32 {
        let next = self.entry.map_or(1, |(progress, _)| progress + 1);
        self.last.map_or(self.episode, |last| next.min(last))
    }
}

/// `slots` with the episodes of a show that all come out at one moment as one. `count` is how
/// many episodes a show has.
fn join_whole_shows(slots: Vec<Slot>, count: impl Fn(AnimeId) -> Option<u32>) -> Vec<Slot> {
    let mut at_once: HashMap<(AnimeId, i64), Vec<u32>> = HashMap::new();
    for s in &slots {
        at_once.entry((s.id, s.at)).or_default().push(s.episode);
    }
    slots
        .into_iter()
        .filter_map(|mut s| {
            let episodes = &at_once[&(s.id, s.at)];
            if episodes.len() > 1
                && let Some(last) = whole_show(episodes, count(s.id))
            {
                if s.episode != 1 {
                    return None;
                }
                s.last = Some(last);
                s.label = episode_label(None, 1, s.last);
            }
            Some(s)
        })
        .collect()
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
/// Vertical gap between groups on a seven-day rail.
const RAIL_GROUP_GAP: f32 = 18.0;
/// Vertical gap between a group's time label and its cards, and between cards in a group.
const GROUP_ITEM_GAP: f32 = layout::SPACE_SM;

/// The sizes of the days, known before layout. Without them every card is measured several times
/// a frame: 118 episodes in All airing took 100 ms of layout with `flex_1` columns, 13 ms with
/// these.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DayLayout {
    /// True in the 3-day view (Design B3 cards), false in the 7-day view.
    three_day: bool,
    column: f32,
    /// Space between columns.
    gap: f32,
    fit: CardFit,
    /// Poster width (0 when hidden in extreme narrow columns).
    cover_w: f32,
    /// Poster height (exact 2:3).
    cover_h: f32,
    /// Card padding (3-day: 12 wide, 10 at 1320, 8 compact; 7-day: CARD_PAD).
    pad: f32,
    /// Horizontal gap between poster and text block.
    card_gap: f32,
    /// Gap between Row 3 (download bar) and Row 4 (status + split button) in 3-day view.
    bottom_gap: f32,
    /// Compact split button sizing (narrow 1320 and below).
    compact_button: bool,
    /// Not enough width for "N behind" beside the title (3-day) or episode label (7-day).
    behind_below: bool,
    /// Vertical space between two air times.
    group_gap: f32,
    /// Height of a card with the title beside its cover (or the B3 fixed card height in 3-day).
    beside_h: f32,
    /// Inner height of the right column in 3-day view (matches poster height at default text).
    inner_h: f32,
    /// Height of a card with the cover above the title (7-day view).
    above_h: f32,
    /// Height of a text-only card on narrow columns (7-day view).
    bare_h: f32,
    /// Height of a time-group header (`"23:30 · in 2h"`).
    time_h: f32,
    /// Height of the "now" line on today's rail.
    now_h: f32,
}

impl DayLayout {
    fn card_h(self) -> f32 {
        if self.three_day {
            return self.beside_h;
        }
        match self.fit {
            CardFit::Beside => self.beside_h,
            CardFit::Above => self.above_h,
            CardFit::Bare => self.bare_h,
        }
    }

    /// Width of a card: the column beside its rail.
    fn card_w(self) -> f32 {
        (self.column - RAIL_INSET).max(0.0)
    }

    /// From one day to the next.
    fn step(self) -> f32 {
        self.column + self.gap
    }

    /// Layout height of a card slot inside a day column.
    fn card_slot_h(self) -> f32 {
        if self.three_day {
            self.beside_h
        } else {
            (self.card_h() - 2.0 * CARD_PAD).max(1.0)
        }
    }
}

fn day_layout(content: f32, rem_size: f32, days: i32) -> DayLayout {
    let three_day = days == 3;
    let time_h = f32::from(ui_size(18.0).to_pixels(px(rem_size)))
        .max(18.0)
        .round();
    let now_h = f32::from(ui_size(16.0).to_pixels(px(rem_size)))
        .max(16.0)
        .round();
    if three_day {
        // Three steps: wide (2000px -> 146 px card, 80x120 poster), standard (1320px -> 136 px
        // card, 76x114 poster), and compact (900px -> 123 px card, 70x105 poster).
        let (gap, group_gap, base_card_h, pad, card_gap, bottom_gap, cover_w, compact_button) =
            if content >= 1200.0 {
                (
                    COLUMN_GAP_WIDE,
                    layout::SPACE_XL,
                    146.0,
                    layout::SPACE_MD,
                    layout::SPACE_MD,
                    layout::SPACE_SM,
                    80.0,
                    false,
                )
            } else if content >= 860.0 {
                (
                    COLUMN_GAP_NARROW,
                    layout::SPACE_LG,
                    136.0,
                    layout::SPACE_SM_MD,
                    layout::SPACE_MD,
                    layout::SPACE_XS_SM,
                    76.0,
                    true,
                )
            } else {
                (
                    COLUMN_GAP_COMPACT,
                    layout::SPACE_LG,
                    123.0,
                    layout::SPACE_SM,
                    layout::SPACE_SM,
                    layout::SPACE_XS,
                    70.0,
                    true,
                )
            };
        let column = ((content - 2.0 * gap) / 3.0).max(0.0);
        let cover_w = if column < 190.0 { 0.0 } else { cover_w };
        let cover_h = (cover_w / ASPECT).round();
        let extra = ((rem_size - 16.0).max(0.0) * 3.0).round();
        let card_h = base_card_h + extra;
        let inner_h = (card_h - 2.0 * pad - 2.0).max(cover_h);
        let text_w = column - RAIL_INSET - 2.0 * pad - 2.0 - cover_w - card_gap;
        return DayLayout {
            three_day: true,
            column,
            gap,
            fit: if cover_w > 0.0 {
                CardFit::Beside
            } else {
                CardFit::Bare
            },
            cover_w,
            cover_h,
            pad,
            card_gap,
            bottom_gap,
            compact_button,
            // Below this the pill leaves a title of a word or two.
            behind_below: text_w < 170.0 * rem_size / 16.0,
            group_gap,
            beside_h: card_h,
            inner_h,
            above_h: card_h,
            bare_h: card_h,
            time_h,
            now_h,
        };
    }

    let gap = COLUMN_GAP;
    let n = days as f32;
    let column = ((content - (n - 1.0) * gap) / n).max(0.0);
    let cover_w = COVER_W;
    let cover_h = (cover_w / ASPECT).round();
    let text = f32::from(ui_size(BESIDE_TEXT_H).to_pixels(px(rem_size)));
    let fit = if rem_size >= 22.0 && card_fit(column) == CardFit::Beside && column < 260.0 {
        CardFit::Above
    } else {
        card_fit(column)
    };
    let card_w = (column - RAIL_INSET).max(0.0);
    let text_w = match fit {
        CardFit::Beside => card_w - 2.0 * CARD_PAD - cover_w - layout::SPACE_SM_MD,
        CardFit::Above | CardFit::Bare => card_w - 2.0 * CARD_PAD,
    };
    let behind_below = text_w < 135.0 * rem_size / 16.0;
    let wrap_extra = if behind_below {
        (12.0 * rem_size / 16.0).round()
    } else {
        0.0
    };
    DayLayout {
        three_day: false,
        column,
        gap,
        fit,
        cover_w,
        cover_h,
        pad: CARD_PAD,
        card_gap: layout::SPACE_SM_MD,
        bottom_gap: layout::SPACE_XS,
        compact_button: true,
        behind_below,
        group_gap: RAIL_GROUP_GAP,
        beside_h: text.max(cover_h) + 2.0 * CARD_PAD,
        inner_h: text.max(cover_h),
        above_h: cover_h + layout::SPACE_XS_SM + text + wrap_extra + 2.0 * CARD_PAD,
        bare_h: text + wrap_extra + 2.0 * CARD_PAD,
        time_h,
        now_h,
    }
}

/// What the built days depend on; when it changes they are all built again.
#[derive(Clone, PartialEq, Eq)]
struct DaysKey {
    today: chrono::NaiveDate,
    all: bool,
    filter: SharedString,
    hidden: Vec<ListStatus>,
    show_adult: bool,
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
    /// The midnight after it.
    end: i64,
    is_today: bool,
    day_num: SharedString,
    head_label: SharedString,
    count: usize,
    on_list_count: usize,
    groups: Rc<[CachedTimeGroup]>,
}

/// A day as it is drawn.
#[derive(Clone)]
enum DayContent {
    Loading,
    /// It could not be loaded, now or offline: what is saved of it, if anything. Never "No
    /// episodes".
    Unknown(Rc<CachedDay>),
    Loaded(Rc<CachedDay>),
}

impl DayContent {
    fn new(day: Rc<CachedDay>, loaded: bool, loading: bool) -> Self {
        match (loaded, loading && day.count == 0) {
            (true, _) => Self::Loaded(day),
            (false, true) => Self::Loading,
            (false, false) => Self::Unknown(day),
        }
    }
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

/// Lay out a day's groups and optional "now" line into `(rows, total_height, now_at_top)`.
///
/// When today's "now" line falls before the first time group (or today has no groups), it is
/// rendered centred in the 32 px gap below the day header (`now_at_top = true`) so the first
/// time header of today stays level with the other days. Between two groups it is centred with
/// equal space above and below.
fn layout_day_rows(
    groups: &[CachedTimeGroup],
    is_today: bool,
    now: i64,
    sizes: DayLayout,
) -> (Vec<DayRow>, f32, bool) {
    let card_h = sizes.card_slot_h();
    let now_at_top = is_today && groups.first().is_none_or(|g| g.at > now);
    let mut rows = Vec::with_capacity(groups.len() * 3 + 1);
    let mut y = 0.0_f32;
    let mut now_drawn = !is_today || now_at_top;
    let half_gap = (sizes.group_gap / 2.0).round();

    for (gi, group) in groups.iter().enumerate() {
        let mut after_now = false;
        if !now_drawn && group.at > now {
            if !rows.is_empty() {
                y += half_gap;
            }
            rows.push(DayRow {
                y,
                h: sizes.now_h,
                kind: DayRowKind::NowLine,
            });
            y += sizes.now_h + half_gap;
            now_drawn = true;
            after_now = true;
        }
        if !rows.is_empty() && !after_now {
            y += sizes.group_gap;
        }
        rows.push(DayRow {
            y,
            h: sizes.time_h,
            kind: DayRowKind::TimeHeader(gi),
        });
        y += sizes.time_h;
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
            y += half_gap;
        }
        rows.push(DayRow {
            y,
            h: sizes.now_h,
            kind: DayRowKind::NowLine,
        });
        y += sizes.now_h;
    }
    (rows, y, now_at_top)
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

/// Local midnight of the day `day` days from today.
fn day_start(now: i64, day: i32) -> i64 {
    local_midnight(local_date(now) + Duration::days(day.into()))
}

/// The All airing week holding `day`: weeks from today, as AniList is asked for them.
fn week_of(day: i32) -> i32 {
    day.div_euclid(7)
}

/// AIR-02: whether an All airing week, or older days of the list, should be fetched now. Not
/// while a fetch runs, not when it is already loaded, and not after it failed: render calls this, so a
/// failed week would otherwise be requested again on every frame (#250).
fn all_airing_due(loaded: bool, failed: bool, busy: bool) -> bool {
    !busy && !loaded && !failed
}

/// The anime `id` of the All airing rows.
fn airing_anime(rows: &[seiton_anilist::AiringEntry], id: AnimeId) -> Option<Anime> {
    rows.iter()
        .find(|e| e.media_id == id)
        .and_then(|e| e.anime.clone())
}

/// Days from today to `date`.
fn day_offset(now: i64, date: FuzzyDate) -> Option<i32> {
    let picked =
        chrono::NaiveDate::from_ymd_opt(date.year.into(), date.month.into(), date.day.into())?;
    i32::try_from((picked - local_date(now)).num_days()).ok()
}

/// The days drawn with the left edge at `at` and `days` in view, inside `range`: one more on a
/// side while the strip is between two days.
fn drawn_days(at: f32, days: i32, range: (i32, i32)) -> std::ops::RangeInclusive<i32> {
    // Less than a pixel is not between two days.
    const EDGE: f32 = 0.002;
    let first = (at + EDGE).floor() as i32;
    let last = (at - EDGE).ceil() as i32 + days - 1;
    first.max(range.0)..=last.min(range.1)
}

/// Aired episodes not watched yet, when that is more than the one that just aired.
fn behind(episode: u32, progress: u32) -> Option<u32> {
    if episode > progress.saturating_add(1) {
        Some(episode - progress)
    } else {
        None
    }
}

fn local_format(t: i64, format: &str) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map_or(String::new(), |d| d.format(format).to_string())
}

/// "Dec 27 – 29", or "Dec 30 – Jan 1" over the end of a month.
fn days_title(first: chrono::NaiveDate, last: chrono::NaiveDate) -> String {
    let end = if first.month() == last.month() {
        "%-d"
    } else {
        "%b %-d"
    };
    format!("{} \u{2013} {}", first.format("%b %-d"), last.format(end))
}

/// Whether an episode of a list entry with `status` passes the status filter. On the days before
/// today a finished show is one that was watched: it stays where it aired.
fn status_shown(hidden: &[ListStatus], status: ListStatus, past: bool, adult_hidden: bool) -> bool {
    let status = match status {
        ListStatus::Completed if past => ListStatus::Current,
        s => s,
    };
    on_schedule(status, hidden, adult_hidden)
}

/// Which list entries My list shows.
struct Shown<'a> {
    hidden: &'a [ListStatus],
    show_adult: bool,
}

impl<'a> Shown<'a> {
    fn of(state: &'a AppState) -> Self {
        Self {
            hidden: &state.torrent.settings.automatic.hidden_statuses,
            show_adult: state.settings.content.show_adult,
        }
    }

    fn has(&self, row: &Row, past: bool) -> bool {
        let adult_hidden = !self.show_adult && row.anime.is_nsfw();
        status_shown(self.hidden, row.entry.status, past, adult_hidden)
    }
}

/// Click opens the anime (AIR-05), right click its menu with the episode's own items (MEDIA-01,
/// #438), hovering shows the preview (#110).
fn opens(
    el: Stateful<Div>,
    of: EpisodeRef,
    preview: PreviewFn,
    cx: &mut Context<SchedulePage>,
) -> Stateful<Div> {
    let id = of.id;
    with_preview(el, Some(preview))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| this.open_item(id, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                cx.emit(ScheduleEvent::OpenMenu(ContextMenu {
                    anime: id,
                    episode: Some(of.clone()),
                    position: ev.position,
                }));
            }),
        )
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
    /// Open the releases of an episode below its button.
    Releases(EpisodeRef, Bounds<Pixels>),
    /// Empty the global search box and put the caret back in it (the field's x).
    ClearSearchBox,
}

/// Where the split button of each card was drawn, by anime, episode and last episode.
type Anchors = HashMap<(AnimeId, u32, Option<u32>), (EpisodeRef, Place)>;

/// The Schedule page as its own view (#299, like Torrents in #126): the days shown, the All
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
    /// The day picker.
    dates: DatePickers,
    /// For the shared click rules; a plain page never has a selection.
    items: Collections,
    /// The days in view and how they move.
    strip: Strip,
    /// Where the strip starts in the page, measured while it is drawn.
    strip_top: Rc<Cell<f32>>,
    /// A touchpad scroll over the strip: sideways moves the days, else the page.
    pan: crate::swipe::Swipe,
    pan_at: Option<Instant>,
    /// AIR-02: show every airing anime instead of the list only.
    show_all: bool,
    /// Every airing anime, per loaded week (its first midnight).
    all_airing: HashMap<i64, Vec<seiton_anilist::AiringEntry>>,
    /// Bumped whenever `all_airing` changes, to invalidate `days`.
    all_airing_gen: u64,
    all_airing_busy: bool,
    /// The weeks (their first midnight) whose All airing fetch failed, and why; no reason when
    /// it was only offline. The page does not load such a week again on its own: Try again,
    /// Refresh, F5, reopening the page, switching to All airing or a reconnect clears it (#250).
    /// The reason stays with its week, so nothing else can clear the notice and leave the failed
    /// week looking empty (UX.md C4).
    all_airing_failed: HashMap<i64, Option<String>>,
    /// Older days of the list are loading (#435), and the stretches
    /// ([`seiton_sync::past_block`]) that failed, as `all_airing_failed`.
    past_busy: bool,
    past_failed: HashMap<i64, Option<String>>,
    /// The stretches of the past looked at so far, and whether they are loaded; cleared with
    /// `days`.
    past_loaded: HashMap<i64, bool>,
    /// Why the schedule of the list could not load; the page says so (UX.md C4).
    error: Option<String>,
    /// The days built so far (headers and sorted time groups), and what they were built from.
    days: HashMap<i32, Rc<CachedDay>>,
    days_key: Option<DaysKey>,
    /// Cached AniZip episode mappings for episode titles, loaded off the UI thread.
    mappings: HashMap<AnimeId, Option<Arc<AnimeMapping>>>,
    /// Screen bounds of currently rendered episode split buttons (cleared each render), so
    /// `ReleaseNotFound` opens the Releases popup at that button only if the card is on screen.
    anchors: Rc<RefCell<Anchors>>,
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
        u64,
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
                s.torrent.version,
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
            strip: Strip::new(),
            strip_top: Rc::default(),
            pan: crate::swipe::Swipe::default(),
            pan_at: None,
            show_all: false,
            all_airing: HashMap::new(),
            all_airing_gen: 0,
            all_airing_busy: false,
            all_airing_failed: HashMap::new(),
            past_busy: false,
            past_failed: HashMap::new(),
            past_loaded: HashMap::new(),
            error: None,
            days: HashMap::new(),
            days_key: None,
            mappings: HashMap::new(),
            anchors: Rc::default(),
            seen_state: initial,
        }
    }

    /// An anime of the All airing rows.
    pub fn anime(&self, id: AnimeId) -> Option<Anime> {
        self.all_airing
            .values()
            .find_map(|rows| airing_anime(rows, id))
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

    /// The days in view as the page title, opening a calendar that goes to the picked day.
    fn day_picker(
        &self,
        theme: &Theme,
        label: String,
        first: i64,
        all: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        const KEY: &str = "schedule-day";
        let date = |t: i64| {
            let d = local_date(t);
            FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8)
        };
        let first = date(first);
        // Only the days the strip has.
        let open = self.dates.view(KEY).map(|view| {
            let now = AppState::now();
            let (a, b) = if all { ALL_DAYS } else { LIST_DAYS };
            view.within(date(day_start(now, a)), date(day_start(now, b)))
        });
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
                        if let Some(day) = day_offset(AppState::now(), date) {
                            this.go_to(day, cx);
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
        // Opening the page tries failed days once more (#250).
        self.all_airing_failed.clear();
        self.refresh(false, cx);
    }

    /// Fetch the list's schedule when it is stale, or always with `force`. Home reads it too
    /// (NP-11).
    pub(crate) fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.refresh_schedule(force).await });
        self.error = None;
        self.past_failed.clear();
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

    /// Forget the loaded All airing weeks and their failures, so what is shown is fetched again.
    pub(crate) fn reload_all_airing(&mut self) {
        self.all_airing.clear();
        self.all_airing_gen = self.all_airing_gen.wrapping_add(1);
        self.all_airing_failed.clear();
    }

    /// The first midnight of the All airing week holding `day`.
    fn week_start(now: i64, day: i32) -> i64 {
        day_start(now, week_of(day) * 7)
    }

    /// AIR-02: fetch every airing anime of the weeks holding `days`, one week at a time.
    fn load_all_airing(
        &mut self,
        now: i64,
        days: std::ops::RangeInclusive<i32>,
        cx: &mut Context<Self>,
    ) {
        let Some(week) = (week_of(*days.start())..=week_of(*days.end())).find(|week| {
            let start = day_start(now, week * 7);
            all_airing_due(
                self.all_airing.contains_key(&start),
                self.all_airing_failed.contains_key(&start),
                self.all_airing_busy,
            )
        }) else {
            return;
        };
        let (start, end) = (day_start(now, week * 7), day_start(now, week * 7 + 7));
        let sync = self.state.read(cx).services.sync.clone();
        self.all_airing_busy = true;
        let task = gpui_tokio::Tokio::spawn(cx, async move { sync.airing_all(start, end).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |st, cx| {
                st.all_airing_busy = false;
                match result {
                    Ok(Ok(entries)) => {
                        st.all_airing.insert(start, entries);
                        st.all_airing_gen = st.all_airing_gen.wrapping_add(1);
                        st.all_airing_failed.remove(&start);
                    }
                    // Remember the failed week so the next render does not ask again (#250).
                    // Offline is a normal state: the page falls back to the list.
                    Ok(Err(e)) if e.is_offline() => {
                        st.all_airing_failed.insert(start, None);
                    }
                    Ok(Err(e)) => {
                        st.all_airing_failed.insert(start, Some(e.to_string()));
                    }
                    Err(e) => {
                        st.all_airing_failed.insert(start, Some(e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The stretch of the list's past that `day` needs and that is not loaded.
    fn missing_past(&mut self, now: i64, day: i32, cx: &App) -> Option<i64> {
        let state = self.state.read(cx);
        let until = seiton_sync::past_until(state.airing_fetched_at, now);
        let (from, to) = (day_start(now, day), day_start(now, day + 1).min(until));
        if from >= to {
            return None;
        }
        (seiton_sync::past_block(from)..=seiton_sync::past_block(to - 1)).find(|block| {
            !*self.past_loaded.entry(*block).or_insert_with(|| {
                let list = state
                    .rows
                    .iter()
                    .map(|r| (r.anime.id, r.entry.status, Some(&r.anime)));
                seiton_sync::past_missing(&state.airing_past, *block, until, list).is_empty()
            })
        })
    }

    /// Load the older days of the list among `days`, one stretch at a time (#435).
    fn load_past(&mut self, now: i64, days: std::ops::RangeInclusive<i32>, cx: &mut Context<Self>) {
        // The nearest first: what was just left behind matters more than what comes next.
        let Some(block) = days.rev().find_map(|day| {
            self.missing_past(now, day, cx)
                .filter(|b| all_airing_due(false, self.past_failed.contains_key(b), self.past_busy))
        }) else {
            return;
        };
        let sync = self.state.read(cx).services.sync.clone();
        self.past_busy = true;
        let task =
            gpui_tokio::Tokio::spawn(cx, async move { sync.load_past_schedule(block).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.past_busy = false;
                match result {
                    Ok(Ok(())) => this.state.update(cx, |s, cx| {
                        s.reload_airing();
                        s.data_version += 1;
                        cx.notify();
                    }),
                    Ok(Err(e)) => {
                        let why = (!e.is_offline()).then(|| e.to_string());
                        this.past_failed.insert(block, why);
                    }
                    Err(e) => {
                        this.past_failed.insert(block, Some(e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Episodes airing on the day `day` days from today, soonest first: every airing anime when `all`,
    /// otherwise the cached schedule of list entries passing the status filter.
    fn schedule_slots(&self, now: i64, day: i32, all: bool, cx: &App) -> Vec<Slot> {
        let (from, to) = (day_start(now, day), day_start(now, day + 1));
        let state = self.state.read(cx);
        let filter = self.filter.clone();
        let my_list = Shown::of(state);
        let matches = |title: &SharedString| {
            filter.is_empty() || title.to_lowercase().contains(filter.as_ref())
        };
        let week = self.all_airing.get(&Self::week_start(now, day));
        let week: &[_] = week.filter(|_| all).map_or(&[], |w| w);
        let slots: Vec<Slot> = if all {
            week.iter()
                .filter(|e| e.airing_at >= from && e.airing_at < to)
                .filter_map(|e| {
                    let row = state.row(e.media_id);
                    let anime = row.map(|r| &r.anime).or(e.anime.as_ref());
                    if !my_list.show_adult && anime.is_some_and(|a| a.is_nsfw()) {
                        return None;
                    }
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
                        last: None,
                        label: episode_label(anime, e.episode, None),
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
                    (my_list.has(r, day < 0) && matches(&r.title)).then(|| Slot {
                        id: a.anime_id,
                        title: r.title.clone(),
                        episode: a.episode,
                        last: None,
                        label: episode_label(Some(&r.anime), a.episode, None),
                        at: a.airing_at,
                        entry: Some((r.entry.progress, r.entry.status)),
                        cover: r.anime.cover_url.clone(),
                    })
                })
                .collect()
        };
        let mut slots = join_whole_shows(slots, |id| {
            let row = state.row(id).map(|r| &r.anime);
            row.or_else(|| week.iter().find(|e| e.media_id == id)?.anime.as_ref())?
                .total_episodes()
        });
        slots.sort_by_key(|s| s.at);
        slots
    }

    /// Drop the built days when what they show changed: filters, list or schedule data, or the
    /// local calendar day.
    fn check_days(&mut self, now: i64, all: bool, cx: &App) {
        let state = self.state.read(cx);
        let key = DaysKey {
            today: local_date(now),
            all,
            filter: self.filter.clone(),
            hidden: state.torrent.settings.automatic.hidden_statuses.clone(),
            show_adult: state.settings.content.show_adult,
            list_version: state.list_version(),
            data_version: state.data_version,
            titles_version: state.titles_version,
            title_language: state.settings.app.title_language,
            all_airing_gen: self.all_airing_gen,
        };
        if self.days_key.as_ref() != Some(&key) {
            self.days.clear();
            self.past_loaded.clear();
            self.days_key = Some(key);
        }
    }

    /// The day `day` days from today: its header and the episodes grouped by air time.
    fn day(&mut self, now: i64, day: i32, all: bool, cx: &App) -> Rc<CachedDay> {
        if let Some(cached) = self.days.get(&day) {
            return cached.clone();
        }
        let (start, end) = (day_start(now, day), day_start(now, day + 1));
        let slots = self.schedule_slots(now, day, all, cx);
        let is_today = day == 0;
        let weekday = local_format(start, "%a");
        let episodes = |s: &Slot| (s.end() + 1 - s.episode) as usize;
        let count = slots.iter().map(episodes).sum();
        let on_list = slots.iter().filter(|s| s.entry.is_some());
        let on_list_count = on_list.map(episodes).sum();
        let mut groups: Vec<CachedTimeGroup> = Vec::new();
        for slot in slots {
            let own = slot.entry.is_some();
            match groups.last_mut() {
                Some(last) if last.at == slot.at => {
                    last.own |= own;
                    last.slots.push(slot);
                }
                _ => groups.push(CachedTimeGroup {
                    at: slot.at,
                    time_label: local_format(slot.at, "%H:%M").into(),
                    own,
                    slots: vec![slot],
                }),
            }
        }
        let built = Rc::new(CachedDay {
            end,
            is_today,
            day_num: local_date(start).day().to_string().into(),
            head_label: if is_today {
                format!("{weekday} \u{b7} Today").into()
            } else {
                weekday.into()
            },
            count,
            on_list_count,
            groups: groups.into(),
        });
        self.days.insert(day, built.clone());
        built
    }

    /// How many days are in view: three, or the whole week.
    fn days_in_view(&self, cx: &App) -> i32 {
        if self.state.read(cx).session.schedule.week {
            7
        } else {
            3
        }
    }

    /// Show three days or seven, from the same first day.
    fn set_week(&mut self, week: bool, cx: &mut Context<Self>) {
        self.strip.jump(self.strip.day());
        self.state.update(cx, |s, _| {
            if s.session.schedule.week != week {
                s.session.schedule.week = week;
                s.save_session();
            }
        });
        cx.notify();
    }

    /// Move to the day `day` days from today. Far away it goes there at once: nobody reads
    /// weeks flying by, and All airing would load them.
    fn go_to(&mut self, day: i32, cx: &mut Context<Self>) {
        if (day - self.strip.day()).abs() > 28 {
            self.strip.jump(day);
        } else {
            self.strip.glide(day, Instant::now());
        }
        cx.notify();
    }

    /// Move by `days`.
    fn step_days(&mut self, days: i32, cx: &mut Context<Self>) {
        self.strip.step_days(days, Instant::now());
        cx.notify();
    }

    /// An arrow key: sideways a day, or a week with seven days in view; up and down scroll.
    /// An open menu or picker keeps its own.
    pub(crate) fn key(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.select_open.is_some() || self.dates.is_open() {
            return;
        }
        let days = if self.days_in_view(cx) == 7 { 7 } else { 1 };
        let scroll = |by: f32, this: &Self, cx: &mut App| {
            let y = f32::from(this.scroll.offset().y) + by;
            seiton_ui::scroll::glide_to(PAGE_SCROLL, &this.scroll, y, cx);
        };
        match step {
            Step::Left => self.strip.key(-days, Instant::now()),
            Step::Right => self.strip.key(days, Instant::now()),
            Step::Up => scroll(KEY_SCROLL, self, cx),
            Step::Down => scroll(-KEY_SCROLL, self, cx),
        }
        cx.notify();
    }

    fn on_press(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // A glide of the page wheel would pull against the hand.
        seiton_ui::scroll::stop_glides(cx);
        let y = (-f32::from(self.scroll.offset().y))
            .clamp(0.0, f32::from(self.scroll.max_offset().y).max(0.0));
        self.strip.press(at(ev.position), y, Instant::now());
        cx.notify();
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            // The button came up where the window did not see it.
            self.strip.release(Instant::now(), cx.reduce_motion());
            return;
        }
        if self.strip.drag(at(ev.position), Instant::now()) {
            cx.notify();
        }
    }

    /// True when the click belongs to the drag, not to the card under it.
    fn on_release(&mut self, cx: &mut Context<Self>) -> bool {
        let swallow = self.strip.release(Instant::now(), cx.reduce_motion());
        cx.notify();
        swallow
    }

    /// Sideways scrolling (a touchpad, Shift with a wheel) moves the days; the rest scrolls the
    /// page. A touchpad pan keeps the direction it started in.
    fn on_wheel(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (px, coarse) = match ev.delta {
            ScrollDelta::Lines(l) if l.x != 0.0 && l.y == 0.0 => (l.x * WHEEL_LINE, true),
            ScrollDelta::Lines(_) => return,
            ScrollDelta::Pixels(d) => {
                let paused = self
                    .pan_at
                    .replace(now)
                    .is_none_or(|t| now.duration_since(t).as_millis() > 180);
                if paused || ev.touch_phase == gpui::TouchPhase::Started {
                    self.pan = crate::swipe::Swipe::default();
                }
                let (x, y) = (f32::from(d.x), f32::from(d.y));
                self.pan.moved(x, y);
                if self.pan.travel().is_none() {
                    // Not decided yet: the page must not take a sideways start for its own.
                    if x.abs() > y.abs() {
                        cx.stop_propagation();
                    }
                    return;
                }
                (x, false)
            }
        };
        cx.stop_propagation();
        if px != 0.0 {
            self.strip.wheel(-px, coarse, now);
            cx.notify();
        }
    }

    /// The very next list episode airing within [`UP_NEXT_SECS`], found in one scan without
    /// cloning covers or sorting.
    fn next_up(&self, now: i64, cx: &App) -> Option<(SharedString, i64)> {
        let state = self.state.read(cx);
        let filter = self.filter.as_ref();
        let my_list = Shown::of(state);
        airing_between(&state.airing, now, now + UP_NEXT_SECS)
            .iter()
            .find_map(|a| {
                let r = state.row(a.anime_id)?;
                if !my_list.has(r, false) {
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

    /// Move the strip on to this frame, and the page with it while it is dragged.
    fn tick(&mut self, sizes: DayLayout, range: (i32, i32), window: &mut Window, cx: &App) {
        let days = self.days_in_view(cx);
        self.strip
            .set_range(sizes.step(), range.0, range.1 - days + 1);
        self.strip
            .set_scroll_max(f32::from(self.scroll.max_offset().y));
        if self.strip.tick(Instant::now(), cx.reduce_motion()) {
            window.request_animation_frame();
        }
        if let Some(y) = self.strip.scroll() {
            let mut offset = self.scroll.offset();
            offset.y = px(-y);
            self.scroll.set_offset(offset);
        }
    }

    /// The whole page: the notices under the header, then the days.
    fn page(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let now = AppState::now();
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let show_all = self.show_all;
        // AIR-02 needs AniList; offline the page shows the saved schedule of the list.
        let all = show_all && !offline;
        if offline {
            // Back online, the shown weeks load once more (#250).
            self.all_airing_failed.clear();
            self.past_failed.clear();
        }
        let content = f32::from(window.viewport_size().width)
            - Shell::sidebar_width_at_rest(self.state.read(cx), window)
            - 2.0 * layout::PAGE_GUTTER;
        let in_view = self.days_in_view(cx);
        let sizes = day_layout(content, f32::from(window.rem_size()), in_view);
        let range = if all { ALL_DAYS } else { LIST_DAYS };
        self.tick(sizes, range, window, cx);

        let first = self.strip.day();
        let shown = first..=first + in_view - 1;
        let drawn = drawn_days(self.strip.at(), in_view, range);
        self.check_days(now, all, cx);
        if !self.strip.is_rushing() && !offline {
            if all {
                self.load_all_airing(now, drawn.clone(), cx);
            } else {
                self.load_past(now, drawn.clone(), cx);
            }
        }
        let days: Vec<(i32, DayContent)> = drawn
            .map(|day| {
                let (loaded, failed) = if all {
                    let start = Self::week_start(now, day);
                    (
                        self.all_airing.contains_key(&start),
                        self.all_airing_failed.contains_key(&start),
                    )
                } else {
                    match self.missing_past(now, day, cx) {
                        None => (true, false),
                        Some(block) => (false, self.past_failed.contains_key(&block)),
                    }
                };
                let built = self.day(now, day, all, cx);
                (day, DayContent::new(built, loaded, !failed && !offline))
            })
            .collect();
        if !self.strip.is_rushing() {
            self.load_mappings_for_days(&days, all, cx);
        }
        self.anchors.borrow_mut().clear();
        let next = self.next_up(now, cx);
        // All airing reports its own failure, kept with the week it belongs to (#250).
        let error = if all {
            shown
                .clone()
                .find_map(|day| {
                    self.all_airing_failed
                        .get(&Self::week_start(now, day))
                        .cloned()
                })
                .flatten()
        } else {
            let past = shown.clone().find_map(|day| {
                let block = self.missing_past(now, day, cx)?;
                self.past_failed.get(&block).cloned()
            });
            self.error.clone().or_else(|| past.flatten())
        };

        let header = self.schedule_header(theme, now, shown, &days, next.as_ref(), all, cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .px(px(layout::PAGE_GUTTER))
            .pb(px(PAGE_BOTTOM));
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
        // A failed update never reads as an empty schedule: the saved one stays (C4).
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
                                this.all_airing_failed.clear();
                            } else {
                                this.refresh(true, cx);
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        // Only on today: the way back in time stays open.
        if !all && next.is_none() && self.strip.is_on(0) && self.nothing_at_all(now, cx) {
            if error.is_none() {
                page = page.child(self.empty_schedule(theme, cx));
            }
        } else {
            page = page.child(self.day_columns(theme, now, days, all, sizes, window, cx));
        }
        let page = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(header)
            .child(page);
        seiton_ui::scroll::scroll_column(PAGE_SCROLL, &self.scroll, page)
    }

    /// Whether My list has no airing episode left under the filters, on any day from last week on.
    fn nothing_at_all(&self, now: i64, cx: &App) -> bool {
        let state = self.state.read(cx);
        let (last_week, today) = (day_start(now, -7), day_start(now, 0));
        let my_list = Shown::of(state);
        !airing_between(&state.airing, last_week, i64::MAX)
            .iter()
            .any(|a| {
                state.row(a.anime_id).is_some_and(|r| {
                    my_list.has(r, a.airing_at < today)
                        && (self.filter.is_empty()
                            || r.title.to_lowercase().contains(self.filter.as_ref()))
                })
            })
    }

    /// AIR-01: the days in view (the picker), a summary line, then the toolbar.
    #[allow(clippy::too_many_arguments)]
    fn schedule_header(
        &mut self,
        theme: &Theme,
        now: i64,
        shown: std::ops::RangeInclusive<i32>,
        days: &[(i32, DayContent)],
        next: Option<&(SharedString, i64)>,
        all: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let first = day_start(now, *shown.start());
        let range = days_title(local_date(first), local_date(day_start(now, *shown.end())));

        let mut summary: Vec<AnyElement> = Vec::new();
        let in_view = || days.iter().filter(|(day, _)| shown.contains(day));
        if in_view().any(|(_, d)| matches!(d, DayContent::Loading)) {
            summary.push(div().child("Loading schedule\u{2026}").into_any_element());
        } else if in_view().all(|(_, d)| matches!(d, DayContent::Loaded(_))) {
            let sum = |of: fn(&CachedDay) -> usize| -> usize {
                in_view()
                    .map(|(_, d)| match d {
                        DayContent::Loaded(d) => of(d),
                        _ => 0,
                    })
                    .sum()
            };
            let total = sum(|d| d.count);
            let mut count = format!("{total} episode{}", if total == 1 { "" } else { "s" });
            if all {
                count.push_str(&format!(
                    " \u{b7} {} on your list",
                    sum(|d| d.on_list_count)
                ));
            }
            summary.push(div().child(count).into_any_element());
        }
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

        // The title is the days in view, and a date picker (C1).
        let picker = self.day_picker(theme, range, first, all, cx);
        // The arrows come first: after the range they would jump as its width changes, away
        // from a pointer clicking through the days.
        let title = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(16.0))
            .child(self.day_nav(theme, now, shown, all, cx))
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

    /// Earlier, back to today, later: beside the days they move.
    fn day_nav(
        &self,
        theme: &Theme,
        now: i64,
        shown: std::ops::RangeInclusive<i32>,
        all: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let days = self.days_in_view(cx);
        let (from, to) = (
            day_start(now, *shown.start()),
            day_start(now, *shown.end() + 1),
        );
        let (before, after) = if all {
            (false, false)
        } else {
            self.waiting_outside(from, to, cx)
        };
        // An episode that way needs the user.
        let dotted = |button: Stateful<Div>, dot: bool| {
            div().relative().child(button).when(dot, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(theme.warning),
                )
            })
        };
        let on_today = self.strip.is_on(0);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(dotted(
                icon_button(theme, Icon::ChevronLeft, true)
                    .id("days-prev")
                    .on_click(cx.listener(move |this, _, _, cx| this.step_days(-days, cx))),
                before,
            ))
            .child(
                btn_ghost(theme, "Today")
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .id("days-today")
                    .when(on_today, |el| el.opacity(0.45).cursor(CursorStyle::Arrow))
                    .when(!on_today, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| this.go_to(0, cx)))
                    }),
            )
            .child(dotted(
                icon_button(theme, Icon::ChevronRight, true)
                    .id("days-next")
                    .on_click(cx.listener(move |this, _, _, cx| this.step_days(days, cx))),
                after,
            ))
    }

    /// Whether an episode of My list that needs the user aired before `from`, or airs from `to` on.
    fn waiting_outside(&self, from: i64, to: i64, cx: &App) -> (bool, bool) {
        let state = self.state.read(cx);
        let failed = state.torrent.failed_episodes();
        if state.torrent.choices.is_empty()
            && state.torrent.no_match.is_empty()
            && failed.is_empty()
        {
            return (false, false);
        }
        let my_list = Shown::of(state);
        let (today, mut found) = (day_start(AppState::now(), 0), (false, false));
        for a in state.airing.iter() {
            let key = (a.anime_id, a.episode);
            if (from..to).contains(&a.airing_at)
                || !(state.torrent.needs_pick(a.anime_id, a.episode) || failed.contains(&key))
                || !state
                    .row(a.anime_id)
                    .is_some_and(|r| my_list.has(r, a.airing_at < today))
            {
                continue;
            }
            if a.airing_at < from {
                found.0 = true;
            } else {
                found.1 = true;
            }
        }
        found
    }

    /// Three days or seven, in the look of the Cards/Table switch.
    fn day_switch(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "schedule-days";
        let week = self.days_in_view(cx) == 7;
        let mut track = segment_track(theme, KEY).bg(theme.bg.opacity(0.62));
        for (ix, (glyph, label)) in [(Icon::Days3, "3 days"), (Icon::Days7, "7 days")]
            .into_iter()
            .enumerate()
        {
            let seven = ix == 1;
            track = track.child(
                segment_icon(theme, KEY, ix, glyph, seven == week)
                    .id((KEY, ix))
                    .tooltip(text_tooltip(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_week(seven, cx))),
            );
        }
        track
    }

    /// The status filter, the filter field, My list / All airing and how many days. The toolbar hangs from the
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
                                .tooltip(text_tooltip("Only applies to My list")),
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
            .child(self.day_switch(theme, cx))
    }

    /// How fresh the schedule is, and the way to refresh it. Its text changes with the page's
    /// state, so it sits on the summary's row, where its width moves nothing else.
    fn schedule_stamp(&self, theme: &Theme, now: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = self.state.read(cx);
        let offline = state.connectivity == Connectivity::Offline;
        let fetched = state.airing_fetched_at;
        let busy = self.all_airing_busy || self.past_busy;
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
        self.all_airing_failed.clear();
        if self.select_open == Some(STATUS_MENU) {
            self.select_open = None;
        }
        cx.notify();
    }

    /// Show the shows of a status, or not. The filter is kept: it also decides which shows
    /// download by themselves (#438).
    fn toggle_status(&mut self, status: ListStatus, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.update_torrent_settings(|t| {
                let hidden = &mut t.automatic.hidden_statuses;
                match hidden.iter().position(|h| *h == status) {
                    Some(ix) => drop(hidden.remove(ix)),
                    None => hidden.push(status),
                }
            });
            cx.notify();
        });
        cx.notify();
    }

    /// AIR-01: which list statuses the schedule shows.
    /// `all`: All airing is on, so the statuses do not apply and the trigger does nothing.
    fn status_filter(&mut self, theme: &Theme, all: bool, cx: &mut Context<Self>) -> Div {
        let automatic = &self.state.read(cx).torrent.settings.automatic;
        let hidden = STATUSES.map(|(s, _)| automatic.hidden_statuses.contains(&s));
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
                let card = popover_card(theme).w(px(200.0)).children(
                    STATUSES.into_iter().enumerate().map(|(i, (status, name))| {
                        select_row(theme, name, !hidden[i])
                            .id(ElementId::from(SharedString::from(format!(
                                "schedule-status-{i}"
                            ))))
                            // Stays open so several statuses can be switched in a row.
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_status(status, cx);
                            }))
                    }),
                );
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

    /// My list has nothing airing on any day: the title, and the way out as a button.
    fn empty_schedule(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let offline = self.state.read(cx).connectivity == Connectivity::Offline;
        let title = if self.filter.is_empty() {
            "Nothing airing"
        } else {
            "No matches"
        };
        empty_state(theme, Icon::Calendar, title, "")
            .py(px(56.0))
            .when(!offline, |el| {
                el.child(
                    div().mt(px(6.0)).child(
                        btn_ghost(theme, "Show all airing")
                            .id("empty-all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_all_airing(cx);
                            })),
                    ),
                )
            })
    }

    /// AIR-01: the strip of day columns, each placed by where the strip is. It reaches over the
    /// page gutters, so a day slides out under the page's edge.
    #[allow(clippy::too_many_arguments)]
    fn day_columns(
        &self,
        theme: &Theme,
        now: i64,
        days: Vec<(i32, DayContent)>,
        all: bool,
        sizes: DayLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let at = self.strip.at();
        let (rem, scale) = (window.rem_size(), window.scale_factor());
        let mut tallest = 0.0_f32;
        let columns: Vec<AnyElement> = days
            .into_iter()
            .map(|(day, content)| {
                let (column, h) = self.day_column(theme, now, day, content, all, sizes, rem, cx);
                tallest = tallest.max(h);
                // On whole device pixels, so the lines and the text of a card move as one.
                let x = layout::PAGE_GUTTER + (day as f32 - at) * sizes.step();
                column
                    .absolute()
                    .top_0()
                    .left(px((x * scale).round() / scale))
                    .into_any_element()
            })
            .collect();

        // Down to the bottom of the window, so there is always something to take hold of. It
        // also keeps a shorter day coming into view from pulling the page up under the pointer.
        let scrolled = -f32::from(self.scroll.offset().y);
        let max_scroll = f32::from(self.scroll.max_offset().y);
        let view = f32::from(self.scroll.bounds().size.height) - self.strip_top.get() - PAGE_BOTTOM;
        let at_rest = !self.strip.is_moving() && !self.strip.is_held();
        let (height, back) = strip_height(tallest, view, scrolled, max_scroll, at_rest);
        if let Some(last) = back {
            seiton_ui::scroll::glide_to(PAGE_SCROLL, &self.scroll, -last, cx);
        }
        let between = !self.strip.is_on(self.strip.day());
        let strip = div()
            .id("schedule-strip")
            .relative()
            .mx(px(-layout::PAGE_GUTTER))
            .h(px(height))
            .overflow_hidden()
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .children(columns)
            .child(self.strip_pointer(cx))
            // Over the cards while dragging: they neither light up nor take the click.
            .when(self.strip.is_dragging(), |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ClosedHand),
                )
            });
        // The page's own edge fade ends where another begins, so this one does all four edges.
        strip_faded(
            &self.scroll,
            between.then_some(layout::PAGE_GUTTER - 6.0),
            strip,
        )
    }

    /// Follows the pointer anywhere in the window while the button is down, and measures where
    /// the strip starts in the page.
    fn strip_pointer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (top, scroll) = (self.strip_top.clone(), self.scroll.clone());
        let page = cx.weak_entity();
        canvas(
            move |bounds, _, _| {
                top.set(f32::from(
                    bounds.top() - scroll.bounds().top() - scroll.offset().y,
                ));
            },
            move |_, _, window, _| {
                let moved = page.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = moved.update(cx, |this, cx| this.on_move(ev, window, cx));
                    }
                });
                // Bubbling reaches this before the cards, which were drawn earlier.
                let released = page.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble
                        && ev.button == MouseButton::Left
                        && released
                            .update(cx, |this, cx| this.on_release(cx))
                            .unwrap_or(false)
                    {
                        cx.stop_propagation();
                    }
                });
                // The wheel takes the page over from a drag that still glides.
                window.on_mouse_event(move |_: &ScrollWheelEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = page.update(cx, |this, _| this.strip.leave_scroll());
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Load cached AniZip episode mappings off the UI thread so cards show real episode titles.
    /// My list shows may fetch if stale; All airing reads the local cache only so scrolling
    /// through dozens of shows never spams HTTP requests.
    fn load_mappings_for_days(
        &mut self,
        days: &[(i32, DayContent)],
        all: bool,
        cx: &mut Context<Self>,
    ) {
        let mut missing: Vec<(AnimeId, bool)> = Vec::new();
        for (_, content) in days {
            let day = match content {
                DayContent::Loaded(d) | DayContent::Unknown(d) => d,
                DayContent::Loading => continue,
            };
            for group in day.groups.iter() {
                for slot in &group.slots {
                    self.mappings.entry(slot.id).or_insert_with(|| {
                        missing.push((slot.id, !all || slot.entry.is_some()));
                        None
                    });
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let sync = self.state.read(cx).services.sync.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let mut loaded = Vec::with_capacity(missing.len());
            for (id, may_fetch) in missing {
                let mapping = if may_fetch {
                    sync.mapping(id).await.ok().flatten()
                } else {
                    sync.cached_mapping(id)
                };
                if let Some(m) = mapping {
                    loaded.push((id, Arc::new(m)));
                }
            }
            loaded
        });
        cx.spawn(async move |this, cx| {
            let Ok(loaded) = task.await else {
                return;
            };
            if loaded.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                for (id, m) in loaded {
                    this.mappings.insert(id, Some(m));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Real episode title from the loaded AniZip mapping, when known (and not a whole-show or
    /// movie card). Missing titles return `None`, leaving only `"Ep 7"`.
    fn episode_title(&self, slot: &Slot) -> Option<SharedString> {
        if slot.last.is_some() || slot.label == "Movie" {
            return None;
        }
        self.mappings
            .get(&slot.id)?
            .as_deref()?
            .episode(slot.episode)?
            .best_title()
            .filter(|t| !t.trim().is_empty())
            .map(|t| SharedString::from(t.to_owned()))
    }

    /// Anchor for `(id, episode, last)` when its card is currently on screen, so
    /// `ReleaseNotFound` opens the small Releases popup below that button (or nothing if it
    /// scrolled off screen).
    pub(crate) fn visible_episode_anchor(
        &self,
        id: AnimeId,
        episode: u32,
        last: Option<u32>,
    ) -> Option<(EpisodeRef, Bounds<Pixels>)> {
        let anchors = self.anchors.borrow();
        let (of, place) = anchors.get(&(id, episode, last))?;
        let at = place.get();
        in_view(at, self.scroll.bounds()).then(|| (of.clone(), at))
    }

    /// One day: its header and its timeline on a rail, with its height; today carries the accent
    /// and a line at the current time.
    #[allow(clippy::too_many_arguments)]
    fn day_column(
        &self,
        theme: &Theme,
        now: i64,
        ix: i32,
        day: DayContent,
        all: bool,
        sizes: DayLayout,
        rem: Pixels,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let head_h = ui_size(HEAD_H);
        let top = f32::from(head_h.to_pixels(rem)) + HEAD_GAP;
        let column = div()
            .w(px(sizes.column))
            .flex()
            .flex_col()
            .gap(px(HEAD_GAP));
        let (day, loaded) = match day {
            DayContent::Loading => (None, false),
            DayContent::Unknown(day) => (Some(day), false),
            DayContent::Loaded(day) => (Some(day), true),
        };
        let Some(day) = day else {
            let blocks = 1 + (ix.unsigned_abs() as usize * 5) % 3;
            let track = rail(theme, false)
                .gap(px(sizes.group_gap))
                .children((0..blocks).map(|_| {
                    div()
                        .h(px(SKELETON_H))
                        .rounded(px(layout::PANEL_RADIUS))
                        .bg(wash(wash_level::HOVER))
                }));
            let h = blocks as f32 * (SKELETON_H + sizes.group_gap);
            return (
                column.child(div().flex_none().h(head_h)).child(track),
                top + h,
            );
        };
        let is_today = day.is_today;
        let head = div()
            .flex_none()
            .h(head_h)
            .flex()
            .flex_row()
            .items_end()
            .gap(px(layout::SPACE_XS_SM))
            .when(day.end <= now, |el| el.opacity(0.72))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_PAGE_TITLE))
                    .line_height(ui_size(HEAD_H))
                    .font_features(tabular())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(is_today, |el| el.text_color(theme.accent))
                    .child(day.day_num.clone()),
            )
            .child(
                div()
                    .pb(px(layout::SPACE_2XS))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .whitespace_nowrap()
                    .text_color(if is_today {
                        theme.accent
                    } else {
                        theme.text_muted
                    })
                    .child(day.head_label.clone()),
            );
        let (rows, total_h, now_at_top) = layout_day_rows(&day.groups, is_today, now, sizes);
        let mut track = rail(theme, now_at_top).when(now_at_top, |el| {
            el.child(
                now_line(theme, now, true)
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-(HEAD_GAP + sizes.now_h) / 2.0)),
            )
        });
        let mut height = 0.0;
        if day.groups.is_empty() {
            let line = f32::from(ui_size(20.0).to_pixels(rem));
            height += line + sizes.group_gap;
            let empty = div()
                .h(px(line))
                .flex()
                .items_center()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint);
            track = track.child(if loaded {
                empty.child("No episodes")
            } else {
                empty.child(icon(Icon::Offline).size(px(14.0)))
            });
        }
        height += total_h;
        if !rows.is_empty() {
            let theme = theme.clone();
            track = track.child(WindowedDay {
                rows,
                total_h,
                render: Box::new(cx.processor(move |this, kind, window, cx| {
                    match kind {
                        DayRowKind::TimeHeader(gi) => this
                            .airing_time_header(&theme, now, &day.groups[gi], all, sizes, cx)
                            .into_any_element(),
                        DayRowKind::NowLine => now_line(&theme, now, false).into_any_element(),
                        DayRowKind::Card(gi, si) => this
                            .airing_card(
                                &theme,
                                now,
                                &day.groups[gi].slots[si],
                                all,
                                sizes,
                                window,
                                cx,
                            )
                            .into_any_element(),
                    }
                })),
                built: Vec::new(),
            });
        }
        let bottom_pad = if sizes.three_day { 0.0 } else { 2.0 * CARD_PAD };
        (column.child(head).child(track), top + height + bottom_pad)
    }

    /// Derive the `EpisodeRef` and `CardView` for `slot` from `AppState`.
    fn slot_card_view(&self, slot: &Slot, now: i64, all: bool, cx: &App) -> (EpisodeRef, CardView) {
        let state = self.state.read(cx);
        let id = slot.id;
        let aired = slot.at <= now;
        let on_list = slot.entry.is_some();
        let progress = slot.entry.map(|(p, _)| p);
        let watched = aired && progress.is_some_and(|p| slot.end() <= p);
        let my_list = Shown::of(state);
        let follows = state.row(id).is_some_and(|r| my_list.has(r, false));
        let library = state.library();
        let play = slot.play();
        let file = library.is_some_and(|l| l.episodes(id).contains(&play));
        let away = library.is_some_and(|l| l.away(id).contains(&play));
        let resume = file
            .then(|| state.resume_position(id, play))
            .flatten()
            .filter(|p| p.position_secs >= 1.0 && p.fraction() < 0.98)
            .map(|p| (p.position_secs, p.fraction()));
        let download = (!file && !away)
            .then(|| state.episode_download_range(id, slot.episode, slot.end()))
            .flatten();
        let needs_pick = !file
            && !away
            && !download.as_ref().is_some_and(|d| d.is_download())
            && state.torrent.needs_pick(id, slot.episode);
        let off = follows && state.downloads_off(id);
        let view = card_view(&CardInput {
            file,
            away,
            aired,
            watched,
            resume,
            all,
            on_list,
            off,
            needs_pick,
            at: slot.at,
            now,
            download: download.as_ref(),
        });
        let of = EpisodeRef {
            id,
            n: slot.episode,
            last: slot.last,
            label: slot.label.clone(),
            aired,
            follows,
        };
        (of, view)
    }

    /// The time and countdown header on the rail for one airing group.
    fn airing_time_header(
        &self,
        theme: &Theme,
        now: i64,
        group: &CachedTimeGroup,
        all: bool,
        sizes: DayLayout,
        cx: &App,
    ) -> Div {
        let at = group.at;
        let aired = at <= now;
        let dot = group
            .slots
            .iter()
            .map(|slot| self.slot_card_view(slot, now, all, cx).1.rail_dot)
            .max()
            .unwrap_or(if group.own && !aired {
                RailDot::Accent
            } else {
                RailDot::Faint
            });
        div()
            .relative()
            .h(px(sizes.time_h))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(rail_dot(dot.color(theme), 5.5))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .font_features(tabular())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .text_color(if aired { theme.text_muted } else { theme.text })
                    .child(group.time_label.clone()),
            )
            // No room beside the time in the narrowest columns.
            .when(!aired && sizes.fit != CardFit::Bare, |el| {
                let soon = at - now < SOON_SECS;
                el.child(
                    div()
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .font_features(tabular())
                        .whitespace_nowrap()
                        .when(soon, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                        .text_color(if soon { theme.accent } else { theme.text_faint })
                        .child(relative_airing(at, now)),
                )
            })
    }

    /// AIR-03/05: 3-day B3 card or 7-day compact card.
    #[allow(clippy::too_many_arguments)]
    fn airing_card(
        &self,
        theme: &Theme,
        now: i64,
        slot: &Slot,
        all: bool,
        sizes: DayLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (of, view) = self.slot_card_view(slot, now, all, cx);
        if sizes.three_day {
            self.airing_card_b3(theme, now, slot, of, view, all, sizes, window, cx)
        } else {
            self.airing_card_week(theme, now, slot, of, view, all, sizes, window, cx)
        }
    }

    /// Render the shared split download button for `slot`, recording its bounds in `self.anchors`.
    #[allow(clippy::too_many_arguments)]
    fn render_split_button(
        &self,
        theme: &Theme,
        slot: &Slot,
        of: &EpisodeRef,
        spec: &ButtonSpec,
        compact: bool,
        icon_only: bool,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let place = Place::default();
        self.anchors.borrow_mut().insert(
            (slot.id, slot.episode, slot.last),
            (of.clone(), place.clone()),
        );
        let label = spec.label.filter(|_| !icon_only).map(SharedString::from);
        let tooltip = spec.tooltip.or(spec.label.filter(|_| icon_only));
        let releases = of.has_card(self.state.read(cx));
        let SplitButtonParts {
            frame,
            main,
            chevron,
        } = split_button(theme, spec.tone, spec.glyph, label, compact, releases);

        let (id, ep, last) = (slot.id, slot.episode, slot.last);
        let action = spec.action;
        let of_pick = of.clone();
        let place_pick = place.clone();
        let main = main
            .id(SharedString::from(format!("{key}-sb-main")))
            .when_some(tooltip, |el, tip| el.tooltip(text_tooltip(tip)))
            // Also when disabled: a click on it must not open the anime under it.
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.strip.is_dragging() {
                    return;
                }
                match action {
                    SplitAction::ClickDownload => {
                        this.state
                            .update(cx, |s, cx| s.click_download(id, ep, last, cx));
                    }
                    SplitAction::Pick => {
                        cx.emit(ScheduleEvent::Releases(of_pick.clone(), place_pick.get()));
                    }
                    SplitAction::None => {}
                }
            }));

        let of_chev = of.clone();
        let place_chev = place.clone();
        let chevron = chevron.map(|chevron| {
            chevron
                .id(SharedString::from(format!("{key}-sb-chev")))
                .tooltip(text_tooltip("Releases"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.strip.is_dragging() {
                        return;
                    }
                    cx.emit(ScheduleEvent::Releases(of_chev.clone(), place_chev.get()));
                }))
        });

        frame.child(track(&place)).child(main).children(chevron)
    }

    /// Poster for a Schedule card: plays on disk (ring on it), opens the anime otherwise.
    #[allow(clippy::too_many_arguments)]
    fn card_poster(
        &self,
        theme: &Theme,
        slot: &Slot,
        view: &CardView,
        all: bool,
        on_list: bool,
        width: f32,
        key: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let height = (width / ASPECT).round();
        let radius = poster::radius(width);
        let img_opacity = if view.quiet {
            0.64
        } else if view.upcoming_far {
            0.78
        } else {
            1.0
        };
        let cover = self
            .slot_poster(theme, slot, width, cx)
            .when(img_opacity < 1.0, |p| p.opacity(img_opacity))
            .when(all && on_list, |p| p.border_2().border_color(theme.accent));
        let wrap = div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .child(cover);

        if view.poster == PosterMode::OpenAnime {
            return wrap.into_any_element();
        }

        let poster_key = SharedString::from(format!("{key}-poster"));
        let hover = hover_amount(&poster_key, window, cx);
        let white = grey(255);
        let ring_size = if width >= 74.0 { 36.0 } else { 30.0 };
        let glyph_size = if width >= 74.0 { 14.0 } else { 12.0 };
        let (scrim_alpha, ring_opacity) = match view.poster {
            PosterMode::PlayVisible => (0.24 + 0.20 * hover, 1.0),
            PosterMode::PlayHover => (0.44 * hover, hover),
            PosterMode::OpenAnime => unreachable!(),
        };
        let ring = div()
            .size(px(ring_size))
            .rounded_full()
            .border_1()
            .border_color(blend(white.opacity(0.62), theme.solid, hover))
            .bg(blend(grey(0).opacity(0.44), theme.solid, hover))
            .flex()
            .items_center()
            .justify_center()
            .opacity(ring_opacity)
            .child(icon(Icon::Play).size(px(glyph_size)).text_color(blend(
                white,
                theme.on_solid,
                hover,
            )));

        let (id, play) = (slot.id, slot.play());
        wrap.id(poster_key.clone())
            .cursor_pointer()
            .on_hover(hover_listener(poster_key, window))
            .child(
                clip::layer(radius)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(grey(0).opacity(scrim_alpha))
                    .child(ring),
            )
            .children(
                view.resume_bar
                    .map(|p| foot_bar(theme, width, height, radius, p)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.strip.is_dragging() {
                    return;
                }
                this.state.update(cx, |s, cx| s.play_episode(id, play, cx));
            }))
            .into_any_element()
    }

    /// Design B3 card (3-day view): fixed height, poster left, title + "Ep · name" top,
    /// reserved download bar slot + status / split button pinned to the poster's bottom edge.
    #[allow(clippy::too_many_arguments)]
    fn airing_card_b3(
        &self,
        theme: &Theme,
        now: i64,
        slot: &Slot,
        of: EpisodeRef,
        view: CardView,
        all: bool,
        sizes: DayLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let aired = slot.at <= now;
        let on_list = slot.entry.is_some();
        let progress = slot.entry.map(|(p, _)| p);
        let key = format!("air-{}-{}", slot.id.0, slot.episode);
        let behind_count = progress
            .filter(|_| aired && slot.last.is_none())
            .and_then(|p| behind(slot.episode, p));
        let behind_pill = behind_count.map(|n| {
            div()
                .flex_none()
                .h(px(16.0))
                .px(px(layout::SPACE_XS_SM))
                .rounded_full()
                .bg(theme.accent_strong)
                .text_color(theme.on_accent)
                .text_size(ui_size(layout::TEXT_TINY))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .font_features(tabular())
                .whitespace_nowrap()
                .flex()
                .items_center()
                .child(format!("{n} behind"))
        });
        let (pill_beside, pill_below) = if sizes.behind_below {
            (None, behind_pill)
        } else {
            (behind_pill, None)
        };
        // Next to the pill on a narrow card there is no room for more than the number.
        let crowded = pill_below.is_some();
        let ep_title = self.episode_title(slot).filter(|_| !crowded);

        let mut ep_row = div()
            .h(px(18.0))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_XS_SM))
            .text_size(ui_size(layout::TEXT_SMALL))
            .whitespace_nowrap()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .font_features(tabular())
                    .text_color(theme.text_muted)
                    .child(slot.label.clone()),
            );
        if all && on_list && !crowded {
            ep_row = ep_row
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child("\u{b7}"),
                )
                .child(
                    div()
                        .flex_none()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.accent)
                        .child("In list"),
                );
        }
        if let Some(name) = ep_title {
            ep_row = ep_row
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.text_faint)
                        .child("\u{b7}"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.text_faint)
                        .child(name),
                );
        }
        if let Some(pill) = pill_below {
            ep_row = ep_row.child(div().flex_1()).child(pill);
        }

        // Top of the capitals sits level with the poster's top edge (trim half-leading above
        // the 14px cap height in an 18px line box).
        let title_row = div()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(layout::SPACE_SM))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mt(px(-3.0))
                    .text_size(ui_size(layout::TEXT_FIELD))
                    .line_height(ui_size(18.0))
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_color(if view.quiet {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .when(!view.quiet, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .child(slot.title.clone()),
            )
            .children(pill_beside);

        let head_block = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_XS))
            .child(title_row)
            .child(ep_row);

        let dl_row = render_dl_row(
            theme,
            ElementId::Name(SharedString::from(format!("{key}-dl"))),
            view.dl,
        );

        // A narrow card has no room for words beside a written button, or for speed and time.
        let narrow = sizes.behind_below;
        let status = view.status.clone().map(|mut line| {
            if narrow && let Some(text) = &line.text {
                let last = text.rsplit(" \u{b7} ").next().unwrap_or(text);
                line.text = Some(SharedString::from(last.to_owned()));
            }
            line
        });
        let icon_only = narrow && status.as_ref().is_some_and(|line| line.text.is_some());

        let foot_row = div()
            .h(ui_size(layout::CONTROL_H))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout::SPACE_SM))
            .child(render_status(
                theme,
                ElementId::Name(SharedString::from(format!("{key}-spin"))),
                status.as_ref(),
            ))
            .children(view.button.as_ref().map(|spec| {
                self.render_split_button(
                    theme,
                    slot,
                    &of,
                    spec,
                    sizes.compact_button,
                    icon_only,
                    &key,
                    cx,
                )
            }));

        let bottom_block = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(sizes.bottom_gap))
            .child(dl_row)
            .child(foot_row);

        let right = div()
            .flex_1()
            .min_w_0()
            .h(px(sizes.inner_h))
            .flex()
            .flex_col()
            .justify_between()
            .child(head_block)
            .child(bottom_block);

        let (card_bg, card_border) = if view.quiet {
            (
                wash(wash_level::SUBTLE).opacity(0.6),
                theme.border.opacity(0.75),
            )
        } else {
            (wash(wash_level::SUBTLE), theme.border)
        };
        let hover_border = theme.border_strong;

        let card = div()
            .id(ElementId::NamedInteger(
                "air-card".into(),
                (u64::from(slot.id.0) << 20) | u64::from(slot.episode),
            ))
            .w(px(sizes.card_w()))
            .h(px(sizes.card_h()))
            .p(px(sizes.pad))
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(card_border)
            .bg(card_bg)
            .hover(move |s| s.bg(wash(wash_level::HOVER)).border_color(hover_border))
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(sizes.card_gap))
            .when(sizes.cover_w > 0.0, |el| {
                el.child(self.card_poster(
                    theme,
                    slot,
                    &view,
                    all,
                    on_list,
                    sizes.cover_w,
                    &key,
                    window,
                    cx,
                ))
            })
            .child(right);
        opens(card, of, self.preview_fn(slot.id, cx), cx)
    }

    /// Seven-day compact card: keeps its compact layout with the same words, icons and colours
    /// as Design B3, and no download button on disk or disconnected drives.
    #[allow(clippy::too_many_arguments)]
    fn airing_card_week(
        &self,
        theme: &Theme,
        now: i64,
        slot: &Slot,
        of: EpisodeRef,
        view: CardView,
        all: bool,
        sizes: DayLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let fit = sizes.fit;
        let aired = slot.at <= now;
        let on_list = slot.entry.is_some();
        let progress = slot.entry.map(|(p, _)| p);
        let key = format!("air7-{}-{}", slot.id.0, slot.episode);
        let behind_count = progress
            .filter(|_| aired && slot.last.is_none())
            .and_then(|p| behind(slot.episode, p));

        let mut meta = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x(px(layout::SPACE_XS_SM))
            .gap_y(px(layout::SPACE_2XS))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .font_features(tabular())
                    .child(slot.label.clone()),
            );
        if all && on_list && fit != CardFit::Bare {
            meta = meta.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme.accent)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("In list"),
            );
        }
        if let Some(n) = behind_count {
            meta = meta.child(
                div()
                    .flex_none()
                    .px(px(layout::SPACE_XS_SM))
                    .rounded_full()
                    .bg(theme.accent_strong)
                    .text_color(theme.on_accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .font_features(tabular())
                    .whitespace_nowrap()
                    .child(format!("{n} behind")),
            );
        }

        let status_row = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(layout::SPACE_XS))
            .child(render_status(
                theme,
                ElementId::Name(SharedString::from(format!("{key}-spin"))),
                view.status.as_ref(),
            ))
            .children(
                view.button
                    .as_ref()
                    .filter(|_| fit == CardFit::Beside)
                    .map(|spec| {
                        self.render_split_button(theme, slot, &of, spec, true, true, &key, cx)
                    }),
            );

        let body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(layout::SPACE_2XS))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_BODY))
                    .line_height(ui_size(17.0))
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_color(if view.quiet {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .when(!view.quiet, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .child(slot.title.clone()),
            )
            .child(meta)
            .child(status_row);

        let card = div()
            .id(ElementId::NamedInteger(
                "air-card".into(),
                (u64::from(slot.id.0) << 20) | u64::from(slot.episode),
            ))
            .flex()
            .when(fit == CardFit::Beside, |el| {
                el.flex_row().items_start().gap(px(sizes.card_gap))
            })
            .when(fit != CardFit::Beside, |el| {
                el.flex_col().gap(px(layout::SPACE_XS_SM))
            })
            .w(px(sizes.card_w()))
            .h(px(sizes.card_h()))
            .overflow_hidden()
            .p(px(CARD_PAD))
            .rounded(px(layout::CONTROL_RADIUS))
            .hover(|s| s.bg(wash(wash_level::HOVER)))
            .when(fit != CardFit::Bare, |el| {
                el.child(self.card_poster(
                    theme,
                    slot,
                    &view,
                    all,
                    on_list,
                    sizes.cover_w,
                    &key,
                    window,
                    cx,
                ))
            })
            .child(body);
        opens(card, of, self.preview_fn(slot.id, cx), cx)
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
        self.menu_anime.is_some() || self.strip.is_dragging() || self.strip.is_moving()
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
        self.state.update(cx, |s, cx| s.poll_transfers(cx));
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

    /// Whether a shell-level menu, dialog, popover or drawer is open over the page.
    fn has_overlay_open(&self, cx: &App) -> bool {
        self.menu.is_some()
            || self.releases.is_some()
            || self.confirm.is_some()
            || self.palette.is_some()
            || self.setup.open
            || self.select_open.is_some()
            || self.dates.is_open()
            || self.pages.list.batch.is_some()
            || self.pages.browser.matching.is_some()
            || self.torrents.read(cx).is_find_open()
    }

    /// An arrow key: the Schedule moves its days, the anime page flips episode pages on Left
    /// and Right, and the other pages move the focused anime.
    pub(crate) fn arrow_key(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.has_overlay_open(cx) {
            return;
        }
        match self.state.read(cx).page() {
            crate::nav::Page::Schedule => self.schedule.update(cx, |p, cx| p.key(step, cx)),
            crate::nav::Page::Anime(_) if matches!(step, Step::Left | Step::Right) => {
                self.anime.update(cx, |p, cx| p.episode_key(step, cx));
            }
            crate::nav::Page::NowPlaying => self.now_playing.update(cx, |p, cx| p.key(step, cx)),
            _ => self.step_focus(step, false, cx),
        }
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
            ScheduleEvent::Releases(of, at) => self.open_releases(of.clone(), *at, window, cx),
            ScheduleEvent::ClearSearchBox => {
                self.clear_search_box(window, cx);
                self.search.update(cx, |i, cx| i.focus(window, cx));
            }
        }
    }
}

/// A day's timeline: the 1 px vertical rail line centred behind the 7 px dots.
fn rail(theme: &Theme, now_at_top: bool) -> Div {
    let top = if now_at_top { -20.0 } else { 5.0 };
    div().relative().flex().flex_col().pl(px(RAIL_INSET)).child(
        div()
            .absolute()
            .left(px(3.0))
            .top(px(top))
            .bottom_0()
            .w(px(1.0))
            .bg(theme.border_strong),
    )
}

/// The 7 px dot on the rail for the row it sits in (which must be `relative`).
/// Positioned so its center (3.5 px) lands squarely on the 1 px vertical rail at `left: 3 px`.
fn rail_dot(color: gpui::Hsla, top: f32) -> Div {
    div()
        .absolute()
        .left(px(-RAIL_INSET))
        .top(px(top))
        .size(px(7.0))
        .rounded_full()
        .bg(color)
}

/// The current time on today's rail, between what aired and what is coming.
/// When `at_top` is true, it spans from the rail's left edge (`pl = RAIL_INSET`) so its dot sits
/// at `left: 0`.
fn now_line(theme: &Theme, now: i64, at_top: bool) -> Div {
    let dot = div()
        .absolute()
        .left(px(if at_top { 0.0 } else { -RAIL_INSET }))
        .top(px(4.5))
        .size(px(7.0))
        .rounded_full()
        .bg(theme.accent);
    div()
        .relative()
        .h(px(16.0))
        .when(at_top, |el| el.pl(px(RAIL_INSET)))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(layout::SPACE_SM))
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_features(tabular())
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.accent)
        .child(dot)
        .child(local_format(now, "%H:%M"))
        .child(div().flex_1().h(px(1.0)).bg(theme.accent))
}

/// A pointer position for [`Strip`].
fn at(p: gpui::Point<Pixels>) -> (f32, f32) {
    (f32::from(p.x), f32::from(p.y))
}

/// Height of the day strip, and the scroll target when the page should glide back up to the
/// last card. Only scroll room that existed in the previous layout (`max_scroll`) is kept, so a
/// wheel notch or touchpad delta past the end cannot grow the strip.
fn strip_height(
    tallest: f32,
    view: f32,
    raw_scrolled: f32,
    max_scroll: f32,
    at_rest: bool,
) -> (f32, Option<f32>) {
    let view = view.max(0.0);
    let scrolled = raw_scrolled.clamp(0.0, max_scroll.max(0.0));
    let keep = if scrolled > 0.0 {
        scrolled + view
    } else {
        view.floor()
    };
    let height = tallest.max(keep);
    let last = (tallest - view).max(0.0);
    let back = (at_rest && scrolled > last + 1.0).then_some(last);
    (height, back)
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
        ALL_DAYS, COLUMN_GAP, COLUMN_GAP_NARROW, COLUMN_GAP_WIDE, CachedDay, CachedTimeGroup,
        CardFit, DayContent, DayRowKind, LIST_DAYS, Slot, airing_anime, airing_between,
        all_airing_due, behind, card_fit, day_layout, day_offset, day_start, days_title,
        drawn_days, join_whole_shows, layout_day_rows, local_date, local_midnight, relative_airing,
        status_shown, strip_height, visible_day_rows, week_of,
    };

    use std::rc::Rc;

    /// #435: a day that was not loaded is never drawn as one without episodes.
    #[test]
    fn days_not_loaded_do_not_look_empty() {
        let day = |count| {
            Rc::new(CachedDay {
                end: 0,
                is_today: false,
                day_num: "1".into(),
                head_label: "Mon".into(),
                count,
                on_list_count: count,
                groups: Rc::new([]),
            })
        };
        let of = |count, loaded, loading| DayContent::new(day(count), loaded, loading);
        assert!(matches!(of(0, true, false), DayContent::Loaded(_)));
        assert!(matches!(of(0, false, true), DayContent::Loading));
        // Offline or failed, and what is saved of a day while the rest loads.
        assert!(matches!(of(0, false, false), DayContent::Unknown(_)));
        assert!(matches!(of(2, false, true), DayContent::Unknown(_)));
    }

    #[test]
    fn day_column_culls_offscreen_cards() {
        let sizes = day_layout(1400.0, 14.0, 7);
        let groups: Vec<CachedTimeGroup> = (0..15)
            .map(|i| CachedTimeGroup {
                at: 1000 + i * 3600,
                time_label: "12:00".into(),
                own: false,
                slots: vec![Slot {
                    id: seiton_core::AnimeId(i as u32 + 1),
                    title: "Show".into(),
                    episode: 1,
                    last: None,
                    label: "Ep 1".into(),
                    at: 1000 + i * 3600,
                    entry: None,
                    cover: None,
                }],
            })
            .collect();
        let (rows, total_h, now_at_top) = layout_day_rows(&groups, true, 5000, sizes);
        assert!(!now_at_top);
        assert!(total_h > 1800.0);
        assert!(rows.iter().any(|r| r.kind == DayRowKind::NowLine));
        let top_slice = visible_day_rows(&rows, 100.0, 0.0, 700.0);
        assert!(top_slice.start == 0 && top_slice.end < rows.len());
        let off_bottom = visible_day_rows(&rows, 2000.0, 0.0, 700.0);
        assert!(off_bottom.is_empty());

        // When now is before the first episode of today, the now line sits in the 32 px top gap.
        let (rows_top, _, top_flag) = layout_day_rows(&groups, true, 500, sizes);
        assert!(top_flag);
        assert!(!rows_top.iter().any(|r| r.kind == DayRowKind::NowLine));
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
        assert!(all_airing_due(false, false, false));
        // A fetch is running or the week is loaded: wait.
        assert!(!all_airing_due(false, false, true));
        assert!(!all_airing_due(true, false, false));
        // The week failed: no retry from render until something clears it (#250).
        assert!(!all_airing_due(false, true, false));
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
    fn days_are_local_days_from_today() {
        let now = 1_727_700_000; // late September 2024
        assert_eq!(day_start(now, 0), local_midnight(local_date(now)));
        assert!(day_start(now, 0) <= now && now < day_start(now, 1));
        for day in -40..40 {
            let len = day_start(now, day + 1) - day_start(now, day);
            assert!((82_800..=90_000).contains(&len), "day of {len} s");
        }
    }

    #[test]
    fn the_title_names_a_month_once() {
        let title = |a: (i32, u32, u32), b: (i32, u32, u32)| {
            let date = |(y, m, d)| chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap();
            days_title(date(a), date(b))
        };
        assert_eq!(title((2026, 12, 27), (2026, 12, 29)), "Dec 27 \u{2013} 29");
        assert_eq!(title((2026, 12, 30), (2027, 1, 1)), "Dec 30 \u{2013} Jan 1");
    }

    #[test]
    fn a_picked_date_is_its_day() {
        let now = 1_727_700_000; // late September 2024
        for day in [-60, -1, 0, 1, 3] {
            let d = local_date(day_start(now, day));
            let picked = FuzzyDate::new(d.year() as u16, d.month() as u8, d.day() as u8);
            assert_eq!(day_offset(now, picked), Some(day));
        }
        assert_eq!(day_offset(now, FuzzyDate::new(2024, 2, 30)), None);
    }

    #[test]
    fn all_airing_weeks_count_from_today() {
        assert_eq!([-8, -7, -1, 0, 6, 7].map(week_of), [-2, -1, -1, 0, 0, 1]);
    }

    #[test]
    fn a_day_slides_in_on_each_side() {
        assert_eq!(drawn_days(0.0, 3, LIST_DAYS), 0..=2);
        assert_eq!(drawn_days(0.4, 3, LIST_DAYS), 0..=3);
        assert_eq!(drawn_days(-0.4, 3, LIST_DAYS), -1..=2);
        assert_eq!(drawn_days(1.0 - 1e-4, 7, LIST_DAYS), 1..=7);
        // Past an end there is nothing to draw.
        assert_eq!(drawn_days(-364.6, 3, LIST_DAYS), -364..=-362);
        assert_eq!(drawn_days(19.5, 3, LIST_DAYS), 19..=21);
        assert_eq!(drawn_days(100.0, 3, ALL_DAYS), 100..=102);
    }

    #[test]
    fn day_sizes_fit_the_content_and_follow_b3_steps() {
        let week = day_layout(1600.0, 16.0, 7);
        assert_eq!(7.0 * week.column + 6.0 * COLUMN_GAP, 1600.0);
        assert_eq!(week.fit, CardFit::Beside);
        assert_eq!(week.beside_h, 104.0);
        assert_eq!(day_layout(1600.0, 24.0, 7).beside_h, 135.5);
        assert_eq!(day_layout(0.0, 16.0, 7).column, 0.0);
        // At 1320px window width (~1004px content), 7-day cards wrap "N behind" below "Ep N".
        let week_mid = day_layout(1004.0, 16.0, 7);
        assert_eq!(week_mid.fit, CardFit::Above);
        assert!(week_mid.behind_below);
        assert!(week_mid.above_h > day_layout(1300.0, 16.0, 7).above_h);

        // B3 3-day steps: wide (2000px) -> 146 px card, 80x120 poster;
        // 1320px -> 136 px card, 76x114 poster; compact (900px) -> 123 px card, 70x105 poster.
        let wide = day_layout(1680.0, 16.0, 3);
        assert_eq!(3.0 * wide.column + 2.0 * COLUMN_GAP_WIDE, 1680.0);
        assert_eq!(
            (wide.beside_h, wide.cover_w, wide.cover_h),
            (146.0, 80.0, 120.0)
        );
        assert!(!wide.compact_button);

        let mid = day_layout(1004.0, 16.0, 3);
        assert_eq!(3.0 * mid.column + 2.0 * COLUMN_GAP_NARROW, 1004.0);
        assert_eq!(
            (mid.beside_h, mid.cover_w, mid.cover_h),
            (136.0, 76.0, 114.0)
        );
        assert!(mid.compact_button);

        let small = day_layout(768.0, 16.0, 3);
        assert_eq!(
            (small.beside_h, small.cover_w, small.cover_h),
            (123.0, 70.0, 105.0)
        );
        assert!(small.compact_button);
        // Only there is the title too narrow to share its line with "N behind".
        assert!(small.behind_below && !mid.behind_below && !wide.behind_below);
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
        let shown = |hidden: &[ListStatus], status, past| status_shown(hidden, status, past, false);
        assert!(shown(&[], ListStatus::Current, false));
        assert!(shown(&[], ListStatus::Repeating, false));
        // Not in the schedule cache, so never shown.
        assert!(!shown(&[], ListStatus::Paused, false));
        // #435: what was finished stays on the days it aired, and only there.
        assert!(shown(&[], ListStatus::Completed, true));
        assert!(!shown(&[], ListStatus::Completed, false));
        assert!(!shown(&[], ListStatus::Dropped, true));
        let hidden = [ListStatus::Planning];
        assert!(!shown(&hidden, ListStatus::Planning, false));
        assert!(shown(&hidden, ListStatus::Current, false));
        assert!(!status_shown(&[], ListStatus::Current, false, true));
    }

    #[test]
    fn a_show_that_comes_out_at_once_is_one_card() {
        let slot = |id, episode, at| Slot {
            id: seiton_core::AnimeId(id),
            title: "Show".into(),
            episode,
            last: None,
            label: format!("Ep {episode}").into(),
            at,
            entry: Some((3, ListStatus::Current)),
            cover: None,
        };
        let mut slots: Vec<Slot> = (1..=10).map(|n| slot(1, n, 50)).collect();
        // A double episode of a longer show stays two cards.
        slots.extend([slot(2, 1, 50), slot(2, 2, 50), slot(1, 1, 90)]);
        let joined = join_whole_shows(slots, |id| Some(if id.0 == 1 { 10 } else { 12 }));
        let labels: Vec<&str> = joined.iter().map(|s| s.label.as_ref()).collect();
        assert_eq!(labels, ["Ep 1\u{2013}10", "Ep 1", "Ep 2", "Ep 1"]);
        assert_eq!((joined[0].end(), joined[0].play()), (10, 4));
        assert_eq!((joined[2].end(), joined[2].play()), (2, 2));
    }

    #[test]
    fn strip_height_never_grows_past_last_layout_and_returns_at_rest() {
        // Fits the window and a wheel notch pushes the unclamped offset down: no growth.
        assert_eq!(strip_height(300.0, 700.6, 0.0, 0.0, true), (700.0, None));
        assert_eq!(strip_height(300.0, 700.6, 60.0, 0.0, true), (700.0, None));
        // Touchpad overscroll past the end of a page that does scroll: no growth.
        assert_eq!(
            strip_height(1500.0, 700.0, 840.0, 800.0, true),
            (1500.0, None)
        );
        // Scrolled down on a tall day while a shorter day slides in: holds height without jumping.
        assert_eq!(
            strip_height(400.0, 700.6, 500.0, 800.0, false),
            (1200.6, None)
        );
        // At rest on that shorter day: glides back to the last card (top when it fits, or its end).
        assert_eq!(
            strip_height(400.0, 700.6, 500.0, 500.0, true),
            (1200.6, Some(0.0))
        );
        assert_eq!(
            strip_height(900.0, 700.0, 500.0, 500.0, true),
            (1200.0, Some(200.0))
        );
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
