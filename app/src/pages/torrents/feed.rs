//! Feed tab (TOR-05..06, 9.1-9.6): feed table, marking, grouping, sorting, keyboard
//! navigation and the Feed toolbar.

use std::rc::Rc;

use gpui::{
    AppContext as _, Bounds, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px,
};
use seiton_core::selection::{SelectionMove, move_selection, reveal_offset};
use seiton_store::settings::ColumnState;
use seiton_torrent::automatic::Verdict;
use seiton_torrent::model::SeriesStatus;
use seiton_torrent::{ItemState, TorrentCategory};
use seiton_ui::badge::{badge_accent, notice_chip};
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::{MONO_FONT, ui_size};

use super::widgets::{caption, checkbox, clock_time, read_input, state_pill};
use super::{PageEvent, TorrentsPage};
use crate::pages::{empty_state, quiet_label};
use crate::state::AppState;
use crate::torrent_service::FeedRow;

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
pub(super) enum Col {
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
    pub(super) const OPTIONAL: [Col; 10] = [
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
    pub(super) fn id(self) -> &'static str {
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
    pub(super) fn menu_label(self) -> &'static str {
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
    pub(super) fn default_visible(self) -> bool {
        !matches!(
            self,
            Col::Description | Col::Filename | Col::Leechers | Col::Downloads
        )
    }
}

/// Visible feed columns with their widths, from `session.json` (9.3).
pub(super) fn feed_columns(s: &AppState) -> Vec<(Col, f32)> {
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
pub(super) fn update_column(s: &mut AppState, c: Col, f: impl FnOnce(&mut ColumnState)) {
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

fn group_index(c: TorrentCategory) -> usize {
    match c {
        TorrentCategory::Anime => 0,
        TorrentCategory::Batch => 1,
        TorrentCategory::Other => 2,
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

    pub(super) fn feed_tab(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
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
                        crate::pages::settings::TorrentTab::Clients,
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
                    crate::pages::settings::TorrentTab::Automatic,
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
    fn feed_views_round_trip_and_default_to_all() {
        for v in [FeedView::All, FeedView::Download, FeedView::Skipped] {
            assert_eq!(FeedView::parse(v.as_str()), v);
        }
        assert_eq!(FeedView::parse("something old"), FeedView::All);
    }
}
