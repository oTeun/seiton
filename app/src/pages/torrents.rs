//! Torrents page (TOR-05..07): the feed table with marking, grouping, sorting and the row
//! context menu (9.1-9.6), the persistent download queue (14.7) and the archive (16). Also
//! hosts the shared widgets of the torrent pages and every torrent overlay (menus, dialogs,
//! Torrent preferences in `torrent_prefs.rs`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Bounds, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    Entity, FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, canvas, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::selection::{SelectionMove, move_selection, reveal_offset};
use seiton_store::settings::ColumnState;
use seiton_torrent::automatic::Verdict;
use seiton_torrent::download::DownloadState;
use seiton_torrent::model::{FilterTrace, SeriesStatus};
use seiton_torrent::service::TransferAction;
use seiton_torrent::{ItemState, TorrentCategory};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::frost::frosted;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::{search_field, text_input};
use seiton_ui::menu::{menu_row, menu_separator, popover_card, select_row, select_trigger};
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::{empty_state, quiet_label, text_field};
use crate::nav::Page;
use crate::state::AppState;
use crate::torrents::FeedRow;

// ---- shared widgets ----------------------------------------------------------------------

/// A 16 px checkbox.
pub(crate) fn checkbox(theme: &Theme, checked: bool) -> Div {
    div()
        .size(px(16.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(layout::RADIUS_SM))
        .border_1()
        .cursor_pointer()
        .border_color(if checked {
            theme.accent_strong
        } else {
            hairline(0.25)
        })
        .when(checked, |el| el.bg(theme.accent_strong))
        .when(checked, |el| {
            el.child(icon(Icon::Check).size(px(12.0)).text_color(theme.on_accent))
        })
}

/// Small muted caption text.
pub(crate) fn caption(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// A small rounded state label; `color` tints text and fill (redesign: state on the right).
pub(crate) fn state_pill(
    theme: &Theme,
    text: impl Into<SharedString>,
    color: Option<gpui::Hsla>,
) -> Div {
    let c = color.unwrap_or(theme.text_muted);
    div()
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .text_size(ui_size(layout::TEXT_SMALL))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(c)
        .bg(if color.is_some() {
            c.opacity(0.13)
        } else {
            ink(0.06)
        })
        .child(text.into())
}

/// Label above a control (dialog forms).
pub(crate) fn labeled(theme: &Theme, label: &str, control: impl gpui::IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .min_w_0()
        .child(
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_muted)
                .child(SharedString::from(label.to_string())),
        )
        .child(control)
}

/// A local clock time: "14:05" today, "Mon 14:05" within a week, else "Oct 21 14:05". The
/// status lines show times rather than counting down, so nothing redraws every second (8.11.4).
pub(crate) fn clock_time(unix: i64, now: i64) -> String {
    use chrono::{Local, TimeZone as _};
    let (Some(at), Some(today)) = (
        Local.timestamp_opt(unix, 0).single(),
        Local.timestamp_opt(now, 0).single(),
    ) else {
        return String::new();
    };
    let days = (at.date_naive() - today.date_naive()).num_days();
    match days {
        0 => at.format("%H:%M").to_string(),
        -6..=6 => at.format("%a %H:%M").to_string(),
        _ => at.format("%b %-d %H:%M").to_string(),
    }
}

/// `MM:SS` or `HH:MM:SS` (Taiga `ToTimeString`).
pub(crate) fn countdown(secs: i64) -> String {
    let s = secs.max(0);
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Comma-separated list -> trimmed non-empty entries.
pub(crate) fn split_list(s: &str, sep: char) -> Vec<String> {
    s.split(sep)
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The Feed tab's search field; Enter runs the feed search (an empty field ends it).
fn feed_search_field(window: &mut Window, cx: &mut Context<TorrentsPage>) -> Entity<InputState> {
    let field = text_field(window, cx, "Search the feed for a title");
    cx.subscribe_in(&field, window, |this, field, ev: &InputEvent, _, cx| {
        if let InputEvent::PressEnter { .. } = ev {
            let text = read_input(field, cx);
            this.tor_svc(cx).search(&text);
            cx.notify();
        }
    })
    .detach();
    field
}

pub(crate) fn read_input(e: &Entity<InputState>, cx: &gpui::App) -> String {
    e.read(cx).value().trim().to_string()
}

pub(crate) fn set_input<V: 'static>(
    e: &Entity<InputState>,
    v: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let v: SharedString = v.into();
    e.update(cx, |i, cx| i.set_value(v, window, cx));
}

/// Like `seiton_ui::menu::float`, but above modal dialogs (selects inside the torrent
/// dialogs). An outside press closes the open popover.
fn float_top<V: SelectHost>(
    id: impl Into<ElementId>,
    card: Div,
    offset_y: f32,
    cx: &mut Context<V>,
) -> AnyElement {
    seiton_ui::menu::float_at(
        3,
        id,
        card,
        offset_y,
        cx.listener(|this: &mut V, _, _, cx| {
            *this.select_open() = None;
            cx.notify();
        }),
    )
}

/// A view that shows [`select_box`] popovers: the key of the open one (#126: the Torrents
/// page and the Settings page each keep their own).
pub(crate) trait SelectHost: 'static + Sized {
    fn select_open(&mut self) -> &mut Option<String>;
}

impl SelectHost for TorrentsPage {
    fn select_open(&mut self) -> &mut Option<String> {
        &mut self.ui.open
    }
}

type PickFn<V, T> = std::rc::Rc<dyn Fn(&mut V, T, &mut Window, &mut Context<V>)>;

#[allow(clippy::too_many_arguments)]
/// A select trigger with its popover. `key` identifies the popover in
/// `TorrentsUi::open`; picking an option calls `on_pick`.
pub(crate) fn select_box<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    select_box_with(
        theme,
        open_key,
        key,
        width,
        current,
        options,
        on_pick,
        select_trigger,
        MenuAnchor::Below(34.0),
        cx,
    )
}

/// Where a [`select_box_with`] menu opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuAnchor {
    /// A free-standing card `offset_y` px below the trigger's top.
    Below(f32),
    /// Hung off the bottom edge of the field the trigger is fused into, sharing its outline:
    /// no top border, square top corners, as wide as the trigger plus the field's right border.
    /// Holds the trigger's height (the field's inner height): the menu is anchored to the
    /// trigger's top-left, so it starts that far down plus the field's bottom border.
    Attached(f32),
}

#[allow(clippy::too_many_arguments)]
/// [`select_box`] with its own trigger (`trigger(theme, label, open)`), opening at `anchor`.
pub(crate) fn select_box_with<V: SelectHost, T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    trigger: impl FnOnce(&Theme, SharedString, bool) -> Div,
    anchor: MenuAnchor,
    cx: &mut Context<V>,
) -> AnyElement {
    let key: SharedString = key.into();
    let open = open_key == Some(key.as_ref());
    let label = options
        .iter()
        .find(|(v, _)| v == current)
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| "Select...".into());
    let on_pick: PickFn<V, T> = std::rc::Rc::new(on_pick);
    let k2 = key.clone();
    let mut el = div().relative().w(px(width)).child(
        trigger(theme, label, open)
            .id(ElementId::from(SharedString::from(format!("sel-{key}"))))
            .on_click(cx.listener(move |this: &mut V, _, _, cx| {
                let open = this.select_open();
                *open = if open.as_deref() == Some(k2.as_ref()) {
                    None
                } else {
                    Some(k2.to_string())
                };
                cx.notify();
            })),
    );
    if open {
        let card = match anchor {
            MenuAnchor::Below(_) => popover_card(theme).w(px(width.max(160.0))),
            MenuAnchor::Attached(_) => popover_card(theme)
                .w(px(width + 1.0))
                .border_t_0()
                .border_color(theme.border_strong)
                // The trigger's fill, so field and menu read as one control (frost keeps its glass).
                .when(!theme.is_frost(), |el| el.bg(theme.surface_raised))
                .rounded_none()
                .rounded_b(px(layout::CONTROL_RADIUS)),
        };
        let card = card
            .id(ElementId::from(SharedString::from(format!("selm-{key}"))))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .children(options.into_iter().enumerate().map(|(i, (v, l))| {
                let f = on_pick.clone();
                let selected = &v == current;
                select_row(theme, l, selected)
                    // MENU_ITEM_RADIUS fits the 12 px card; the attached menu has the 6 px
                    // control radius, so its rows are tighter too.
                    .when(matches!(anchor, MenuAnchor::Attached(_)), |el| {
                        el.rounded(px(layout::CONTROL_RADIUS - 2.0))
                    })
                    .id(ElementId::from(SharedString::from(format!(
                        "selo-{key}-{i}"
                    ))))
                    .on_click(cx.listener(move |this: &mut V, _, window, cx| {
                        *this.select_open() = None;
                        f(this, v.clone(), window, cx);
                        cx.notify();
                    }))
            }));
        // `float_top` anchors to the trigger's top-left corner, so the offset is measured
        // from the trigger's top.
        let offset_y = match anchor {
            MenuAnchor::Below(y) => y,
            // Just under the field's bottom border, which serves as the card's top edge.
            MenuAnchor::Attached(trigger_h) => trigger_h + 1.0,
        };
        el = el.child(float_top(
            SharedString::from(format!("self-{key}")),
            div().child(card),
            offset_y,
            cx,
        ));
    }
    el.into_any_element()
}

// ---- page state --------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TorTab {
    #[default]
    Feed,
    Downloads,
    Archive,
}

/// The Feed's quick views (8.11.4), kept in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedView {
    All,
    /// "Will download" (automatic downloads on) or "Selected" (off).
    Download,
    /// Everything that does not download, with the reason in the verdict column.
    Skipped,
}

impl FeedView {
    fn parse(s: &str) -> Self {
        match s {
            "download" => FeedView::Download,
            "skipped" => FeedView::Skipped,
            _ => FeedView::All,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            FeedView::All => "",
            FeedView::Download => "download",
            FeedView::Skipped => "skipped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Title,
    Episode,
    Group,
    Size,
    Video,
    Seeders,
    Leechers,
    Downloads,
    Description,
    Filename,
    Date,
}

impl Col {
    /// The columns after Anime title, in display order (9.3).
    const OPTIONAL: [Col; 10] = [
        Col::Episode,
        Col::Group,
        Col::Size,
        Col::Video,
        Col::Seeders,
        Col::Leechers,
        Col::Downloads,
        Col::Description,
        Col::Filename,
        Col::Date,
    ];

    /// First click sorts descending for numbers and dates (9.2).
    fn first_desc(self) -> bool {
        matches!(
            self,
            Col::Episode | Col::Size | Col::Seeders | Col::Leechers | Col::Downloads | Col::Date
        )
    }

    /// Persisted id (`session.json`, `torrents.columns`).
    fn id(self) -> &'static str {
        match self {
            Col::Title => "title",
            Col::Episode => "episode",
            Col::Group => "group",
            Col::Size => "size",
            Col::Video => "video",
            Col::Seeders => "seeders",
            Col::Leechers => "leechers",
            Col::Downloads => "downloads",
            Col::Description => "description",
            Col::Filename => "filename",
            Col::Date => "date",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Col::Title => "Anime title",
            Col::Episode => "Ep",
            Col::Group => "Group",
            Col::Size => "Size",
            Col::Video => "Video",
            Col::Seeders => "Seeds",
            Col::Leechers => "L",
            Col::Downloads => "D",
            Col::Description => "Description",
            Col::Filename => "Filename",
            Col::Date => "Released",
        }
    }

    /// Name in the show/hide menu.
    fn menu_label(self) -> &'static str {
        match self {
            Col::Seeders => "Seeders",
            Col::Leechers => "Leechers",
            Col::Downloads => "Downloads",
            c => c.label(),
        }
    }

    fn default_width(self) -> f32 {
        match self {
            Col::Episode => 36.0,
            Col::Group => 84.0,
            Col::Size => 70.0,
            Col::Video => 112.0,
            Col::Seeders => 44.0,
            Col::Leechers => 40.0,
            Col::Downloads => 50.0,
            Col::Description | Col::Filename => 200.0,
            Col::Date => 72.0,
            Col::Title => 130.0,
        }
    }

    /// Description, Filename, Leechers and Downloads start hidden: the table, with the Status
    /// column (8.11.4), would not fit next to the sidebar.
    fn default_visible(self) -> bool {
        !matches!(
            self,
            Col::Description | Col::Filename | Col::Leechers | Col::Downloads
        )
    }
}

/// Visible feed columns with their widths, from `session.json` (9.3).
fn feed_columns(s: &AppState) -> Vec<(Col, f32)> {
    Col::OPTIONAL
        .iter()
        .filter_map(|c| {
            let saved = s.session.torrents.columns.iter().find(|x| x.id == c.id());
            let visible = saved.map_or(c.default_visible(), |x| x.visible);
            let width = saved
                .map(|x| x.width)
                .filter(|w| *w > 0)
                .map_or(c.default_width(), |w| w as f32);
            visible.then_some((*c, width))
        })
        .collect()
}

/// Least width the feed's title column keeps: a feed row without its title means nothing.
const FEED_TITLE_MIN_W: f32 = 180.0;
/// Width of a feed row's fixed parts: its padding, checkbox, marker, Status and hover actions.
const FEED_ROW_CHROME: f32 = 268.0;
/// Gap before each optional column.
const FEED_COLUMN_GAP: f32 = 12.0;

/// The columns that fit a table `table_w` wide while the title keeps its minimum: the least
/// needed go first, and the Columns menu still lists them as switched on.
fn fit_feed_columns(mut columns: Vec<(Col, f32)>, table_w: f32) -> Vec<(Col, f32)> {
    let title_w = |columns: &[(Col, f32)]| {
        let used: f32 = columns.iter().map(|(_, w)| w + FEED_COLUMN_GAP).sum();
        table_w - FEED_ROW_CHROME - used
    };
    for drop in [
        Col::Date,
        Col::Description,
        Col::Filename,
        Col::Video,
        Col::Leechers,
        Col::Downloads,
        Col::Size,
        Col::Group,
        Col::Seeders,
    ] {
        if title_w(&columns) >= FEED_TITLE_MIN_W {
            break;
        }
        columns.retain(|(c, _)| *c != drop);
    }
    columns
}

/// Change the saved state of one column (creating it with the defaults).
fn update_column(s: &mut AppState, c: Col, f: impl FnOnce(&mut ColumnState)) {
    let cols = &mut s.session.torrents.columns;
    let i = match cols.iter().position(|x| x.id == c.id()) {
        Some(i) => i,
        None => {
            cols.push(ColumnState {
                id: c.id().into(),
                width: 0,
                visible: c.default_visible(),
            });
            cols.len() - 1
        }
    };
    f(&mut cols[i]);
}

/// A feed header edge being dragged (column resize).
#[derive(Clone)]
struct FeedResize(Col);

/// Nothing follows the cursor while a column is resized.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div()
    }
}

/// Pending torrent confirmations.
#[derive(Clone, Debug)]
pub enum TorConfirm {
    ClearArchive,
    ResetFilters,
    /// Remove a transfer from the API client (files are kept).
    RemoveTransfer(String),
}

pub struct TorrentsUi {
    pub tab: TorTab,
    /// Open select popover.
    pub open: Option<String>,
    pub selected: Option<String>,
    last_checked: Option<String>,
    collapsed: [bool; 3],
    sort: Option<(Col, bool)>,
    menu: Option<(String, Point<Pixels>)>,
    /// Header context menu (column show/hide).
    col_menu: Option<Point<Pixels>>,
    /// Keyboard focus of the feed table (Enter, Shift+F10, arrow keys; #7).
    focus: FocusHandle,
    /// Focus the feed table the next time it is drawn (page or Feed tab opened, #7).
    focus_on_show: bool,
    /// The time the Feed tab was last drawn at, read once per draw (#253).
    now: i64,
    /// Scroll the selected row into view on the next draw (keyboard navigation, #7).
    reveal: bool,
    /// Height of the last drawn selected row, for the PageUp/PageDown step (#7).
    row_h: Rc<Cell<f32>>,
    transfers_polling: bool,
    /// The "Why?" dialog: raw title, filter trace, the row's verdict (8.11.4) and its anime.
    explain: Option<Explain>,
    /// Bumped each time the "Why?" dialog opens so an older trace never overwrites a newer one.
    explain_seq: u64,
    pub confirm: Option<TorConfirm>,
    archive_filter: Entity<InputState>,
    /// The Feed tab's search field (9.6, #103 item 6): shows the active feed search; Enter
    /// searches, clearing it goes back to the latest feed.
    pub(crate) feed_search: Entity<InputState>,
    /// Archive reason filter (redesign): None = all.
    archive_reason: Option<&'static str>,
    pub filters: super::torrents_filters::FilterUi,
    /// The Torrent preferences dialog (8.12).
    pub prefs: Option<super::torrent_prefs::PrefsDialog>,
    pub find: Option<super::torrent_find::FindDrawer>,
}

impl TorrentsUi {
    pub fn new(window: &mut Window, cx: &mut Context<TorrentsPage>) -> Self {
        Self {
            tab: TorTab::Feed,
            open: None,
            selected: None,
            last_checked: None,
            collapsed: [false; 3],
            sort: None,
            menu: None,
            col_menu: None,
            focus: cx.focus_handle(),
            focus_on_show: false,
            now: 0,
            reveal: false,
            row_h: Rc::default(),
            transfers_polling: false,
            explain: None,
            explain_seq: 0,
            confirm: None,
            archive_filter: text_field(window, cx, "Filter the archive"),
            feed_search: feed_search_field(window, cx),
            archive_reason: None,
            filters: Default::default(),
            prefs: None,
            find: None,
        }
    }

    /// Esc on the Torrents page (#14): the open select or menu first, then the explain and
    /// confirm dialogs. The filter editor and Torrent preferences keep their Cancel button so
    /// Esc cannot drop typed edits; `ClearSearch` closes the Find drawer.
    pub(crate) fn close_on_escape(&mut self) -> bool {
        self.open.take().is_some()
            || self.menu.take().is_some()
            || self.col_menu.take().is_some()
            || self.explain.take().is_some()
            || self.confirm.take().is_some()
    }

    /// Leaving the page: drop the overlays that `close_on_escape` would close, so Esc on
    /// the next page does not act on one that is no longer drawn.
    pub(crate) fn close_overlays(&mut self) {
        self.open = None;
        self.menu = None;
        self.col_menu = None;
        self.explain = None;
        self.confirm = None;
    }

    /// A menu, dialog or the Find drawer is open over the feed. The table then ignores the
    /// keyboard, so Enter or an arrow cannot act on the row behind it (#7).
    fn overlay_open(&self) -> bool {
        self.menu.is_some()
            || self.col_menu.is_some()
            || self.explain.is_some()
            || self.confirm.is_some()
            || self.prefs.is_some()
            || self.find.is_some()
    }
}

/// The "Why?" dialog's filter trace, worked out off the UI thread (#254).
#[derive(Clone)]
enum Trace {
    Loading,
    Failed,
    Ready(Vec<FilterTrace>),
}

/// What the "Why?" dialog shows.
#[derive(Clone)]
struct Explain {
    /// Request id so an older trace never overwrites a newer dialog (#254).
    seq: u64,
    title: String,
    trace: Trace,
    verdict: Option<Verdict>,
    media_id: Option<seiton_core::AnimeId>,
    /// The release's group and resolution, to fill in Torrent preferences.
    group: String,
    resolution: String,
}

/// What the Torrents page asks of the [`Shell`] (#126). Emitted rather than called, so the
/// page never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum PageEvent {
    /// Open Settings at this page (the Torrents header's Settings button).
    OpenSettings(super::settings::SettingsPage),
    /// Open Settings > Torrents at this tab (the automatic downloads card).
    OpenTorrentSettings(super::settings::TorrentTab),
    /// Search AniList for this title (feed row menu).
    SearchAniList(String),
    /// Open the anime page (feed row menu).
    OpenDetails(seiton_core::AnimeId),
}

/// The Torrents page as its own view (#126). Its state, timers and overlays live here, so
/// the countdown and the transfers poll notify this entity, not the [`Shell`]. The Shell
/// draws it as a cached view and draws its overlays above every page (`render_overlays`),
/// because the Find drawer opens from other pages too.
pub struct TorrentsPage {
    pub(crate) state: Entity<AppState>,
    pub(crate) ui: TorrentsUi,
    scroll: ScrollHandle,
    /// The filter editor's date pickers.
    pub(crate) dates: crate::date_picker::DatePickers,
    /// The Shell's focus, given back when the feed table goes away (#7).
    shell_focus: FocusHandle,
}

impl gpui::EventEmitter<PageEvent> for TorrentsPage {}

impl TorrentsPage {
    pub fn new(
        state: Entity<AppState>,
        shell_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The torrent caches, settings and list live in `AppState`.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            ui: TorrentsUi::new(window, cx),
            scroll: ScrollHandle::new(),
            dates: Default::default(),
            shell_focus,
        }
    }

    /// Esc (#14): the page's date picker, then what [`TorrentsUi::close_on_escape`] closes.
    pub(crate) fn close_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.dates.close() || self.ui.close_on_escape();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Esc with the Find torrents drawer open: an open select inside it first, then the
    /// drawer. False when the drawer is not open.
    pub(crate) fn close_find_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.ui.find.is_none() {
            return false;
        }
        if self.ui.open.take().is_none() {
            self.ui.find = None;
        }
        cx.notify();
        true
    }

    fn focus_shell(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.shell_focus, cx);
    }

    pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        super::settings::segmented(theme, key, options, current, pick, cx)
    }
}

impl Render for TorrentsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = Theme::of(cx).clone();
        let body = self.torrents_body(&theme, window, cx);
        super::page_frame(
            &theme,
            Page::Torrents.title(),
            "",
            seiton_ui::scroll::scroll_column(
                "page-scroll",
                &self.scroll,
                div().px(px(layout::PAGE_GUTTER)).pb(px(24.0)).child(body),
            ),
        )
    }
}

fn group_index(c: TorrentCategory) -> usize {
    match c {
        TorrentCategory::Anime => 0,
        TorrentCategory::Batch => 1,
        TorrentCategory::Other => 2,
    }
}

/// Short client name for the header chip and section titles.
fn client_short(c: seiton_torrent::ClientKind) -> &'static str {
    match c {
        seiton_torrent::ClientKind::External => "Default app",
        c => c.label(),
    }
}

/// Why a queued download is not being sent right now: no network, or a closed API client
/// that Seiton waits for or is starting (#285). Neither is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueWait {
    Network,
    Client { starting: bool },
}

fn queue_wait(
    d: &seiton_torrent::download::DownloadRequest,
    offline: bool,
    client: Option<&seiton_torrent::ClientWait>,
) -> Option<QueueWait> {
    if d.state != DownloadState::Queued {
        return None;
    }
    if offline {
        return Some(QueueWait::Network);
    }
    // A job retrying after a real error keeps its error and countdown.
    client
        .filter(|w| w.client == d.client && d.last_error.is_none())
        .map(|w| QueueWait::Client {
            starting: w.starting,
        })
}

/// Colour of a download's state pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PillTone {
    Plain,
    Accent,
    Success,
    Danger,
}

/// The state pill of a queue row (14.7, #285).
fn download_pill(
    state: DownloadState,
    wait: Option<QueueWait>,
    client: seiton_torrent::ClientKind,
) -> (String, PillTone) {
    let (text, tone) = match state {
        DownloadState::HandedOff => ("Done", PillTone::Success),
        DownloadState::Failed => ("Failed", PillTone::Danger),
        DownloadState::Cancelled => ("Cancelled", PillTone::Plain),
        DownloadState::Held => ("On hold", PillTone::Plain),
        DownloadState::Queued => match wait {
            Some(QueueWait::Network) => ("Waiting for network", PillTone::Plain),
            Some(QueueWait::Client { starting }) => {
                let verb = if starting { "Starting" } else { "Waiting for" };
                return (format!("{verb} {}", client_short(client)), PillTone::Plain);
            }
            None => ("Queued", PillTone::Plain),
        },
        DownloadState::Fetching => ("Fetching", PillTone::Accent),
        DownloadState::Adding => ("Adding", PillTone::Accent),
        // #256: in the client, which is still fetching the file list for the selection.
        DownloadState::AwaitingFiles => ("Selecting files", PillTone::Accent),
    };
    (text.to_string(), tone)
}

/// "qBittorrent is not running · 3 downloads wait" (#285).
fn client_wait_text(w: &seiton_torrent::ClientWait) -> String {
    let name = client_short(w.client);
    if w.starting {
        return format!("Starting {name}...");
    }
    let jobs = if w.jobs == 1 {
        "1 download waits".to_string()
    } else {
        format!("{} downloads wait", w.jobs)
    };
    format!("{name} is not running · {jobs}")
}

/// Small uppercase section title with an optional control on the right (redesign).
fn section_head(theme: &Theme, title: &str, right: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(2.0))
        .child(
            div()
                .flex_1()
                .text_size(ui_size(layout::TEXT_TINY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child(SharedString::from(seiton_ui::menu::tracked_upper(title))),
        )
        .children(right)
}

/// A bordered list card for the Downloads, Archive and rule lists.
fn list_card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(layout::CARD_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
        .overflow_hidden()
}

/// Who started a download, for the Downloads tab (8.11.4).
fn origin_label(o: seiton_torrent::download::DownloadOrigin) -> &'static str {
    use seiton_torrent::download::DownloadOrigin;
    match o {
        DownloadOrigin::FilterAuto => "Automatic",
        DownloadOrigin::Manual => "You, from the feed",
        DownloadOrigin::Search => "You, from search",
        DownloadOrigin::Rule => "Auto-downloader rule",
    }
}

/// Readable archive reason (`downloaded`, `discarded`, `discard_all`, `rule`).
fn archive_reason_label(theme: &Theme, reason: &str) -> (String, Option<gpui::Hsla>) {
    match reason {
        "downloaded" => ("Downloaded".into(), Some(theme.success)),
        "discarded" => ("Skipped".into(), None),
        "discard_all" => ("Skipped with anime".into(), None),
        "rule" => ("Auto-downloaded".into(), Some(theme.accent)),
        other => (other.to_string(), None),
    }
}

/// Width of the hover actions at the end of a feed row.
const ROW_ACTIONS_W: f32 = 56.0;

/// A release date as short as it can be: the feed is nearly all recent, so the title column
/// needs those characters more. Today's show only the time, this year's lose the year.
fn short_date(date: &SharedString, now: i64) -> SharedString {
    let today = chrono::DateTime::from_timestamp(now, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d ")
                .to_string()
        })
        .unwrap_or_default();
    if let Some(time) = date.strip_prefix(today.as_str()) {
        return time.to_string().into();
    }
    match date.strip_prefix(today.get(..5).unwrap_or_default()) {
        Some(rest) if !today.is_empty() => rest.to_string().into(),
        _ => date.clone(),
    }
}
/// Width of the Feed's verdict column (8.11.4).
const VERDICT_W: f32 = 136.0;

/// The "Why?" dialog's title and answer for a verdict (8.11.4).
fn explain_text(v: Option<&Verdict>, now: i64) -> (&'static str, String) {
    use seiton_torrent::automatic::Held;
    match v {
        None => (
            "Why?",
            "Seiton has not decided about this torrent yet.".into(),
        ),
        Some(Verdict::WillDownload) => (
            "Why will this download?",
            "A filter selected it, you have not watched or downloaded this episode, and \
             automatic downloads are on. The next check downloads it, or holds it first if you \
             wait for a better release."
                .into(),
        ),
        Some(Verdict::Selected) => (
            "Why is this selected?",
            "A filter selected it. Automatic downloads are off, so it waits for you: download it \
             from the row or the bar below the feed."
                .into(),
        ),
        Some(Verdict::Waiting(at)) => (
            "Why is this waiting?",
            format!(
                "It is the best release of this episode so far. Seiton waits until {} for a \
                 better one your filters prefer, then downloads the best.",
                clock_time(*at, now)
            ),
        ),
        Some(Verdict::Held(h)) => (
            "Why won't this download?",
            match h {
                Held::Watched => "A filter selected it, but you have already watched this episode.",
                Held::InLibrary => {
                    "A filter selected it, but this episode is already in your library."
                }
                Held::Downloading => {
                    "A filter selected it, but this episode is already downloading."
                }
                Held::InClient => "Your torrent client already has this torrent.",
                Held::Duplicate => {
                    "Another release of this episode was picked: only one release per episode \
                     downloads."
                }
            }
            .into(),
        ),
        Some(Verdict::Outranked(reason)) => (
            "Why wasn't this picked?",
            format!(
                "{reason}. Only one release per episode is picked: the one matching the most \
                 Prefer filters, then the best by your Rank filters in list order, then the one \
                 with the most seeders."
            ),
        ),
        Some(Verdict::Skipped(reason)) => (
            "Why was this skipped?",
            format!(
                "Skipped: {reason}. A Skip filter wins over Select; the list below shows each \
                 filter in order."
            ),
        ),
    }
}

/// The Feed's verdict cell (8.11.4): what happens to the item, in a few words; the tooltip
/// has the whole text when it is cut.
fn verdict_cell(theme: &Theme, key: &str, v: Option<&Verdict>, now: i64) -> gpui::Stateful<Div> {
    let (text, el) = match v {
        None => (String::new(), div()),
        Some(Verdict::WillDownload) => (
            "Will download".to_string(),
            state_pill(theme, "Will download", Some(theme.accent)),
        ),
        Some(Verdict::Selected) => (
            "Selected".to_string(),
            state_pill(theme, "Selected", Some(theme.success)),
        ),
        Some(Verdict::Waiting(at)) => (
            format!(
                "Waiting for a better release until {}",
                clock_time(*at, now)
            ),
            state_pill(
                theme,
                format!("Waiting · {}", clock_time(*at, now)),
                Some(theme.accent),
            ),
        ),
        Some(Verdict::Held(h)) => (h.label().to_string(), caption(theme, h.label())),
        Some(Verdict::Skipped(reason) | Verdict::Outranked(reason)) => (
            match v {
                Some(Verdict::Skipped(_)) => format!("Skipped: {reason}"),
                _ => reason.clone(),
            },
            div()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.text_faint)
                .child(SharedString::from(reason.clone())),
        ),
    };
    div()
        .id(ElementId::from(SharedString::from(format!("tor-v-{key}"))))
        .w(px(VERDICT_W))
        .flex_none()
        .flex()
        .flex_row()
        .min_w_0()
        .overflow_hidden()
        .when(!text.is_empty(), |el| el.tooltip(text_tooltip(text)))
        .child(el.truncate())
}

fn sort_rows(rows: &mut [&FeedRow], col: Col, desc: bool) {
    use std::cmp::Ordering;
    let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
    let num =
        |a: Option<u32>, b: Option<u32>| a.map_or(-1, i64::from).cmp(&b.map_or(-1, i64::from));
    rows.sort_by(|a, b| {
        let o: Ordering = match col {
            Col::Title => text(&a.title, &b.title),
            Col::Episode => a.episode_range.cmp(&b.episode_range),
            Col::Group => text(&a.release_group, &b.release_group),
            Col::Size => a.size_bytes.cmp(&b.size_bytes),
            Col::Video => text(&a.video, &b.video),
            Col::Seeders => num(a.seeders, b.seeders),
            Col::Leechers => num(a.leechers, b.leechers),
            Col::Downloads => num(a.downloads, b.downloads),
            Col::Description => text(&a.description, &b.description),
            Col::Filename => text(&a.filename, &b.filename),
            Col::Date => a
                .pub_date
                .unwrap_or(i64::MIN)
                .cmp(&b.pub_date.unwrap_or(i64::MIN)),
        };
        if desc { o.reverse() } else { o }
    });
}

/// The selection move for a key in the feed table: plain arrows, Home/End, PageUp/PageDown
/// (#7). Key names as gpui reports them on Windows and Linux.
fn selection_move(k: &gpui::Keystroke) -> Option<SelectionMove> {
    let m = &k.modifiers;
    if m.control || m.alt || m.shift || m.platform || m.function {
        return None;
    }
    Some(match k.key.as_str() {
        "up" => SelectionMove::Prev,
        "down" => SelectionMove::Next,
        "pageup" => SelectionMove::PageUp,
        "pagedown" => SelectionMove::PageDown,
        "home" => SelectionMove::First,
        "end" => SelectionMove::Last,
        _ => return None,
    })
}

/// Rows one PageUp/PageDown moves: a page scroll's worth minus one row of overlap, or 10
/// before a row was measured.
fn rows_per_page(viewport_h: f32, row_h: f32) -> usize {
    if row_h <= 0.0 || viewport_h <= 0.0 {
        return 10;
    }
    ((viewport_h / row_h).floor() as usize)
        .saturating_sub(1)
        .max(1)
}

/// Scroll the page so `row` (window coordinates, as prepainted) is fully visible (#7). The new
/// offset shows on the next frame.
fn reveal_in_scroll(scroll: &ScrollHandle, row: Bounds<Pixels>, window: &mut Window) {
    let view = scroll.bounds();
    let mut offset = scroll.offset();
    let Some(y) = reveal_offset(
        (f32::from(view.top()), f32::from(view.bottom())),
        (f32::from(row.top()), f32::from(row.bottom())),
        f32::from(offset.y),
        f32::from(scroll.max_offset().y),
    ) else {
        return;
    };
    offset.y = px(y);
    scroll.set_offset(offset);
    window.request_animation_frame();
}

fn airing_dot(theme: &Theme, s: SeriesStatus) -> Div {
    let color = match s {
        SeriesStatus::Airing => theme.success,
        SeriesStatus::FinishedAiring => theme.accent,
        // Not yet aired is not a warning: a hollow ring (redesign).
        SeriesStatus::NotYetAired => {
            return div()
                .size(px(7.0))
                .flex_none()
                .rounded_full()
                .border_1()
                .border_color(theme.text_muted);
        }
        SeriesStatus::Unknown => ink(0.2),
    };
    div().size(px(7.0)).flex_none().rounded_full().bg(color)
}

impl TorrentsPage {
    pub(crate) fn torrents_page_opened(&mut self, cx: &mut Context<Self>) {
        // Like the Shell's page scroll, the page opens at the top.
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.ui.menu = None;
        self.ui.col_menu = None;
        // Enter, Shift+F10 and the arrow keys work without clicking a row first (#7).
        self.ui.focus_on_show = self.ui.tab == TorTab::Feed;
        // Notified, so the sidebar's download badge follows too.
        self.state.update(cx, |s, cx| {
            s.refresh_torrents();
            cx.notify();
        });
    }

    /// The feed table is going away (another page or tab): hand keyboard focus back to the
    /// shell so its shortcuts keep working (#7).
    pub(crate) fn release_feed_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ui.focus_on_show = false;
        if self.ui.focus.is_focused(window) {
            self.focus_shell(window, cx);
        }
    }

    /// Run a feed search for `query` and show it in the Feed tab's search field.
    pub(crate) fn search_feed(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.ui.feed_search.clone();
        set_input(&field, query.to_string(), window, cx);
        self.ui.tab = TorTab::Feed;
        self.tor_svc(cx).search(query);
        cx.notify();
    }

    /// Clear the search field and go back to the latest feed.
    fn end_feed_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.ui.feed_search.clone();
        set_input(&field, "", window, cx);
        self.tor_svc(cx).clear_search();
        cx.notify();
    }

    pub(crate) fn tor_svc(&self, cx: &gpui::App) -> seiton_torrent::TorrentService {
        self.state.read(cx).services.torrents.clone()
    }

    pub(crate) fn torrents_body(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.ui.tab;
        let pending = self.state.read(cx).torrent.pending_downloads();
        let some = |n: usize| (n > 0).then_some(n);
        let tabs = underline_bar(theme, "tor-tabs")
            .child(
                underline_tab(theme, "tor-tabs", 0, "Feed", None, current == TorTab::Feed)
                    .id("tor-tab-feed")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ui.tab = TorTab::Feed;
                        this.ui.focus_on_show = true;
                        cx.notify();
                    })),
            )
            .child(
                underline_tab(
                    theme,
                    "tor-tabs",
                    1,
                    "Downloads",
                    some(pending),
                    current == TorTab::Downloads,
                )
                .id("tor-tab-downloads")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ui.tab = TorTab::Downloads;
                    this.release_feed_focus(window, cx);
                    cx.notify();
                })),
            )
            .child(
                underline_tab(
                    theme,
                    "tor-tabs",
                    2,
                    "Archive",
                    None,
                    current == TorTab::Archive,
                )
                .id("tor-tab-archive")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ui.tab = TorTab::Archive;
                    this.release_feed_focus(window, cx);
                    cx.notify();
                })),
            );
        let body: AnyElement = match current {
            TorTab::Feed => self.feed_tab(theme, window, cx).into_any_element(),
            TorTab::Downloads => self.downloads_tab(theme, cx).into_any_element(),
            TorTab::Archive => self.archive_tab(theme, cx).into_any_element(),
        };
        let header = self.torrents_header(theme, cx);
        let notice = self.rules_notice_card(theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(header)
            .children(notice)
            .child(tabs)
            .child(div().pt(px(4.0)).child(body))
    }

    /// Once after updating (#165): the auto-downloader is gone and its rules became Torrent
    /// preferences. Lists the anime and what could not come along, until "Got it".
    fn rules_notice_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let n = self.state.read(cx).torrent.rules_notice.clone()?;
        let mut text = match n.converted.as_slice() {
            [] => "The auto-downloader is gone: your filters now decide what downloads, and \
                   Automatic downloads (Settings > Torrents) download it."
                .to_string(),
            titles => format!(
                "The auto-downloader is gone. Its rules became Torrent preferences for {}: \
                 right-click a torrent of the anime, or open the anime's page, to change them.",
                titles.join(", ")
            ),
        };
        if n.turned_on {
            text.push_str(" Automatic downloads are on, as the auto-downloader was.");
        }
        let got_it = btn_primary(theme, "Got it")
            .id("tor-rules-notice-ok")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, _| {
                    s.services.torrents.dismiss_rules_notice();
                    s.torrent.rules_notice = None;
                });
                cx.notify();
            }));
        let settings = btn_ghost(theme, "Open settings")
            .id("tor-rules-notice-settings")
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(PageEvent::OpenTorrentSettings(
                    super::settings::TorrentTab::Automatic,
                ));
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_SM))
                .p(px(layout::SPACE_LG))
                .rounded(px(layout::CARD_RADIUS))
                .border_1()
                .border_color(theme.accent.opacity(0.35))
                .bg(theme.surface_card)
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Auto-downloader rules are now filters"),
                )
                .child(caption(theme, text))
                .children(n.notes.into_iter().map(|note| {
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(layout::SPACE_SM))
                        .child(
                            icon(Icon::Info)
                                .size(px(12.0))
                                .flex_none()
                                .text_color(theme.text_faint),
                        )
                        .child(caption(theme, note))
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(layout::SPACE_SM))
                        .pt(px(layout::SPACE_XS))
                        .child(got_it)
                        .child(settings),
                ),
        )
    }

    /// One line above the tabs: automatic downloads, then the client, the source and Check now.
    fn torrents_header(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        // Only what the header shows is copied out (#253), not the settings and every source.
        let (checking, source_id, source_options) = {
            let t = &self.state.read(cx).torrent;
            let source_id = t.settings.discovery.source_id.clone();
            let options: Vec<(String, SharedString)> = t
                .sources
                .iter()
                .filter(|s| s.enabled || s.id == source_id)
                .map(|s| (s.id.clone(), s.name.clone().into()))
                .collect();
            (t.checking, source_id, options)
        };
        self.probe_client(cx);

        // One plate per view: while the setup card offers "Turn on", Check now steps back.
        let intro_up = {
            let t = &self.state.read(cx);
            !t.torrent.settings.automatic.enabled && !t.session.torrents.automatic_intro_dismissed
        };
        let check_label = if checking { "Checking..." } else { "Check now" };
        let check = if intro_up {
            btn_ghost(theme, check_label)
        } else {
            btn_primary(theme, check_label)
        }
        .id("tor-check")
        .tooltip(text_tooltip(
            "Ctrl+click: reload the cached feed without the network",
        ))
        .when(checking, |el| el.opacity(0.6))
        .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
            let svc = this.tor_svc(cx);
            if ev.modifiers().secondary() {
                svc.reload_cached();
            } else {
                svc.check_now();
            }
            this.ui.selected = None;
            this.ui.tab = TorTab::Feed;
            this.state.update(cx, |s, _| s.torrent.new_results = false);
            // Both end a feed search: the field goes back to empty.
            let field = this.ui.feed_search.clone();
            set_input(&field, "", window, cx);
            cx.notify();
        }));
        let source = select_box(
            theme,
            self.ui.open.as_deref(),
            "tor-source",
            120.0,
            &source_id,
            source_options,
            |this, id, _, cx| {
                this.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.discovery.source_id = id);
                    s.services.torrents.check_now();
                });
            },
            cx,
        );
        let settings_btn = icon_button(theme, Icon::Settings, true)
            .id("tor-settings")
            .size(px(30.0))
            .tooltip(text_tooltip("Torrent settings"))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(PageEvent::OpenSettings(
                    super::settings::SettingsPage::Torrents,
                ));
            }));
        let client = self.downloads_popover_button(theme, cx);
        let automatic = self.automatic_card(theme, cx);
        // One line: the page is the feed below it. Automation on the left, the source and
        // client on the right; a narrow window wraps the right group whole.
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .child(automatic)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .child(client)
                    .child(source)
                    .child(check)
                    .child(settings_btn),
            )
    }

    /// Where the feed on screen came from and how fresh it is.
    fn feed_status(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let now = AppState::now();
        // Only the feed's source name is copied out, not every source (#253).
        let (feed, checking, source_name, offline) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            let source_name = t
                .sources
                .iter()
                .find(|s| s.id == t.feed.source_id)
                .map_or_else(|| t.feed.source_id.clone(), |s| s.name.clone());
            (
                t.feed.clone(),
                t.checking,
                source_name,
                s.connectivity == seiton_sync::Connectivity::Offline,
            )
        };
        // Offline is a normal state: one grey line, never a warning chip. Times are clock
        // times, so the header does not redraw every second (8.11.4).
        if offline {
            quiet_label(
                theme,
                Icon::Cloud,
                match feed.fetched_at {
                    Some(at) => format!("Offline · showing the feed from {}", clock_time(at, now)),
                    None => "Offline".to_string(),
                },
            )
        } else {
            let mut parts: Vec<String> = Vec::new();
            if !source_name.is_empty() {
                parts.push(source_name.clone());
            }
            if checking {
                parts.push("checking for new torrents...".into());
            } else if let Some(at) = feed.fetched_at {
                parts.push(if feed.from_cache {
                    format!("updated {} (saved)", clock_time(at, now))
                } else {
                    format!("updated {}", clock_time(at, now))
                });
            } else {
                parts.push("not updated yet".into());
            }
            caption(theme, parts.join(" · "))
        }
    }

    /// Automatic downloads status card (8.11.4): the switch, what the last check did, when the
    /// next one runs, and what holds downloads back (offline, the client, background checks).
    fn automatic_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "tor-check-pop";
        let svc = self.tor_svc(cx);
        let now = AppState::now();
        // Only the three settings the card shows are copied, not all of them (#253), and the
        // selected client's wait (#285).
        let (on, client, auto_check, last, checking, offline, client_status, waiting, wait) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            let client = t.settings.download.client;
            (
                t.settings.automatic.enabled,
                client,
                t.settings.discovery.auto_check,
                t.last_check.clone(),
                t.checking,
                s.connectivity == seiton_sync::Connectivity::Offline,
                t.client_status.clone(),
                t.waiting.len(),
                t.client_wait.clone().filter(|w| w.client == client),
            )
        };
        let switch = seiton_ui::toggle::toggle_switch(theme, "tor-auto", on)
            .id("tor-auto-sw")
            .tooltip(text_tooltip(if on {
                "Turn automatic downloads off"
            } else {
                "Turn automatic downloads on"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.automatic.enabled = !on);
                    s.session.torrents.automatic_intro_dismissed = true;
                    s.save_session();
                    // Turning on acts at once: what the Feed says will download, downloads.
                    if !on {
                        s.services.torrents.check_now();
                    }
                });
                cx.notify();
            }));
        let title = div().flex().flex_col().gap(px(1.0)).child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Automatic downloads"),
        );

        // What the last check did.
        let mut outcome: Vec<String> = Vec::new();
        if checking {
            outcome.push("Checking now...".into());
        } else if let Some(c) = &last {
            outcome.push(format!("Last check {}", clock_time(c.at, now)));
            if c.automatic && !c.downloaded.is_empty() {
                // #285: a queue that starts on a button has not downloaded them yet.
                let what = if c.held {
                    "added to the queue"
                } else {
                    "downloading"
                };
                outcome.push(format!("{} {what}", c.downloaded.len()));
            }
            // Waiting releases now, not at the check: Download now and Skip remove them.
            if on && waiting > 0 {
                outcome.push(format!("{waiting} waiting"));
            }
            if c.skipped_total() > 0 {
                outcome.push(format!("{} skipped", c.skipped_total()));
            }
            if outcome.len() == 1 {
                outcome.push("nothing new".into());
            }
        } else {
            outcome.push("Not checked yet".into());
        }

        // What happens next, or what stops it: one line, most important first.
        let starting = wait.as_ref().is_some_and(|w| w.starting);
        let client_down = !starting
            && client != seiton_torrent::ClientKind::External
            && (wait.is_some() || matches!(client_status, Some((false, _, _))));
        let next: Option<AnyElement> = if offline {
            Some(caption(theme, "Waiting for a connection").into_any_element())
        } else if on && !auto_check {
            Some(
                div()
                    .id("tor-auto-bg-off")
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.warning)
                    .child("Background checks are off: only Check now downloads")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PageEvent::OpenTorrentSettings(
                            super::settings::TorrentTab::Automatic,
                        ));
                    }))
                    .into_any_element(),
            )
        } else if on && starting {
            Some(caption(theme, format!("Starting {}...", client_short(client))).into_any_element())
        } else if on && client_down {
            // #285: the way out next to the problem.
            let can_start = wait.as_ref().is_none_or(|w| w.can_start);
            let start = self.start_client_button(theme, "tor-auto-start", client, can_start, cx);
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_SM))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.danger)
                            .child(SharedString::from(format!(
                                "{} is not reachable: downloads wait for it",
                                client_short(client)
                            ))),
                    )
                    .child(start)
                    .into_any_element(),
            )
        } else {
            svc.next_check_at().filter(|_| !checking).map(|at| {
                caption(theme, format!("Next check {}", clock_time(at, now))).into_any_element()
            })
        };

        let open = self.ui.open.as_deref() == Some(KEY);
        let details = last.clone().map(|c| {
            let button = btn_ghost(theme, "Details")
                .id("tor-check-details")
                .on_click(cx.listener(|this, _, _, cx| {
                    let t = &mut this.ui;
                    t.open = if t.open.as_deref() == Some(KEY) {
                        None
                    } else {
                        Some(KEY.to_string())
                    };
                    cx.notify();
                }));
            let mut el = div().relative().child(button);
            if open {
                let card = self.check_summary_card(theme, &c, now, cx);
                el = el.child(float_top(
                    "tor-check-pop-float",
                    div().child(card),
                    34.0,
                    cx,
                ));
            }
            el
        });

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .child(switch)
            .child(title)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .child(SharedString::from(outcome.join(" · "))),
                    )
                    .children(next),
            )
            .children(details)
    }

    /// The last check, item by item (status card > Details, 8.11.4).
    fn check_summary_card(
        &mut self,
        theme: &Theme,
        c: &seiton_torrent::automatic::CheckSummary,
        now: i64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let heading = |text: String| {
            div()
                .pt(px(layout::SPACE_SM))
                .text_size(ui_size(layout::TEXT_SMALL))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(SharedString::from(text))
        };
        let line = |left: String, right: String| {
            div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_MD))
                .text_size(ui_size(layout::TEXT_SMALL))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(left)),
                )
                .child(caption(theme, right))
        };
        let mut intro = format!(
            "Checked {} · {} torrents",
            clock_time(c.at, now),
            c.looked_at
        );
        if c.searches > 0 {
            intro.push_str(&format!(
                " · {} group search{}",
                c.searches,
                if c.searches == 1 { "" } else { "es" }
            ));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .p(px(layout::SPACE_MD))
            .child(caption(theme, intro));
        if !c.automatic {
            body = body.child(caption(
                theme,
                "Automatic downloads were off: selected torrents stayed in the feed.",
            ));
        }
        if !c.downloaded.is_empty() {
            let what = if c.held {
                "Added to the queue"
            } else {
                "Downloading"
            };
            body = body.child(heading(format!("{what} ({})", c.downloaded.len())));
            for t in c.downloaded.iter().take(12) {
                body = body.child(line(t.clone(), String::new()));
            }
        }
        if !c.waiting.is_empty() {
            body = body.child(heading(format!(
                "Waiting for a better release ({})",
                c.waiting.len()
            )));
            for (t, at) in c.waiting.iter().take(12) {
                body = body.child(line(t.clone(), format!("until {}", clock_time(*at, now))));
            }
        }
        if !c.skipped.is_empty() {
            body = body.child(heading(format!("Skipped ({})", c.skipped_total())));
            for (reason, n) in &c.skipped {
                body = body.child(line(reason.clone(), n.to_string()));
            }
        }
        popover_card(theme)
            .id("tor-check-pop-card")
            .w(px(420.0))
            .max_h(px(440.0))
            .overflow_y_scroll()
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_XS))
                    .p(px(6.0))
                    .child(
                        btn_ghost(theme, "Automatic download settings")
                            .id("tor-check-pop-settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ui.open = None;
                                cx.emit(PageEvent::OpenTorrentSettings(
                                    super::settings::TorrentTab::Automatic,
                                ));
                            })),
                    ),
            )
    }

    // ---- feed ----------------------------------------------------------------------------

    fn feed_tab(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // Row times and verdict countdowns of this draw share one clock reading (#253).
        self.ui.now = AppState::now();
        // `all_rows` and `verdicts` are shared with the cache; the views below are references.
        let (feed, all_rows, status, checking, new_results, show_hidden) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            (
                t.feed.clone(),
                t.rows.clone(),
                t.status.clone(),
                t.checking,
                t.new_results,
                s.session.torrents.show_hidden,
            )
        };
        let (verdicts, view, automatic, intro, would_download) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            (
                t.verdicts.clone(),
                FeedView::parse(&s.session.torrents.feed_view),
                t.settings.automatic.enabled,
                !t.settings.automatic.enabled && !s.session.torrents.automatic_intro_dismissed,
                t.would_download,
            )
        };
        // Every marked row, whatever the quick view: the bar acts on all of them.
        let marked: Vec<String> = all_rows
            .iter()
            .filter(|r| r.state == ItemState::Selected)
            .map(|r| r.key.clone())
            .collect();
        // Quick views (8.11.4): what downloads, what does not.
        let counts = {
            let n = |download: bool| {
                all_rows
                    .iter()
                    .filter(|r| show_hidden || r.state != ItemState::DiscardedHidden)
                    .filter(|r| verdicts.get(&r.key).is_some_and(|v| v.is_download()) == download)
                    .count()
            };
            (n(true), n(false))
        };
        let rows: Vec<&FeedRow> = all_rows
            .iter()
            .filter(|r| {
                let download = verdicts.get(&r.key).is_some_and(|v| v.is_download());
                match view {
                    FeedView::All => true,
                    FeedView::Download => download,
                    FeedView::Skipped => !download,
                }
            })
            .collect();
        let hidden = rows
            .iter()
            .filter(|r| r.state == ItemState::DiscardedHidden)
            .count();
        let rows: Vec<&FeedRow> = rows
            .into_iter()
            .filter(|r| show_hidden || r.state != ItemState::DiscardedHidden)
            .collect();

        // Search field (9.6, #103 item 6), then search results and source errors (9.1).
        // Offline lives in the header.
        let field_text = !read_input(&self.ui.feed_search, cx).is_empty();
        let mut chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(
                div()
                    .w(px(320.0))
                    .child(search_field(theme, &self.ui.feed_search).when(
                        field_text || feed.query.is_some(),
                        |el| {
                            el.child(
                                icon_button(theme, Icon::Close, true)
                                    .size(px(20.0))
                                    .id("tor-search-clear")
                                    .tooltip(text_tooltip("Back to the latest feed"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.end_feed_search(window, cx);
                                    })),
                            )
                        },
                    )),
            );
        let view_chip = |v: FeedView, label: String, cx: &mut Context<Self>| {
            let active = view == v;
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "tor-view-{v:?}"
                ))))
                .px(px(10.0))
                .py(px(3.0))
                .rounded_full()
                .cursor_pointer()
                .border_1()
                .border_color(if active { theme.accent } else { theme.border })
                .when(active, |el| {
                    el.text_color(theme.text).bg(theme.accent.opacity(0.12))
                })
                .hover(|s| s.text_color(theme.text))
                .child(SharedString::from(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, _| {
                        s.session.torrents.feed_view = v.as_str().to_string();
                        s.save_session();
                    });
                    this.ui.selected = None;
                    cx.notify();
                }))
        };
        let views = div()
            .flex()
            .flex_row()
            .gap(px(6.0))
            .child(view_chip(FeedView::All, "All".into(), cx))
            .child(view_chip(
                FeedView::Download,
                format!(
                    "{} ({})",
                    if automatic {
                        "Will download"
                    } else {
                        "Selected"
                    },
                    counts.0
                ),
                cx,
            ))
            .child(view_chip(
                FeedView::Skipped,
                format!("Skipped ({})", counts.1),
                cx,
            ));
        chips = chips.child(views);
        let feed_status = self.feed_status(theme, cx);
        if new_results && feed.query.is_some() {
            chips = chips.child(
                badge_accent(theme, "New results available")
                    .id("tor-new-results")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.end_feed_search(window, cx);
                        this.state.update(cx, |s, _| s.torrent.new_results = false);
                    })),
            );
        }
        if let Some(e) = &feed.error {
            chips = chips.child(notice_chip(theme, true, e.clone()));
        }
        chips = chips.child(div().flex_1()).child(feed_status);

        // Focus the table when the page or the Feed tab opens (#7), unless the Find drawer
        // is open (it owns its own fields).
        if rows.is_empty() {
            // No table to hold the focus: give it back to the shell. The request stays, so
            // the table takes the focus once a feed check fills it.
            if self.ui.focus.is_focused(window) {
                self.focus_shell(window, cx);
            }
        } else if std::mem::take(&mut self.ui.focus_on_show) && self.ui.find.is_none() {
            window.focus(&self.ui.focus, cx);
        }
        let table = if rows.is_empty() {
            let no_feed = self
                .state
                .read(cx)
                .torrent
                .settings
                .discovery
                .source_id
                .is_empty();
            let (title, body) = match view {
                _ if no_feed => (
                    "Choose a feed",
                    "Seiton contacts no torrent site until you choose a feed in the menu above, \
                     or add your own in Settings > Torrents.",
                ),
                _ if checking => (
                    "Checking new torrents...",
                    "Check the feed, or search for a title with the search field.",
                ),
                FeedView::Download if automatic => (
                    "Nothing to download",
                    "No new episode in this feed passes your filters. Skipped shows why.",
                ),
                FeedView::Download => (
                    "Nothing selected",
                    "No new episode in this feed passes your filters. Skipped shows why.",
                ),
                FeedView::Skipped => ("Nothing skipped", "Every torrent in this feed passes."),
                FeedView::All => (
                    "No torrents",
                    "Check the feed, or search for a title with the search field.",
                ),
            };
            empty_state(theme, Icon::Magnet, title, body).into_any_element()
        } else {
            // While a check runs the list is dimmed and ignores the mouse (9.1).
            div()
                .relative()
                .child(self.feed_table(theme, &rows, window, cx))
                .when(checking, |el| {
                    el.opacity(0.5)
                        .child(div().id("tor-busy").absolute().inset_0().occlude())
                })
                .into_any_element()
        };
        let hidden_link = (hidden > 0).then(|| {
            div()
                .id("tor-show-hidden")
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(theme.accent)
                .child(SharedString::from(if show_hidden {
                    format!("Hide hidden items ({hidden})")
                } else {
                    format!("Show hidden ({hidden})")
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, _| {
                        s.session.torrents.show_hidden = !s.session.torrents.show_hidden;
                        s.save_session();
                    });
                    cx.notify();
                }))
        });
        let mark_bar = (!marked.is_empty()).then(|| self.marked_bar(theme, marked, checking, cx));
        let intro = intro.then(|| self.automatic_intro(theme, would_download, cx));

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .children(intro)
            .child(chips)
            .child(table)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(2.0))
                    .children(status.map(|s| caption(theme, s)))
                    .child(div().flex_1())
                    .children(hidden_link),
            )
            .children(mark_bar)
    }

    /// "Download new episodes automatically": the Feed's setup card while automatic downloads
    /// are off and the card was not closed (8.11.4). Says what would happen before anything
    /// does.
    fn automatic_intro(&mut self, theme: &Theme, would: usize, cx: &mut Context<Self>) -> Div {
        let (client, client_status) = {
            let t = &self.state.read(cx).torrent;
            (t.settings.download.client, t.client_status.clone())
        };
        let client_down = matches!(
            (client, &client_status),
            (c, Some((false, _, _))) if c != seiton_torrent::ClientKind::External
        );
        let would_line = match would {
            0 => "Nothing in the feed right now would download.".to_string(),
            1 => "1 torrent in the feed right now would download.".to_string(),
            n => format!("{n} torrents in the feed right now would download."),
        };
        let detail = if client_down {
            format!(
                "{} is not reachable yet, so nothing can download.",
                client.label()
            )
        } else {
            would_line
        };
        // One plate of light per view: with the client down, reaching it is the only next step.
        let setup = client_down.then(|| {
            btn_primary(theme, format!("Set up {}", client.label()))
                .id("tor-intro-client")
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(PageEvent::OpenTorrentSettings(
                        super::settings::TorrentTab::Clients,
                    ));
                }))
        });
        let turn_on = btn_primary(theme, "Turn on")
            .id("tor-intro-on")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.automatic.enabled = true);
                    s.session.torrents.automatic_intro_dismissed = true;
                    s.save_session();
                    s.services.torrents.check_now();
                });
                cx.notify();
            }));
        let review = btn_ghost(theme, "Review filters")
            .id("tor-intro-filters")
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(PageEvent::OpenTorrentSettings(
                    super::settings::TorrentTab::Automatic,
                ));
            }));
        let dismiss = btn_ghost(theme, "Not now")
            .id("tor-intro-dismiss")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, _| {
                    s.session.torrents.automatic_intro_dismissed = true;
                    s.save_session();
                });
                cx.notify();
            }));
        // A slim strip, not a card: it must not push the feed off the screen.
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .px(px(layout::SPACE_LG))
            .py(px(10.0))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .when(client_down, |el| {
                el.child(icon(Icon::Warning).size(px(14.0)).text_color(theme.warning))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(260.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Download new episodes automatically"),
                    )
                    .child(caption(theme, detail)),
            )
            .children(setup)
            .when(!client_down, |el| el.child(turn_on))
            .child(review)
            .child(dismiss)
    }

    /// Shown only while rows are marked, by the user or by filters (9.1, redesign).
    fn marked_bar(
        &mut self,
        theme: &Theme,
        marked: Vec<String>,
        checking: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let n = marked.len();
        let download = btn_primary(theme, "Download")
            .id("tor-download-marked")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tor_svc(cx).download_marked();
                this.flash_held(n, cx);
                cx.notify();
            }));
        let discard = btn_ghost(theme, "Skip")
            .id("tor-discard-marked")
            .tooltip(text_tooltip(
                "Skip the marked torrents: they are archived and not downloaded later",
            ))
            .when(checking, |el| el.opacity(0.4))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !checking {
                    this.tor_svc(cx).discard_marked();
                }
                cx.notify();
            }));
        let clear = btn_ghost(theme, "Clear")
            .id("tor-clear-marked")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tor_svc(cx).mark(&marked, false);
                cx.notify();
            }));
        div().flex().flex_row().justify_center().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pl(px(16.0))
                .pr(px(6.0))
                .py(px(6.0))
                .rounded(px(layout::CARD_RADIUS))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_raised)
                .child(
                    div()
                        .mr(px(8.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(format!("{n} marked"))),
                )
                .child(download)
                .child(discard)
                .child(div().w(px(1.0)).h(px(18.0)).mx(px(4.0)).bg(theme.border))
                .child(clear),
        )
    }

    /// Probe the API client every minute while the feed is shown (toolbar status dot).
    fn probe_client(&mut self, cx: &mut Context<Self>) {
        let now = AppState::now();
        let (kind, due) = {
            let t = &self.state.read(cx).torrent;
            (
                t.settings.download.client,
                !t.client_probe_running
                    && t.client_status
                        .as_ref()
                        .is_none_or(|(_, _, at)| now - at >= 60),
            )
        };
        if kind == seiton_torrent::ClientKind::External || !due {
            return;
        }
        self.state
            .update(cx, |s, _| s.torrent.client_probe_running = true);
        let svc = self.tor_svc(cx);
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_client(kind).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let now = AppState::now();
                this.state.update(cx, |s, _| {
                    s.torrent.client_probe_running = false;
                    // #285: downloads waiting for the client go on now, not at the next
                    // slow check.
                    if matches!(r, Ok(Ok(_))) {
                        s.services.torrents.client_reachable(kind);
                    }
                    s.torrent.client_status = Some(match r {
                        Ok(Ok(v)) => (true, v, now),
                        Ok(Err(e)) => (false, e, now),
                        Err(e) => (false, e.to_string(), now),
                    });
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Toolbar "Downloads" button with the client status dot and the queue popover (14.7).
    fn downloads_popover_button(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        const KEY: &str = "tor-dl-pop";
        let open = self.ui.open.as_deref() == Some(KEY);
        // The queue is only copied for the open popover, and only the rows it shows (#253);
        // the client wait only for it too, the on-hold count for the label (#285).
        let (client, status, downloads, client_wait, held) = {
            let t = &self.state.read(cx).torrent;
            let shown = if open { 8 } else { 0 };
            (
                t.settings.download.client,
                t.client_status.clone(),
                t.downloads.iter().take(shown).cloned().collect::<Vec<_>>(),
                t.client_wait.clone().filter(|_| open),
                t.held_downloads(),
            )
        };
        // The dot gets words too (UX.md 4.4): "qBittorrent · not running".
        let (dot, tip, word) = match (client, &status) {
            (seiton_torrent::ClientKind::External, _) => (
                ink(0.25),
                "Torrents open in the default or a custom application.".to_string(),
                None,
            ),
            (_, Some((true, v, _))) => (
                theme.success,
                format!("{}: connected ({v})", client.label()),
                Some("connected"),
            ),
            (_, Some((false, e, _))) => (
                theme.danger,
                format!("{}: {e}", client.label()),
                Some("not running"),
            ),
            (_, None) => (
                ink(0.25),
                format!("{}: checking...", client.label()),
                Some("checking"),
            ),
        };
        // #285: downloads on hold matter more than the dot's word; the dot keeps the status.
        let label = if held > 0 {
            SharedString::from(format!("{} \u{b7} {held} on hold", client_short(client)))
        } else {
            match word {
                Some(w) => SharedString::from(format!("{} \u{b7} {w}", client_short(client))),
                None => SharedString::new_static(client_short(client)),
            }
        };
        let button = btn_ghost(theme, "")
            .id("tor-dl-btn")
            .when(!open, |el| el.tooltip(text_tooltip(tip)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(7.0)).rounded_full().bg(dot))
                    .child(label),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let t = &mut this.ui;
                t.open = if t.open.as_deref() == Some(KEY) {
                    None
                } else {
                    Some(KEY.to_string())
                };
                cx.notify();
            }));
        let mut el = div().relative().child(button);
        if open {
            let now = AppState::now();
            let mut list = div().flex().flex_col();
            if downloads.is_empty() {
                list = list.child(
                    div()
                        .p(px(10.0))
                        .child(caption(theme, SharedString::new_static("No downloads"))),
                );
            }
            for d in downloads {
                list = list.child(self.download_row(theme, d, now, "pop", true, cx));
            }
            // #285: the closed client and "Start all" where the queue is looked at.
            let banner = client_wait.map(|w| {
                div().p(px(layout::SPACE_XS)).child(self.client_wait_banner(
                    theme,
                    &w,
                    "tor-dl-pop-start-client",
                    cx,
                ))
            });
            let start_all = (held > 0).then(|| {
                btn_ghost(theme, "Start all")
                    .id("tor-dl-pop-start-all")
                    .tooltip(text_tooltip("Start the downloads on hold"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tor_svc(cx).start_held_downloads();
                    }))
            });
            let card = popover_card(theme)
                .id("tor-dl-pop-card")
                .w(px(460.0))
                .max_h(px(420.0))
                .overflow_y_scroll()
                .children(banner)
                .child(list)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(layout::SPACE_XS))
                        .p(px(6.0))
                        .children(start_all)
                        .child(
                            btn_ghost(theme, SharedString::new_static("Show all downloads"))
                                .id("tor-dl-pop-all")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.open = None;
                                    this.ui.tab = TorTab::Downloads;
                                    cx.notify();
                                })),
                        ),
                );
            el = el.child(float_top("tor-dl-pop-float", div().child(card), 34.0, cx));
        }
        el.into_any_element()
    }

    fn feed_table(
        &mut self,
        theme: &Theme,
        rows: &[&FeedRow],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let ui = &self.ui;
        let sort = ui.sort;
        let selected = ui.selected.clone();
        let collapsed = ui.collapsed;
        let focus = ui.focus.clone();
        let columns = {
            let s = self.state.read(cx);
            let viewport = f32::from(window.viewport_size().width);
            // As `Shell::sidebar_rest_width`, which this page can't reach.
            let nav = if s.sidebar_collapsed {
                0.0
            } else if viewport < layout::RAIL_BELOW_WIDTH {
                layout::RAIL_WIDTH
            } else {
                s.sidebar_width
            };
            let table_w = viewport - nav - 2.0 * layout::PAGE_GUTTER;
            fit_feed_columns(feed_columns(s), table_w)
        };
        // Rows in the order they are drawn (collapsed groups skipped), for the arrow keys (#7).
        let mut visible: Vec<String> = Vec::new();

        let header_cell = |col: Col, cx: &mut Context<Self>| {
            let caret = match sort {
                Some((c, desc)) if c == col => {
                    if desc {
                        " ▾"
                    } else {
                        " ▴"
                    }
                }
                _ => "",
            };
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "tor-h-{}",
                    col.id()
                ))))
                .flex_1()
                .min_w_0()
                .when(
                    matches!(
                        col,
                        Col::Size | Col::Seeders | Col::Leechers | Col::Downloads
                    ),
                    |el| el.text_right(),
                )
                .cursor_pointer()
                .truncate()
                .hover(|s| s.text_color(theme.text))
                .child(SharedString::from(format!("{}{caret}", col.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = &mut this.ui;
                    ui.sort = match ui.sort {
                        Some((c, desc)) if c == col => Some((col, !desc)),
                        _ => Some((col, col.first_desc())),
                    };
                    cx.notify();
                }))
        };
        let mut header = div()
            .id("tor-header")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            // Header context menu: show/hide columns (9.1).
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.ui.col_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            .child(div().w(px(16.0)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .child(header_cell(Col::Title, cx)),
            );
        for &(col, w) in &columns {
            let grip = div()
                .id(ElementId::from(SharedString::from(format!(
                    "tor-grip-{}",
                    col.id()
                ))))
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(-6.0))
                .w(px(6.0))
                .cursor_col_resize()
                .on_drag(FeedResize(col), |_, _, _, cx| cx.new(|_| NoGhost));
            header = header.child(
                div()
                    .relative()
                    .w(px(w))
                    .flex_none()
                    .flex()
                    .child(header_cell(col, cx))
                    .child(grip)
                    .on_drag_move(cx.listener(
                        move |this, ev: &DragMoveEvent<FeedResize>, _, cx| {
                            if ev.drag(cx).0 != col {
                                return;
                            }
                            let width = f32::from(ev.event.position.x - ev.bounds.left())
                                .clamp(24.0, 640.0);
                            this.state.update(cx, |s, _| {
                                update_column(s, col, |c| c.width = width.round() as u32)
                            });
                            cx.notify();
                        },
                    )),
            );
        }

        // The verdict column (8.11.4), then room for the row actions that show on hover.
        header = header
            .child(div().w(px(VERDICT_W)).flex_none().child("Status"))
            .child(div().w(px(ROW_ACTIONS_W)).flex_none());
        let mut table = div()
            .id("tor-table")
            .track_focus(&focus)
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            // A finished resize is saved once, when the drag ends.
            .on_drop(cx.listener(|this, _: &FeedResize, _, cx| {
                this.state.read(cx).save_session();
            }))
            // Enter downloads the selected row whatever its check state (9.4). With an overlay
            // open it does nothing; the handler still stops the action, so the shell's
            // library-level OpenDetails does not fire either.
            .on_action(cx.listener(|this, _: &crate::actions::OpenDetails, _, cx| {
                if this.ui.overlay_open() {
                    return;
                }
                if let Some(k) = this.ui.selected.clone() {
                    this.download_feed(std::slice::from_ref(&k), cx);
                    cx.notify();
                }
            }))
            .child(header);

        for cat in [
            TorrentCategory::Anime,
            TorrentCategory::Batch,
            TorrentCategory::Other,
        ] {
            let gi = group_index(cat);
            let mut group: Vec<&FeedRow> =
                rows.iter().copied().filter(|r| r.group == cat).collect();
            if group.is_empty() {
                continue;
            }
            if let Some((col, desc)) = sort {
                sort_rows(&mut group, col, desc);
            }
            let is_collapsed = collapsed[gi];
            // One shared list per group (#252): the group checkbox, the collapse handler and
            // every row's shift-click handler hold a reference, not a copy each.
            let keys: Rc<[String]> = group.iter().map(|r| r.key.clone()).collect();
            let (group_keys, collapse_keys) = (keys.clone(), keys.clone());
            let all_marked = group.iter().all(|r| r.state == ItemState::Selected);
            let group_check = checkbox(theme, all_marked)
                .id(ElementId::from(SharedString::from(format!("tor-gc-{gi}"))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.tor_svc(cx).mark(&group_keys, !all_marked);
                    cx.notify();
                }));
            table = table.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("tor-g-{gi}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(hairline(0.04))
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(group_check)
                    .child(
                        icon(if is_collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        })
                        .size(px(12.0))
                        .text_color(theme.text_faint),
                    )
                    .child(SharedString::from(format!(
                        "{} ({})",
                        cat.label(),
                        group.len()
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let ui = &mut this.ui;
                        ui.collapsed[gi] = !ui.collapsed[gi];
                        // Collapsing hides the selected row: drop the selection, so Enter
                        // cannot download a row out of sight and the arrows start again
                        // from the visible rows (#7).
                        if ui.collapsed[gi]
                            && ui
                                .selected
                                .as_ref()
                                .is_some_and(|s| collapse_keys.contains(s))
                        {
                            ui.selected = None;
                        }
                        cx.notify();
                    })),
            );
            if is_collapsed {
                continue;
            }
            visible.extend_from_slice(&keys);
            for r in group {
                table =
                    table.child(self.feed_row(theme, r, &keys, &columns, selected.as_deref(), cx));
            }
        }
        table.on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
            if this.ui.overlay_open() {
                return;
            }
            let k = &ev.keystroke;
            // Arrow keys, Home/End and PageUp/PageDown move the selection (#7).
            if let Some(mv) = selection_move(k) {
                let ui = &mut this.ui;
                let current = ui
                    .selected
                    .as_ref()
                    .and_then(|s| visible.iter().position(|v| v == s));
                let page =
                    rows_per_page(f32::from(this.scroll.bounds().size.height), ui.row_h.get());
                if let Some(i) = move_selection(current, visible.len(), mv, page) {
                    ui.selected = Some(visible[i].clone());
                    ui.reveal = true;
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            // Shift+F10 / the Menu key open the context menu of the selected row (9.5).
            // gpui names the Menu key (VK_APPS on Windows, the XKB `Menu` keysym on Linux)
            // "menu" (gpui_windows/src/events.rs, gpui_linux/src/linux/platform.rs).
            let menu_key = (k.key == "f10" && k.modifiers.shift) || k.key == "menu";
            if !menu_key {
                return;
            }
            if let Some(key) = this.ui.selected.clone() {
                this.ui.menu = Some((key, window.mouse_position()));
                cx.stop_propagation();
                cx.notify();
            }
        }))
    }

    fn feed_row(
        &mut self,
        theme: &Theme,
        r: &FeedRow,
        group_keys: &Rc<[String]>,
        columns: &[(Col, f32)],
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let key = r.key.clone();
        let checked = r.state == ItemState::Selected;
        let inactive = matches!(
            r.state,
            ItemState::DiscardedInactive | ItemState::DiscardedHidden
        );
        let is_selected = selected == Some(key.as_str());
        let cell = |text: SharedString, w: f32| div().w(px(w)).flex_none().truncate().child(text);
        // Figures line up down the column: mono and right-aligned (Style DNA rule 6).
        let figure = |text: SharedString, w: f32| {
            cell(text, w)
                .font_family(MONO_FONT)
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_right()
        };
        let num = |v: Option<u32>| {
            v.map(|n| SharedString::from(n.to_string()))
                .unwrap_or_default()
        };
        let group_keys = group_keys.clone();
        let k_check = key.clone();
        let check = checkbox(theme, checked)
            .id(ElementId::from(SharedString::from(format!("tor-c-{key}"))))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let svc = this.tor_svc(cx);
                let new = !checked;
                let ui = &mut this.ui;
                // Shift+click applies to the range from the last checked row (same group).
                let keys = match (&ui.last_checked, ev.modifiers().shift) {
                    (Some(last), true) => {
                        let a = group_keys.iter().position(|k| k == last);
                        let b = group_keys.iter().position(|k| *k == k_check);
                        match (a, b) {
                            (Some(a), Some(b)) => group_keys[a.min(b)..=a.max(b)].to_vec(),
                            _ => vec![k_check.clone()],
                        }
                    }
                    _ => vec![k_check.clone()],
                };
                if new {
                    ui.last_checked = Some(k_check.clone());
                }
                svc.mark(&keys, new);
                cx.notify();
            }));
        let k_click = key.clone();
        let k_menu = key.clone();
        let (k_dl, k_more) = (key.clone(), key.clone());
        let tooltip = format!("{}\n{}", r.raw_title, r.description);
        // Download and the row menu, shown on hover or when selected (redesign).
        let actions = div()
            .w(px(ROW_ACTIONS_W))
            .flex_none()
            .flex()
            .flex_row()
            .justify_end()
            .gap(px(2.0))
            .opacity(if is_selected { 1.0 } else { 0.0 })
            .group_hover("tor-row", |s| s.opacity(1.0))
            .child(
                icon_button(theme, Icon::Download, true)
                    .id(ElementId::from(SharedString::from(format!("tor-dl-{key}"))))
                    .tooltip(text_tooltip("Download torrent (Enter)"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.download_feed(std::slice::from_ref(&k_dl), cx);
                        cx.notify();
                    })),
            )
            .child(
                icon_button(theme, Icon::More, true)
                    .id(ElementId::from(SharedString::from(format!(
                        "tor-more-{key}"
                    ))))
                    .tooltip(text_tooltip("More (Shift+F10)"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.ui.selected = Some(k_more.clone());
                        this.ui.menu = Some((k_more.clone(), window.mouse_position()));
                        cx.notify();
                    })),
            );
        let mut row = div()
            .id(ElementId::from(SharedString::from(format!("tor-r-{key}"))))
            .group("tor-row")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(hairline(0.04))
            .text_size(ui_size(layout::TEXT_BODY))
            .when(inactive, |el| el.text_color(theme.text_faint))
            .when(is_selected, |el| el.bg(theme.selected_bg()))
            .when(!is_selected, |el| el.hover(|s| s.bg(wash(0.03))))
            .child(check)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(airing_dot(theme, r.airing))
                    .child(
                        div()
                            .id(ElementId::from(SharedString::from(format!("tor-t-{key}"))))
                            .min_w_0()
                            .truncate()
                            .tooltip(text_tooltip(tooltip))
                            // Long names lose their middle, not the episode at the end.
                            .child(seiton_core::format::truncate_middle(&r.title, 90, 32)),
                    ),
            );
        for &(col, w) in columns {
            row = row.child(match col {
                Col::Episode => cell(r.episode.clone(), w)
                    .when(r.new_episode && !inactive, |el| el.text_color(theme.accent)),
                Col::Group => cell(r.release_group.clone(), w),
                Col::Size => figure(r.size.clone(), w),
                Col::Video => cell(r.video.clone(), w),
                Col::Seeders => figure(num(r.seeders), w),
                Col::Leechers => figure(num(r.leechers), w),
                Col::Downloads => figure(num(r.downloads), w),
                Col::Description => {
                    cell(r.description.clone(), w).text_size(ui_size(layout::TEXT_SMALL))
                }
                Col::Filename => cell(r.filename.clone(), w).text_size(ui_size(layout::TEXT_SMALL)),
                Col::Date | Col::Title => {
                    cell(short_date(&r.date, self.ui.now), w).text_size(ui_size(layout::TEXT_SMALL))
                }
            });
        }
        let verdict = verdict_cell(
            theme,
            &key,
            self.state.read(cx).torrent.verdicts.get(&r.key),
            self.ui.now,
        );
        row = row.child(verdict);
        // The selected row reports its height (PageUp/PageDown step) and, after a keyboard
        // move, scrolls itself into view (#7).
        if is_selected {
            let reveal = std::mem::take(&mut self.ui.reveal);
            let row_h = self.ui.row_h.clone();
            let scroll = self.scroll.clone();
            row = row.relative().child(
                canvas(
                    move |bounds, window, _| {
                        row_h.set(f32::from(bounds.size.height));
                        if reveal {
                            reveal_in_scroll(&scroll, bounds, window);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }
        row.child(actions)
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.ui.selected = Some(k_click.clone());
                window.focus(&this.ui.focus, cx);
                // Double-click downloads whatever the check state (9.4).
                if ev.click_count() >= 2 {
                    this.download_feed(std::slice::from_ref(&k_click), cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.ui.selected = Some(k_menu.clone());
                    this.ui.menu = Some((k_menu.clone(), ev.position));
                    cx.notify();
                }),
            )
    }

    /// Header context menu: show/hide feed columns, reset widths (9.1, P2).
    fn render_feed_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.ui.col_menu?;
        let theme = Theme::of(cx).clone();
        let visible: Vec<Col> = feed_columns(self.state.read(cx))
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        let mut card = popover_card(&theme).w(px(220.0));
        for c in Col::OPTIONAL {
            let on = visible.contains(&c);
            card = card.child(
                menu_row(&theme, false)
                    .id(ElementId::from(SharedString::from(format!(
                        "tor-cm-{}",
                        c.id()
                    ))))
                    .child(checkbox(&theme, on))
                    .child(SharedString::from(c.menu_label()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |s, _| {
                            update_column(s, c, |x| x.visible = !on);
                            s.save_session();
                        });
                        cx.notify();
                    })),
            );
        }
        card = card.child(menu_separator()).child(
            menu_row(&theme, false)
                .id("tor-cm-reset")
                .child(div().w(px(16.0)))
                .child(SharedString::new_static("Reset to defaults"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.col_menu = None;
                    this.state.update(cx, |s, _| {
                        s.session.torrents.columns.clear();
                        s.save_session();
                    });
                    cx.notify();
                })),
        );
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("tor-col-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.ui.col_menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::motion::menu_in(
                                "tor-col-menu-in",
                                div().child(frosted(layout::CARD_RADIUS, card)),
                            )),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// The row context menu (9.5).
    fn render_feed_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (key, position) = self.ui.menu.clone()?;
        let theme = Theme::of(cx).clone();
        let row = self
            .state
            .read(cx)
            .torrent
            .rows
            .iter()
            .find(|r| r.key == key)
            .cloned()?;
        let item = |id: &str, glyph: Option<Icon>, label: &str, enabled: bool| {
            menu_row(&theme, false)
                .id(ElementId::from(SharedString::from(format!("tor-m-{id}"))))
                .when(!enabled, |el| el.opacity(0.4))
                .child(match glyph {
                    Some(g) => icon(g)
                        .size(px(14.0))
                        .text_color(theme.text_muted)
                        .into_any_element(),
                    None => div().w(px(14.0)).into_any_element(),
                })
                .child(SharedString::from(label.to_string()))
        };
        let close = |this: &mut TorrentsPage| this.ui.menu = None;
        let k = key.clone();
        let mut card = popover_card(&theme).w(px(280.0)).child(
            item("download", Some(Icon::Download), "Download torrent", true)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.download_feed(std::slice::from_ref(&k), cx);
                    cx.notify();
                })),
        );
        if let Some(id) = row.media_id {
            card = card.child(
                item("info", Some(Icon::Info), "View anime information", true).on_click(
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.emit(PageEvent::OpenDetails(id));
                    }),
                ),
            );
        }
        if let Some(link) = row.info_link.clone() {
            card = card.child(
                item("tinfo", None, "View torrent information", true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        cx.open_url(&link);
                        cx.notify();
                    },
                )),
            );
        }
        let k = key.clone();
        card = card.child(menu_separator()).child(
            item("discard", Some(Icon::Close), "Skip", true).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    this.tor_svc(cx).discard(std::slice::from_ref(&k));
                    cx.notify();
                },
            )),
        );
        if let Some(anime) = row.media_id {
            let (group, resolution) = (row.release_group.to_string(), row.resolution.clone());
            card = card
                .child(
                    item(
                        "discard-all",
                        Some(Icon::Filter),
                        "Skip all torrents for this anime",
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.state
                            .read(cx)
                            .torrent_job(move |svc| svc.discard_all_for_anime(anime));
                        cx.notify();
                    })),
                )
                .child(
                    item(
                        "fansub",
                        Some(Icon::Filter),
                        "Prefer this group for this anime",
                        !row.release_group.is_empty(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        let (group, resolution) = (group.clone(), resolution.clone());
                        this.state.read(cx).torrent_job(move |svc| {
                            svc.select_fansub(anime, &group, &resolution);
                        });
                        cx.notify();
                    })),
                );
        }
        let k = key.clone();
        let title = row.parsed_title.clone();
        let title2 = row.parsed_title.clone();
        let why_label = explain_text(
            self.state.read(cx).torrent.verdicts.get(&key),
            AppState::now(),
        )
        .0;
        card = card
            .child(
                item("why", Some(Icon::Info), why_label, true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        this.ui.explain_seq += 1;
                        let seq = this.ui.explain_seq;
                        let s = this.state.read(cx);
                        let row = s.torrent.rows.iter().find(|r| r.key == k);
                        this.ui.explain = Some(Explain {
                            seq,
                            title: row.map(|r| r.raw_title.to_string()).unwrap_or_default(),
                            trace: Trace::Loading,
                            verdict: s.torrent.verdicts.get(&k).cloned(),
                            media_id: row.and_then(|r| r.media_id),
                            group: row.map(|r| r.release_group.to_string()).unwrap_or_default(),
                            resolution: row.map(|r| r.resolution.clone()).unwrap_or_default(),
                        });
                        this.load_trace(seq, k.clone(), cx);
                        cx.notify();
                    },
                )),
            )
            .child(menu_separator())
            .child(
                item(
                    "more",
                    Some(Icon::Search),
                    "Search for more torrents with this title",
                    !title.is_empty(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this);
                    if !title.is_empty() {
                        this.search_feed(&title, window, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                item(
                    "anilist",
                    Some(Icon::Search),
                    "Search for anime with this title",
                    !title2.is_empty(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    if !title2.is_empty() {
                        cx.emit(PageEvent::SearchAniList(title2.clone()));
                    }
                    cx.notify();
                })),
            );
        let magnet = row.magnet.clone();
        let link = row.link.clone();
        card = card.child(menu_separator());
        if let Some(m) = magnet {
            card = card.child(
                item("copy-magnet", None, "Copy magnet link", true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        close(this);
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(m.clone()));
                        cx.notify();
                    },
                )),
            );
        }
        if !link.is_empty() && !link.starts_with("magnet:") {
            card = card.child(item("copy-link", None, "Copy torrent link", true).on_click(
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()));
                    cx.notify();
                }),
            ));
        }
        if let Some(id) = row.media_id {
            let group = row.release_group.to_string();
            let res = row.resolution.clone();
            card = card.child(menu_separator()).child(
                item("prefs", Some(Icon::Filter), "Torrent preferences...", true).on_click(
                    cx.listener(move |this, _, window, cx| {
                        close(this);
                        let seed = super::torrent_prefs::PrefsSeed {
                            group: group.clone(),
                            resolution: res.clone(),
                            always: false,
                        };
                        this.open_torrent_prefs(id, Some(seed), window, cx);
                    }),
                ),
            );
        }
        Some(
            deferred(
                anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .id("tor-menu")
                            .occlude()
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                this.ui.menu = None;
                                cx.notify();
                            }))
                            .child(seiton_ui::motion::menu_in(
                                "tor-menu-in",
                                div().child(frosted(layout::CARD_RADIUS, card)),
                            )),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// Work out the "Why?" dialog's filter trace off the UI thread (#254). It is dropped when
    /// the dialog closed or another one opened by then.
    fn load_trace(&mut self, seq: u64, key: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let feed = state.torrent.feed.clone();
        let trace = state.torrent_job(move |svc| svc.explain(&feed, &key));
        cx.spawn(async move |this, cx| {
            // A dropped job (closed channel) failed as well; only an empty trace means no match.
            let trace = match trace.recv().await {
                Ok(Some(t)) => Trace::Ready(t),
                _ => Trace::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(e) = this.ui.explain.as_mut().filter(|e| e.seq == seq) {
                    e.trace = trace;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- downloads (14.7) ----------------------------------------------------------------

    /// Download feed rows (Enter, the row button, double-click, the row menu).
    fn download_feed(&mut self, keys: &[String], cx: &mut Context<Self>) {
        self.tor_svc(cx).download(keys);
        self.flash_held(keys.len(), cx);
    }

    /// When the queue starts on a button (#285), say where the new downloads went.
    fn flash_held(&mut self, n: usize, cx: &mut Context<Self>) {
        if n > 0 && self.tor_svc(cx).queue_held() {
            self.state.update(cx, |s, _| {
                s.flash(crate::torrents::queued_text(n, true), false)
            });
        }
    }

    /// "Start qBittorrent" (#285), or the way to Settings > Torrents > Clients when Seiton does
    /// not know where the client is.
    fn start_client_button(
        &mut self,
        theme: &Theme,
        id: impl Into<ElementId>,
        kind: seiton_torrent::ClientKind,
        can_start: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if can_start {
            btn_ghost(theme, format!("Start {}", client_short(kind)))
                .id(id)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, _| {
                        s.start_torrent_client(kind);
                    });
                    cx.notify();
                }))
                .into_any_element()
        } else {
            btn_ghost(theme, format!("Set up {}", client_short(kind)))
                .id(id)
                .tooltip(text_tooltip(format!(
                    "Seiton could not find {}: choose its executable",
                    kind.label()
                )))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.open = None;
                    cx.emit(PageEvent::OpenTorrentSettings(
                        super::settings::TorrentTab::Clients,
                    ));
                }))
                .into_any_element()
        }
    }

    /// "qBittorrent is not running · 3 downloads wait" with its Start button (#285), on top
    /// of Torrents > Downloads and in the Downloads popover.
    fn client_wait_banner(
        &mut self,
        theme: &Theme,
        w: &seiton_torrent::ClientWait,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let start =
            (!w.starting).then(|| self.start_client_button(theme, id, w.client, w.can_start, cx));
        let hint = if w.starting {
            "Waiting downloads go on as soon as it answers."
        } else if w.client == seiton_torrent::ClientKind::QBittorrent {
            "Downloads go on by themselves when it runs with its Web UI on."
        } else {
            "Downloads go on by themselves when it runs."
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .px(px(layout::SPACE_MD))
            .py(px(layout::SPACE_SM))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(
                icon(if w.starting {
                    Icon::Download
                } else {
                    Icon::Warning
                })
                .size(px(14.0))
                .text_color(if w.starting {
                    theme.accent
                } else {
                    theme.warning
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(SharedString::from(client_wait_text(w))),
                    )
                    .child(caption(theme, hint)),
            )
            .children(start)
    }

    /// One queue row (Downloads tab and toolbar popover).
    fn download_row(
        &mut self,
        theme: &Theme,
        d: seiton_torrent::download::DownloadRequest,
        now: i64,
        prefix: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = d.id;
        let (offline, wait, can_start) = {
            let s = self.state.read(cx);
            let offline = s.connectivity == seiton_sync::Connectivity::Offline;
            let w = s.torrent.client_wait.as_ref();
            (
                offline,
                queue_wait(&d, offline, w),
                w.is_some_and(|w| w.can_start),
            )
        };
        // Offline or a closed client is a normal state: queued downloads wait, no retry
        // countdown and no "Retry now" (redesign, #285).
        let waiting = wait.is_some();
        let (pill, tone) = download_pill(d.state, wait, d.client);
        let state_badge = state_pill(
            theme,
            pill,
            match tone {
                PillTone::Plain => None,
                PillTone::Accent => Some(theme.accent),
                PillTone::Success => Some(theme.success),
                PillTone::Danger => Some(theme.danger),
            },
        );
        let mut details = vec![format!(
            "{} · {}",
            origin_label(d.origin),
            client_short(d.client)
        )];
        if d.attempts > 0 {
            details.push(format!("{} attempts", d.attempts));
        }
        let retrying = d.state == DownloadState::Queued && !waiting;
        if let Some(at) = d.next_attempt_at.filter(|at| *at > now && retrying) {
            details.push(format!("retry in {}", countdown(at - now)));
        }
        if let Some(dest) = d.destination.as_ref().filter(|_| !compact) {
            details.push(dest.display().to_string());
        }
        let folder = d.destination.clone().or_else(|| {
            d.torrent_file
                .as_ref()
                .and_then(|p| p.parent().map(Into::into))
        });
        let eid = |what: &str| ElementId::from(SharedString::from(format!("{prefix}-{what}-{id}")));
        let mut actions = div().flex().flex_row().gap(px(4.0)).flex_none();
        let client_wait = matches!(wait, Some(QueueWait::Client { .. }));
        if matches!(d.state, DownloadState::Failed | DownloadState::Cancelled)
            || (d.state == DownloadState::Queued && d.next_attempt_at.is_some() && !client_wait)
        {
            actions = actions.child(btn_ghost(theme, "Retry now").id(eid("retry")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).retry_download(id);
                }),
            ));
        }
        // #285: held downloads wait for Start; queued ones can be put on hold.
        if d.state == DownloadState::Held {
            actions = actions.child(btn_ghost(theme, "Start").id(eid("start")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).start_download(id);
                }),
            ));
        } else if wait == Some(QueueWait::Client { starting: false }) {
            let start =
                self.start_client_button(theme, eid("start-client"), d.client, can_start, cx);
            actions = actions.child(start);
        } else if d.state == DownloadState::Queued && !client_wait {
            actions = actions.child(btn_ghost(theme, "Hold").id(eid("hold")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).hold_download(id);
                }),
            ));
        }
        if d.state.is_active() && d.state != DownloadState::Held {
            actions = actions.child(btn_ghost(theme, "Cancel").id(eid("cancel")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).cancel_download(id);
                }),
            ));
        } else {
            actions = actions.child(btn_ghost(theme, "Remove").id(eid("remove")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).remove_download(id);
                }),
            ));
        }
        if let Some(f) = folder.filter(|f| f.is_dir()) {
            actions = actions.child(btn_ghost(theme, "Open folder").id(eid("open")).on_click(
                cx.listener(move |_, _, _, _| {
                    let _ = seiton_platform::shell::open_path(&f);
                }),
            ));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(if compact { 10.0 } else { 16.0 }))
            .py(px(if compact { 8.0 } else { 12.0 }))
            .border_b_1()
            .border_color(hairline(0.05))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(div().truncate().child(SharedString::from(d.title.clone())))
                    .child(caption(theme, details.join(" · ")).truncate())
                    .children(
                        d.last_error
                            .clone()
                            .filter(|_| d.state == DownloadState::Failed || !offline)
                            .map(|e| {
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.danger)
                                    .child(SharedString::from(e))
                            }),
                    ),
            )
            .child(actions)
            .child(state_badge)
    }

    fn downloads_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (downloads, client, offline, client_wait) = {
            let s = self.state.read(cx);
            (
                s.torrent.downloads.clone(),
                s.torrent.settings.download.client,
                s.connectivity == seiton_sync::Connectivity::Offline,
                s.torrent.client_wait.clone(),
            )
        };
        let now = AppState::now();
        let transfers = self.transfers_section(theme, cx);
        let waiting = self.waiting_section(theme, now, cx);
        if downloads.is_empty() && waiting.is_none() {
            return div()
                .flex()
                .flex_col()
                .gap(px(24.0))
                .child(empty_state(theme, Icon::Download, "No downloads", ""))
                .children(transfers);
        }
        // #285: the closed client first, it holds the whole queue back.
        let banner = client_wait.map(|w| self.client_wait_banner(theme, &w, "dl-start-client", cx));
        let (held, downloads): (Vec<_>, Vec<_>) = downloads
            .into_iter()
            .partition(|d| d.state == DownloadState::Held);
        let (active, done): (Vec<_>, Vec<_>) =
            downloads.into_iter().partition(|d| d.state.is_active());
        let finished: Vec<i64> = done.iter().map(|d| d.id).collect();
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .children(banner)
            .children(waiting);
        if !held.is_empty() {
            let count = held.len();
            let mut list = list_card(theme);
            for d in held {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            let start_all = btn_ghost(theme, "Start all")
                .id("dl-start-all")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tor_svc(cx).start_held_downloads();
                }));
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(
                        theme,
                        &format!("On hold ({count})"),
                        Some(start_all.into_any_element()),
                    ))
                    .child(list),
            );
        }
        if !active.is_empty() {
            let mut list = list_card(theme);
            for d in active {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(
                        theme,
                        &format!("Sending to {}", client_short(client)),
                        Some(
                            caption(
                                theme,
                                if offline {
                                    "Offline"
                                } else {
                                    "Failed downloads are retried with increasing delays."
                                },
                            )
                            .into_any_element(),
                        ),
                    ))
                    .child(list),
            );
        }
        out = out.children(transfers);
        if !done.is_empty() {
            let mut list = list_card(theme);
            for d in done {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            let remove = btn_ghost(theme, "Remove finished")
                .id("dl-remove-finished")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let svc = this.tor_svc(cx);
                    for id in &finished {
                        svc.remove_download(*id);
                    }
                }));
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(
                        theme,
                        "Finished",
                        Some(remove.into_any_element()),
                    ))
                    .child(list),
            );
        }
        out
    }

    /// "Waiting for a better release" (8.11.2): the best release so far of each episode, with
    /// Download now and Skip. `None` when nothing waits.
    fn waiting_section(&mut self, theme: &Theme, now: i64, cx: &mut Context<Self>) -> Option<Div> {
        let (waiting, lookup) = self
            .state
            .update(cx, |s, _| (s.torrent.waiting.clone(), s.torrent_lookup()));
        if waiting.is_empty() {
            return None;
        }
        // Until the anime views are read the releases' own titles show.
        let lookup = lookup.unwrap_or_default();
        let mut list = list_card(theme);
        for w in waiting {
            let id = w.id;
            let eid = |what: &str| ElementId::from(SharedString::from(format!("wait-{what}-{id}")));
            let title = seiton_torrent::automatic::episode_title(&w.item, lookup.as_ref());
            let mut details = vec![format!("Best so far: {}", w.item.item.title)];
            if let Some(n) = w.item.item.seeders {
                details.push(format!("{n} seeders"));
            }
            let actions = div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_XS))
                .flex_none()
                .child(
                    btn_ghost(theme, "Download now")
                        .id(eid("now"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).download_waiting_now(id);
                            this.flash_held(1, cx);
                        })),
                )
                .child(
                    btn_ghost(theme, "Skip")
                        .id(eid("skip"))
                        .tooltip(text_tooltip(
                            "Don't download this episode; it is archived as skipped",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).skip_waiting(id);
                        })),
                );
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_MD))
                    .px(px(layout::SPACE_LG))
                    .py(px(layout::SPACE_MD))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(div().truncate().child(SharedString::from(title)))
                            .child(caption(theme, details.join(" · ")).truncate()),
                    )
                    .child(actions)
                    .child(state_pill(
                        theme,
                        format!("Until {}", clock_time(w.due_at, now)),
                        Some(theme.accent),
                    )),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_head(
                    theme,
                    "Waiting for a better release",
                    Some(
                        caption(
                            theme,
                            "When the time is up, the best release your filters prefer downloads.",
                        )
                        .into_any_element(),
                    ),
                ))
                .child(list),
        )
    }

    /// Poll the client's transfers every 5 s while the Downloads tab is visible (15.4).
    fn poll_transfers(&mut self, cx: &mut Context<Self>) {
        if self.ui.transfers_polling {
            return;
        }
        self.ui.transfers_polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(task) = this.update(cx, |this, cx| {
                    let svc = this.tor_svc(cx);
                    gpui_tokio::Tokio::spawn(cx, async move { svc.transfers().await })
                }) else {
                    return;
                };
                let r = task.await;
                let visible = this.update(cx, |this, cx| {
                    this.state.update(cx, |s, _| {
                        s.torrent.transfers = match r {
                            Ok(Ok(Some(list))) => Some(Ok(list)),
                            Ok(Ok(None)) => None,
                            Ok(Err(e)) => Some(Err(e)),
                            Err(e) => Some(Err(e.to_string())),
                        };
                    });
                    cx.notify();
                    let visible = this.ui.tab == TorTab::Downloads
                        && this.state.read(cx).page() == Page::Torrents;
                    if !visible {
                        this.ui.transfers_polling = false;
                    }
                    visible
                });
                if !matches!(visible, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
    }

    /// "Transfers": what the API client is doing (15.4).
    fn transfers_section(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let (client, transfers) = {
            let t = &self.state.read(cx).torrent;
            (t.settings.download.client, t.transfers.clone())
        };
        if client == seiton_torrent::ClientKind::External {
            return None;
        }
        self.poll_transfers(cx);
        let mut list = list_card(theme);
        match transfers {
            None => {
                list = list.child(
                    div()
                        .p(px(12.0))
                        .child(caption(theme, SharedString::new_static("Loading..."))),
                )
            }
            Some(Err(e)) => list = list.child(div().p(px(12.0)).child(notice_chip(theme, true, e))),
            Some(Ok(v)) if v.is_empty() => {
                list = list.child(div().p(px(12.0)).child(caption(
                    theme,
                    SharedString::new_static("The client has no torrents."),
                )))
            }
            Some(Ok(v)) => {
                use seiton_torrent::clients::TorrentStatus;
                for (i, t) in v.into_iter().enumerate() {
                    let paused = matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped);
                    let status = match t.status {
                        TorrentStatus::Downloading => {
                            state_pill(theme, "Downloading", Some(theme.accent))
                        }
                        TorrentStatus::Seeding => state_pill(theme, "Seeding", Some(theme.success)),
                        TorrentStatus::Paused => state_pill(theme, "Paused", None),
                        TorrentStatus::Stopped => state_pill(theme, "Stopped", None),
                        TorrentStatus::Other => state_pill(theme, "Other", None),
                    };
                    let progress = t.progress.clamp(0.0, 1.0) as f32;
                    let bar_color = match t.status {
                        TorrentStatus::Seeding => theme.success,
                        TorrentStatus::Downloading => theme.accent,
                        _ => theme.text_faint,
                    };
                    let speed = |b: u64| format!("{}/s", seiton_torrent::util::format_size(b));
                    let mut details = vec![
                        format!("{:.1}%", t.progress * 100.0),
                        seiton_torrent::util::format_size(t.size),
                        format!("↓ {}", speed(t.download_speed)),
                        format!("↑ {}", speed(t.upload_speed)),
                        format!("{} seeds", t.seeds),
                    ];
                    if t.eta > 0 && t.eta < 8_640_000 {
                        details.push(format!("ETA {}", countdown(t.eta)));
                    }
                    let (h1, h2) = (t.hash.clone(), t.hash.clone());
                    let folder = std::path::Path::new(&t.content_path)
                        .parent()
                        .map(std::path::Path::to_path_buf)
                        .filter(|p| p.is_dir());
                    let eid = |w: &str| ElementId::from(SharedString::from(format!("tr-{w}-{i}")));
                    list =
                        list.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .border_b_1()
                                .border_color(hairline(0.05))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(div().truncate().child(SharedString::from(t.name)))
                                        .child(caption(theme, details.join(" · ")).truncate())
                                        .child(
                                            div()
                                                .mt(px(4.0))
                                                .h(px(4.0))
                                                .w_full()
                                                .max_w(px(520.0))
                                                .rounded_full()
                                                .bg(ink(0.1))
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(gpui::relative(progress))
                                                        .rounded_full()
                                                        .bg(bar_color),
                                                ),
                                        ),
                                )
                                .child(
                                    btn_ghost(theme, if paused { "Resume" } else { "Pause" })
                                        .id(eid("toggle"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let action = if paused {
                                                TransferAction::Resume
                                            } else {
                                                TransferAction::Pause
                                            };
                                            this.transfer_action(h1.clone(), action, cx);
                                        })),
                                )
                                .child(btn_ghost(theme, "Remove").id(eid("rm")).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.ui.confirm =
                                            Some(TorConfirm::RemoveTransfer(h2.clone()));
                                        cx.notify();
                                    }),
                                ))
                                .children(folder.map(|f| {
                                    btn_ghost(theme, "Open folder").id(eid("open")).on_click(
                                        cx.listener(move |_, _, _, _| {
                                            let _ = seiton_platform::shell::open_path(&f);
                                        }),
                                    )
                                }))
                                .child(status),
                        );
                }
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_head(
                    theme,
                    &format!("In {}", client_short(client)),
                    None,
                ))
                .child(list),
        )
    }

    fn transfer_action(&mut self, hash: String, action: TransferAction, cx: &mut Context<Self>) {
        let svc = self.tor_svc(cx);
        let task =
            gpui_tokio::Tokio::spawn(cx, async move { svc.transfer_action(hash, action).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let err = match r {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(e),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = err {
                    this.state.update(cx, |s, _| s.flash(e, true));
                }
                // Refresh at the next poll; mark the list stale now.
                cx.notify();
            });
        })
        .detach();
    }

    // ---- archive (16) --------------------------------------------------------------------

    fn archive_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let filter = read_input(&self.ui.archive_filter, cx).to_lowercase();
        let reason = self.ui.archive_reason;
        // Shared with the cache; each row's lowercase title, day and time are ready (#253).
        let archive = self.state.read(cx).torrent.archive.clone();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let now = AppState::now();
        let today = seiton_torrent::util::format_local(now, offset);
        let yesterday = seiton_torrent::util::format_local(now - 86_400, offset);
        let total = archive.len();
        let shown = archive
            .iter()
            .filter(|row| filter.is_empty() || row.title_lower.contains(&filter))
            .filter(|row| match reason {
                None => true,
                Some("discarded") => {
                    row.entry.reason == "discarded" || row.entry.reason == "discard_all"
                }
                Some(r) => row.entry.reason == r,
            })
            .take(500);
        let mut list = list_card(theme);
        let mut last_day = String::new();
        let mut none_shown = true;
        for row in shown {
            none_shown = false;
            let e = &row.entry;
            let id = e.id;
            // Rows are grouped by the day.
            let (day, time) = row.day_time(offset);
            let day = day.as_ref();
            if day != last_day {
                last_day = day.to_string();
                let label = if today.starts_with(day) {
                    "Today".to_string()
                } else if yesterday.starts_with(day) {
                    "Yesterday".to_string()
                } else {
                    day.to_string()
                };
                list = list.child(
                    div()
                        .px(px(16.0))
                        .pt(px(14.0))
                        .pb(px(6.0))
                        .text_size(ui_size(layout::TEXT_TINY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .child(SharedString::from(seiton_ui::menu::tracked_upper(&label))),
                );
            }
            let (label, color) = archive_reason_label(theme, &e.reason);
            list = list.child(
                div()
                    .group("arch-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(e.title.clone())),
                    )
                    .child(
                        div()
                            .opacity(0.0)
                            .group_hover("arch-row", |s| s.opacity(1.0))
                            .child(
                                icon_button(theme, Icon::Trash, true)
                                    .id(ElementId::from(SharedString::from(format!(
                                        "arch-rm-{id}"
                                    ))))
                                    .tooltip(text_tooltip(
                                        "Remove from the archive; it may show up in the feed again",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tor_svc(cx).archive_remove(&[id]);
                                    })),
                            ),
                    )
                    .child(state_pill(theme, label, color))
                    .child(
                        caption(theme, SharedString::from(time.to_string()))
                            .w(px(44.0))
                            .flex_none()
                            .flex()
                            .justify_end(),
                    ),
            );
        }
        let reasons: [(Option<&'static str>, &'static str); 4] = [
            (None, "All"),
            (Some("downloaded"), "Downloaded"),
            (Some("discarded"), "Skipped"),
            (Some("rule"), "Auto-downloaded"),
        ];
        let mut seg = div()
            .flex()
            .flex_row()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(layout::CONTROL_RADIUS + 2.0))
            .bg(ink(0.06));
        for (i, (r, l)) in reasons.into_iter().enumerate() {
            let on = r == reason;
            seg = seg.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("arch-r-{i}"))))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(layout::CONTROL_RADIUS))
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(if on { theme.text } else { theme.text_muted })
                    .when(on, |el| el.bg(theme.surface_card))
                    .child(SharedString::new_static(l))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui.archive_reason = r;
                        cx.notify();
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(260.0))
                            .child(search_field(theme, &self.ui.archive_filter)),
                    )
                    .child(seg)
                    .child(div().flex_1())
                    .child(
                        btn_ghost(theme, "Refresh")
                            .id("arch-refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, _| {
                                    s.torrent.archive =
                                        crate::torrents::archive_rows(s.services.torrents.archive())
                                });
                                cx.notify();
                            })),
                    )
                    .when(total > 0, |el| {
                        el.child(
                            btn_ghost(theme, "Clear all...")
                                .id("arch-clear")
                                .text_color(theme.danger)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.confirm = Some(TorConfirm::ClearArchive);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(if none_shown {
                empty_state(
                    theme,
                    Icon::History,
                    if total == 0 {
                        "The archive is empty"
                    } else {
                        "Nothing matches"
                    },
                    "",
                )
            } else {
                list
            })
            .child(caption(
                theme,
                format!("{total} handled torrents. Archived torrents stay discarded in the feed."),
            ))
    }

    // ---- overlays ------------------------------------------------------------------------

    /// Menus and dialogs of the torrent pages, plus the "Find torrents" drawer.
    pub(crate) fn render_torrent_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut out: Vec<AnyElement> = Vec::new();
        out.extend(self.render_feed_menu(cx));
        out.extend(self.render_feed_column_menu(cx));
        out.extend(self.render_explain(window, cx));
        out.extend(self.render_filter_editor(window, cx));
        out.extend(self.render_prefs_dialog(window, cx));
        out.extend(self.render_find_drawer(window, cx));
        out.extend(self.render_tor_confirm(window, cx));
        if out.is_empty() {
            None
        } else {
            Some(div().children(out).into_any_element())
        }
    }

    fn render_explain(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Explain {
            title,
            trace,
            verdict,
            media_id,
            group,
            resolution,
            ..
        } = self.ui.explain.clone()?;
        let theme = Theme::of(cx).clone();
        let (heading, answer) = explain_text(verdict.as_ref(), AppState::now());
        let mut rows = div().flex().flex_col().gap(px(4.0));
        let (note, trace) = match trace {
            Trace::Loading => (Some("Checking the filters..."), Vec::new()),
            Trace::Failed => (Some("Could not check the filters."), Vec::new()),
            Trace::Ready(t) if t.is_empty() => (Some("No filter matched this item."), t),
            Trace::Ready(t) => (None, t),
        };
        rows = rows.children(note.map(|n| dialog_body(&theme, n)));
        for t in trace {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(hairline(0.06))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(if t.matched {
                                badge_success(&theme, "matched")
                            } else {
                                badge(&theme, "no match")
                            })
                            .child(SharedString::from(t.filter_name.clone()))
                            .child(div().flex_1())
                            .child(caption(&theme, format!("{:?}", t.resulting_state))),
                    )
                    .when(!t.note.is_empty(), |el| {
                        el.child(caption(&theme, t.note.clone()))
                    }),
            );
        }
        let card = dialog_card(&theme)
            .w(px(560.0))
            .id("tor-explain")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.ui.explain = None;
                cx.notify();
            }))
            .child(dialog_title(&theme, heading))
            .child(caption(&theme, title))
            .child(dialog_body(&theme, answer))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Filters, top to bottom"),
            )
            .child(
                div()
                    .id("tor-explain-scroll")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .child(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(layout::SPACE_SM))
                    .when_some(media_id, |el, id| {
                        el.child(
                            btn_ghost(&theme, "Torrent preferences...")
                                .id("tor-explain-prefs")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ui.explain = None;
                                    let seed = super::torrent_prefs::PrefsSeed {
                                        group: group.clone(),
                                        resolution: resolution.clone(),
                                        always: false,
                                    };
                                    this.open_torrent_prefs(id, Some(seed), window, cx);
                                })),
                        )
                    })
                    .child(
                        btn_primary(&theme, "Close")
                            .id("tor-explain-close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ui.explain = None;
                                cx.notify();
                            })),
                    ),
            );
        Some(modal(
            "tor-explain-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }

    fn render_tor_confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let confirm = self.ui.confirm.clone()?;
        let theme = Theme::of(cx).clone();
        let (title, body, action) = match &confirm {
            TorConfirm::ClearArchive => (
                "Clear the torrent archive?",
                "Downloaded and discarded torrents may show up again in the feed.",
                "Clear",
            ),
            TorConfirm::ResetFilters => (
                "Reset Torrent Filters",
                "Are you sure you want to reset the filters? All custom filters will be lost.",
                "Reset",
            ),
            TorConfirm::RemoveTransfer(_) => (
                "Remove this torrent from the client?",
                "Downloaded files are kept.",
                "Remove",
            ),
        };
        let card =
            dialog_card(&theme)
                .id("tor-confirm")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.ui.confirm = None;
                    cx.notify();
                }))
                .child(dialog_title(&theme, title))
                .child(dialog_body(&theme, body))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            btn_ghost(&theme, "Cancel")
                                .id("tor-confirm-cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.confirm = None;
                                    cx.notify();
                                })),
                        )
                        .child(btn_danger(&theme, action).id("tor-confirm-ok").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.ui.confirm = None;
                                let svc = this.tor_svc(cx);
                                match confirm.clone() {
                                    TorConfirm::ClearArchive => svc.archive_clear(),
                                    TorConfirm::ResetFilters => {
                                        this.tor_filters_save(
                                            seiton_torrent::filter::default_filters(),
                                            cx,
                                        );
                                    }
                                    TorConfirm::RemoveTransfer(hash) => {
                                        this.transfer_action(hash, TransferAction::Remove, cx);
                                    }
                                }
                                cx.notify();
                            }),
                        )),
                );
        Some(modal(
            "tor-confirm-modal",
            window.viewport_size(),
            div().child(card),
        ))
    }
}

/// A text input with a label (dialog forms).
pub(crate) fn input_field(theme: &Theme, label: &str, e: &Entity<InputState>) -> Div {
    labeled(theme, label, text_input(theme, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_tables_drop_columns_before_the_title() {
        let all = || -> Vec<(Col, f32)> {
            [
                Col::Episode,
                Col::Group,
                Col::Size,
                Col::Video,
                Col::Seeders,
                Col::Date,
            ]
            .map(|c| (c, c.default_width()))
            .to_vec()
        };
        // Wide: everything stays.
        assert_eq!(fit_feed_columns(all(), 1000.0).len(), 6);
        // The narrowest window: release date and video go, what picks a release stays.
        let kept: Vec<Col> = fit_feed_columns(all(), 776.0).iter().map(|c| c.0).collect();
        assert!(!kept.contains(&Col::Date) && !kept.contains(&Col::Video));
        assert!(kept.contains(&Col::Group) && kept.contains(&Col::Seeders));
        // Episode is never dropped: it says which release this is.
        let least = fit_feed_columns(all(), 0.0);
        assert_eq!(least.len(), 1);
        assert_eq!(least[0].0, Col::Episode);
    }

    #[test]
    fn release_dates_shrink_with_how_recent_they_are() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 4, 12, 0, 0)
            .unwrap()
            .timestamp();
        let short = |d: &str| short_date(&SharedString::from(d.to_string()), now).to_string();
        assert_eq!(short("2026-11-04 14:42"), "14:42");
        assert_eq!(short("2026-10-31 09:05"), "10-31 09:05");
        assert_eq!(short("2025-12-31 09:05"), "2025-12-31 09:05");
    }

    fn mv(key: &str) -> Option<SelectionMove> {
        selection_move(&gpui::Keystroke::parse(key).unwrap())
    }

    #[test]
    fn navigation_keys_map_to_moves() {
        assert_eq!(mv("up"), Some(SelectionMove::Prev));
        assert_eq!(mv("down"), Some(SelectionMove::Next));
        assert_eq!(mv("pageup"), Some(SelectionMove::PageUp));
        assert_eq!(mv("pagedown"), Some(SelectionMove::PageDown));
        assert_eq!(mv("home"), Some(SelectionMove::First));
        assert_eq!(mv("end"), Some(SelectionMove::Last));
        // Modified arrows and other keys are left to other bindings.
        assert_eq!(mv("shift-down"), None);
        assert_eq!(mv("ctrl-home"), None);
        assert_eq!(mv("alt-up"), None);
        assert_eq!(mv("enter"), None);
        assert_eq!(mv("menu"), None);
    }

    #[test]
    fn page_step_follows_the_viewport() {
        assert_eq!(rows_per_page(600.0, 40.0), 14);
        assert_eq!(rows_per_page(50.0, 40.0), 1);
        // Not measured yet.
        assert_eq!(rows_per_page(600.0, 0.0), 10);
        assert_eq!(rows_per_page(0.0, 40.0), 10);
    }

    #[test]
    fn clock_times_name_the_day_only_when_needed() {
        let now = chrono::Local::now().timestamp();
        let today = clock_time(now, now);
        assert_eq!(today.len(), 5, "{today}");
        assert!(today.contains(':'));
        let in_two_days = clock_time(now + 2 * 86_400, now);
        assert_eq!(in_two_days.len(), 9, "{in_two_days}");
        assert!(clock_time(now - 30 * 86_400, now).len() > 9);
    }

    #[test]
    fn feed_views_round_trip_and_default_to_all() {
        for v in [FeedView::All, FeedView::Download, FeedView::Skipped] {
            assert_eq!(FeedView::parse(v.as_str()), v);
        }
        assert_eq!(FeedView::parse("something old"), FeedView::All);
    }

    #[test]
    fn every_verdict_explains_itself() {
        use seiton_torrent::automatic::Held;
        let verdicts = [
            Verdict::WillDownload,
            Verdict::Selected,
            Verdict::Waiting(0),
            Verdict::Held(Held::Watched),
            Verdict::Held(Held::Duplicate),
            Verdict::Outranked("Ranked lower: Prefer high-resolution files".into()),
            Verdict::Skipped("Dropped".into()),
        ];
        for v in &verdicts {
            let (title, answer) = explain_text(Some(v), 0);
            assert!(title.starts_with("Why"), "{title}");
            assert!(answer.ends_with('.'), "{answer}");
        }
        assert!(explain_text(verdicts.last(), 0).1.contains("Dropped"));
    }

    #[test]
    fn queue_rows_say_what_they_wait_for() {
        use seiton_torrent::ClientKind::{QBittorrent, Transmission};
        use seiton_torrent::download::DownloadRequest;
        let job = |state, last_error: Option<&str>| DownloadRequest {
            state,
            client: QBittorrent,
            last_error: last_error.map(Into::into),
            ..Default::default()
        };
        let wait = |starting| seiton_torrent::ClientWait {
            client: QBittorrent,
            starting,
            jobs: 3,
            can_start: true,
        };
        let pill = |d: &DownloadRequest, offline, w: Option<&seiton_torrent::ClientWait>| {
            download_pill(d.state, queue_wait(d, offline, w), d.client).0
        };
        let queued = job(DownloadState::Queued, None);
        assert_eq!(pill(&queued, false, None), "Queued");
        assert_eq!(pill(&queued, true, None), "Waiting for network");
        assert_eq!(
            pill(&queued, false, Some(&wait(false))),
            "Waiting for qBittorrent"
        );
        assert_eq!(
            pill(&queued, false, Some(&wait(true))),
            "Starting qBittorrent"
        );
        // A real error keeps its retry countdown; another client's wait is not this job's.
        let erred = job(DownloadState::Queued, Some("HTTP 500"));
        assert_eq!(pill(&erred, false, Some(&wait(false))), "Queued");
        let other = seiton_torrent::ClientWait {
            client: Transmission,
            ..wait(false)
        };
        assert_eq!(pill(&queued, false, Some(&other)), "Queued");
        let held = job(DownloadState::Held, None);
        assert_eq!(pill(&held, false, Some(&wait(false))), "On hold");
        assert_eq!(queue_wait(&held, true, None), None);
        assert_eq!(
            download_pill(DownloadState::Failed, None, QBittorrent),
            ("Failed".to_string(), PillTone::Danger)
        );

        assert_eq!(
            client_wait_text(&wait(false)),
            "qBittorrent is not running · 3 downloads wait"
        );
        let one = seiton_torrent::ClientWait {
            jobs: 1,
            ..wait(false)
        };
        assert_eq!(
            client_wait_text(&one),
            "qBittorrent is not running · 1 download waits"
        );
        assert_eq!(client_wait_text(&wait(true)), "Starting qBittorrent...");
    }

    #[test]
    fn held_downloads_say_where_they_went() {
        use crate::torrents::queued_text;
        assert_eq!(queued_text(1, false), "Queued 1 torrent.");
        assert_eq!(queued_text(3, false), "Queued 3 torrents.");
        assert_eq!(
            queued_text(2, true),
            "Added 2 torrents to the queue. Start them in Torrents > Downloads."
        );
        assert_eq!(
            queued_text(1, true),
            "Added 1 torrent to the queue. Start it in Torrents > Downloads."
        );
    }
}
