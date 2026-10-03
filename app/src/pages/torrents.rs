//! Torrents page (TOR-05..07, TOR-14 queue UI): the feed table with marking, grouping,
//! sorting and the row context menu (9.1-9.6), the persistent download queue (14.7), the
//! archive (16) and the auto-downloader tab (13.9, `autodl.rs`). Also hosts the shared
//! widgets of the torrent pages and every torrent overlay (menus and dialogs).

use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, ElementId, Entity,
    FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::AnimeId;
use seiton_store::settings::ColumnState;
use seiton_torrent::download::DownloadState;
use seiton_torrent::model::{FilterTrace, SeriesStatus};
use seiton_torrent::service::TransferAction;
use seiton_torrent::{ItemState, TorrentCategory};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::frost::frosted;
use seiton_ui::i18n::tr;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::{search_field, text_input};
use seiton_ui::menu::{menu_row, menu_separator, popover_card, select_row, select_trigger};
use seiton_ui::tabs::{tab, tab_bar};
use seiton_ui::theme::{Theme, hairline, ink, layout, wash};
use seiton_ui::typography::ui_size;

use super::{empty_state, text_field};
use crate::nav::Page;
use crate::shell::Shell;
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
        .rounded(px(4.0))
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

/// "3 min ago" style relative time.
pub(crate) fn ago(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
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

pub(crate) fn read_input(e: &Entity<InputState>, cx: &gpui::App) -> String {
    e.read(cx).value().trim().to_string()
}

pub(crate) fn set_input(
    e: &Entity<InputState>,
    v: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let v: SharedString = v.into();
    e.update(cx, |i, cx| i.set_value(v, window, cx));
}

/// Like `seiton_ui::menu::float`, but above modal dialogs (selects inside the torrent
/// dialogs).
fn float_top(id: impl Into<ElementId>, card: Div, offset_y: f32) -> AnyElement {
    deferred(
        anchored()
            .anchor(gpui::Anchor::TopLeft)
            .offset(gpui::point(px(0.0), px(offset_y)))
            .snap_to_window_with_margin(px(8.0))
            .child(seiton_ui::motion::menu_in(
                id,
                div().child(frosted(layout::CARD_RADIUS, card)),
            )),
    )
    .priority(3)
    .into_any_element()
}

type PickFn<T> = std::rc::Rc<dyn Fn(&mut Shell, T, &mut Window, &mut Context<Shell>)>;

#[allow(clippy::too_many_arguments)]
/// A select trigger with its popover. `key` identifies the popover in
/// `TorrentsUi::open`; picking an option calls `on_pick`.
pub(crate) fn select_box<T: Clone + PartialEq + 'static>(
    theme: &Theme,
    open_key: Option<&str>,
    key: impl Into<SharedString>,
    width: f32,
    current: &T,
    options: Vec<(T, SharedString)>,
    on_pick: impl Fn(&mut Shell, T, &mut Window, &mut Context<Shell>) + 'static,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let key: SharedString = key.into();
    let open = open_key == Some(key.as_ref());
    let label = options
        .iter()
        .find(|(v, _)| v == current)
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| "Select...".into());
    let on_pick: PickFn<T> = std::rc::Rc::new(on_pick);
    let k2 = key.clone();
    let mut el = div().relative().w(px(width)).child(
        select_trigger(theme, label, open)
            .id(ElementId::from(SharedString::from(format!("sel-{key}"))))
            .on_click(cx.listener(move |this, _, _, cx| {
                let t = &mut this.pages.torrents;
                // The mouse down that closed the popover must not reopen it.
                let just_closed = t.closed.as_ref().is_some_and(|(k, at)| {
                    k.as_str() == k2.as_ref() && at.elapsed() < Duration::from_millis(400)
                });
                t.open = if t.open.as_deref() == Some(k2.as_ref()) || just_closed {
                    None
                } else {
                    Some(k2.to_string())
                };
                t.closed = None;
                cx.notify();
            })),
    );
    if open {
        let card = popover_card(theme)
            .id(ElementId::from(SharedString::from(format!("selm-{key}"))))
            .w(px(width.max(160.0)))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                let t = &mut this.pages.torrents;
                if let Some(k) = t.open.take() {
                    t.closed = Some((k, std::time::Instant::now()));
                }
                cx.notify();
            }))
            .children(options.into_iter().enumerate().map(|(i, (v, l))| {
                let f = on_pick.clone();
                let selected = &v == current;
                select_row(theme, l, selected)
                    .id(ElementId::from(SharedString::from(format!(
                        "selo-{key}-{i}"
                    ))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pages.torrents.open = None;
                        f(this, v.clone(), window, cx);
                        cx.notify();
                    }))
            }));
        el = el.child(float_top(
            SharedString::from(format!("self-{key}")),
            div().child(card),
            34.0,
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
    AutoDownloader,
    Archive,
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
            Col::Episode => "Episode",
            Col::Group => "Group",
            Col::Size => "Size",
            Col::Video => "Video",
            Col::Seeders => "S",
            Col::Leechers => "L",
            Col::Downloads => "D",
            Col::Description => "Description",
            Col::Filename => "Filename",
            Col::Date => "Release date",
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
            Col::Episode => 64.0,
            Col::Group => 120.0,
            Col::Size => 76.0,
            Col::Video => 130.0,
            Col::Seeders | Col::Leechers => 40.0,
            Col::Downloads => 50.0,
            Col::Description | Col::Filename => 200.0,
            Col::Date | Col::Title => 130.0,
        }
    }

    /// Description and Filename start hidden: the table would not fit next to the sidebar.
    fn default_visible(self) -> bool {
        !matches!(self, Col::Description | Col::Filename)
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
    RemoveFinishedRules,
    DeleteRule(i64),
    DeleteProfile(i64),
    /// Remove a transfer from the API client (files are kept).
    RemoveTransfer(String),
}

pub struct TorrentsUi {
    pub tab: TorTab,
    /// Open select popover.
    pub open: Option<String>,
    /// Popover closed by a click outside, and when.
    closed: Option<(String, std::time::Instant)>,
    pub selected: Option<String>,
    last_checked: Option<String>,
    collapsed: [bool; 3],
    sort: Option<(Col, bool)>,
    menu: Option<(String, Point<Pixels>)>,
    /// Header context menu (column show/hide).
    col_menu: Option<Point<Pixels>>,
    /// Keyboard focus of the feed table (Enter, Shift+F10).
    focus: FocusHandle,
    transfers_polling: bool,
    explain: Option<(String, Vec<FilterTrace>)>,
    pub confirm: Option<TorConfirm>,
    ticking: bool,
    archive_filter: Entity<InputState>,
    pub filters: super::torrents_filters::FilterUi,
    pub autodl: super::autodl::AutoDlUi,
    pub find: Option<super::torrent_find::FindDrawer>,
    pub settings: super::settings_torrents::TorSettingsForm,
}

impl TorrentsUi {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        Self {
            tab: TorTab::Feed,
            open: None,
            closed: None,
            selected: None,
            last_checked: None,
            collapsed: [false; 3],
            sort: None,
            menu: None,
            col_menu: None,
            focus: cx.focus_handle(),
            transfers_polling: false,
            explain: None,
            confirm: None,
            ticking: false,
            archive_filter: text_field(window, cx, "Filter the archive"),
            filters: Default::default(),
            autodl: super::autodl::AutoDlUi::new(window, cx),
            find: None,
            settings: super::settings_torrents::TorSettingsForm::new(window, cx),
        }
    }
}

fn group_index(c: TorrentCategory) -> usize {
    match c {
        TorrentCategory::Anime => 0,
        TorrentCategory::Batch => 1,
        TorrentCategory::Other => 2,
    }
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

fn airing_dot(theme: &Theme, s: SeriesStatus) -> Div {
    let color = match s {
        SeriesStatus::Airing => theme.success,
        SeriesStatus::FinishedAiring => theme.accent,
        SeriesStatus::NotYetAired => theme.warning,
        SeriesStatus::Unknown => ink(0.2),
    };
    div().size(px(7.0)).flex_none().rounded_full().bg(color)
}

impl Shell {
    pub(crate) fn torrents_page_opened(&mut self, cx: &mut Context<Self>) {
        self.pages.torrents.menu = None;
        self.pages.torrents.col_menu = None;
        self.state.update(cx, |s, _| s.refresh_torrents());
    }

    fn tor_svc(&self, cx: &gpui::App) -> seiton_torrent::TorrentService {
        self.state.read(cx).services.torrents.clone()
    }

    /// Re-render every second while the countdown is visible.
    fn tick_countdown(&mut self, cx: &mut Context<Self>) {
        if self.pages.torrents.ticking {
            return;
        }
        self.pages.torrents.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                this.pages.torrents.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn torrents_body(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = self.pages.torrents.tab;
        let (pending, queue) = {
            let t = &self.state.read(cx).torrent;
            (t.pending_downloads(), t.items.len())
        };
        let tabs = tab_bar()
            .child(
                tab(theme, "Feed", current == TorTab::Feed)
                    .id("tor-tab-feed")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.torrents.tab = TorTab::Feed;
                        cx.notify();
                    })),
            )
            .child(
                tab(
                    theme,
                    if pending > 0 {
                        format!("Downloads ({pending})")
                    } else {
                        "Downloads".into()
                    },
                    current == TorTab::Downloads,
                )
                .id("tor-tab-downloads")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.torrents.tab = TorTab::Downloads;
                    cx.notify();
                })),
            )
            .child(
                tab(
                    theme,
                    if queue > 0 {
                        format!("Auto-downloader ({queue})")
                    } else {
                        "Auto-downloader".into()
                    },
                    current == TorTab::AutoDownloader,
                )
                .id("tor-tab-autodl")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.torrents.tab = TorTab::AutoDownloader;
                    cx.notify();
                })),
            )
            .child(
                tab(theme, "Archive", current == TorTab::Archive)
                    .id("tor-tab-archive")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pages.torrents.tab = TorTab::Archive;
                        cx.notify();
                    })),
            );
        let body: AnyElement = match current {
            TorTab::Feed => self.feed_tab(theme, cx).into_any_element(),
            TorTab::Downloads => self.downloads_tab(theme, cx).into_any_element(),
            TorTab::AutoDownloader => self.autodl_tab(theme, window, cx).into_any_element(),
            TorTab::Archive => self.archive_tab(theme, cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(tabs)
            .child(body)
    }

    // ---- feed ----------------------------------------------------------------------------

    fn feed_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let svc = self.tor_svc(cx);
        let now = AppState::now();
        let (feed, rows, status, checking, new_results, settings, sources, offline, show_hidden) = {
            let s = self.state.read(cx);
            let t = &s.torrent;
            (
                t.feed.clone(),
                t.rows.clone(),
                t.status.clone(),
                t.checking,
                t.new_results,
                t.settings.clone(),
                t.sources.clone(),
                s.connectivity == seiton_sync::Connectivity::Offline,
                s.session.torrents.show_hidden,
            )
        };
        let hidden = rows
            .iter()
            .filter(|r| r.state == ItemState::DiscardedHidden)
            .count();
        let rows: Vec<FeedRow> = rows
            .into_iter()
            .filter(|r| show_hidden || r.state != ItemState::DiscardedHidden)
            .collect();
        let next = svc.next_check_at();
        if next.is_some() {
            self.tick_countdown(cx);
        }
        self.probe_client(cx);
        let check_label = match next {
            Some(at) => format!("Check new torrents [{}]", countdown(at - now)),
            None => "Check new torrents".into(),
        };
        let marked = rows
            .iter()
            .filter(|r| r.state == ItemState::Selected)
            .count();

        // Toolbar (9.1).
        let check = btn_primary(theme, check_label)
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
                this.pages.torrents.selected = None;
                this.state.update(cx, |s, _| s.torrent.new_results = false);
                this.clear_search_box(window, cx);
                cx.notify();
            }));
        let download = btn_ghost(
            theme,
            if marked > 0 {
                format!("Download marked torrents ({marked})")
            } else {
                "Download marked torrents".into()
            },
        )
        .id("tor-download-marked")
        .on_click(cx.listener(|this, _, _, cx| {
            this.tor_svc(cx).download_marked();
            cx.notify();
        }));
        let discard = btn_ghost(theme, "Discard marked")
            .id("tor-discard-marked")
            .when(checking, |el| el.opacity(0.4))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !checking {
                    this.tor_svc(cx).discard_marked();
                }
                cx.notify();
            }));
        let source_options: Vec<(String, SharedString)> = sources
            .iter()
            .filter(|s| s.enabled)
            .map(|s| (s.id.clone(), s.name.clone().into()))
            .collect();
        let source = select_box(
            theme,
            self.pages.torrents.open.as_deref(),
            "tor-source",
            180.0,
            &settings.discovery.source_id,
            source_options,
            |this, id, _, cx| {
                this.state.update(cx, |s, _| {
                    s.update_torrent_settings(|t| t.discovery.source_id = id);
                    s.services.torrents.check_now();
                });
            },
            cx,
        );
        let settings_btn = btn_ghost(theme, "Settings")
            .id("tor-settings")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state
                    .update(cx, |s, cx| s.navigate(Page::Settings, cx));
            }));
        let downloads_btn = self.downloads_popover_button(theme, cx);
        let toolbar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(check)
            .child(download)
            .child(discard)
            .child(div().flex_1())
            .child(downloads_btn)
            .child(source)
            .child(settings_btn);

        // Header chips: source, age, errors, search, offline (9.1, 9.6).
        let source_name = sources
            .iter()
            .find(|s| s.id == feed.source_id)
            .map_or_else(|| feed.source_id.clone(), |s| s.name.clone());
        let mut chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted);
        if let Some(at) = feed.fetched_at {
            let age = ago(now - at);
            chips = chips.child(SharedString::from(if feed.from_cache {
                format!("{source_name} · cached, checked {age}")
            } else {
                format!("{source_name} · checked {age}")
            }));
        } else if !source_name.is_empty() {
            chips = chips.child(SharedString::from(format!(
                "{source_name} · not checked yet"
            )));
        }
        if let Some(q) = &feed.query {
            chips = chips.child(
                div()
                    .id("tor-search-chip")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.accent_wash)
                    .text_color(theme.text)
                    .cursor_pointer()
                    .child(SharedString::from(format!("Results for \"{q}\"")))
                    .child(icon(Icon::Close).size(px(12.0)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tor_svc(cx).clear_search();
                        this.clear_search_box(window, cx);
                        cx.notify();
                    })),
            );
        }
        if new_results && feed.query.is_some() {
            chips = chips.child(
                badge_accent(theme, "New results available")
                    .id("tor-new-results")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tor_svc(cx).clear_search();
                        this.state.update(cx, |s, _| s.torrent.new_results = false);
                        cx.notify();
                    })),
            );
        }
        if let Some(e) = &feed.error {
            chips = chips.child(notice_chip(theme, true, e.clone()));
        }
        if offline {
            chips = chips.child(notice_chip(
                theme,
                false,
                "Offline: showing the last downloaded feed.",
            ));
        }

        let table = if rows.is_empty() {
            empty_state(
                theme,
                Icon::Cloud,
                if checking {
                    "Checking new torrents..."
                } else {
                    "No torrents"
                },
                "Check the feed, or search for a title with the search box.",
            )
            .into_any_element()
        } else {
            // While a check runs the list is dimmed and ignores the mouse (9.1).
            div()
                .relative()
                .child(self.feed_table(theme, &rows, cx))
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

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(toolbar)
            .child(chips)
            .child(table)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .children(status.map(|s| caption(theme, s)))
                    .child(div().flex_1())
                    .children(hidden_link),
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
        let (pending, client, status, downloads) = {
            let t = &self.state.read(cx).torrent;
            (
                t.pending_downloads(),
                t.settings.download.client,
                t.client_status.clone(),
                t.downloads.clone(),
            )
        };
        let open = self.pages.torrents.open.as_deref() == Some(KEY);
        let (dot, tip) = match (client, &status) {
            (seiton_torrent::ClientKind::External, _) => (
                ink(0.25),
                "Torrents open in the default or a custom application.".to_string(),
            ),
            (_, Some((true, v, _))) => (
                theme.success,
                format!("{}: connected ({v})", client.label()),
            ),
            (_, Some((false, e, _))) => (theme.danger, format!("{}: {e}", client.label())),
            (_, None) => (ink(0.25), format!("{}: checking...", client.label())),
        };
        let button = btn_ghost(theme, "")
            .id("tor-dl-btn")
            .tooltip(text_tooltip(tip))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(7.0)).rounded_full().bg(dot))
                    .child(if pending > 0 {
                        SharedString::from(format!("{} ({pending})", tr("Downloads")))
                    } else {
                        tr("Downloads")
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let t = &mut this.pages.torrents;
                let just_closed = t.closed.as_ref().is_some_and(|(k, at)| {
                    k.as_str() == KEY && at.elapsed() < Duration::from_millis(400)
                });
                t.open = if t.open.as_deref() == Some(KEY) || just_closed {
                    None
                } else {
                    Some(KEY.to_string())
                };
                t.closed = None;
                cx.notify();
            }));
        let mut el = div().relative().child(button);
        if open {
            let now = AppState::now();
            let mut list = div().flex().flex_col();
            if downloads.is_empty() {
                list = list.child(div().p(px(10.0)).child(caption(theme, tr("No downloads"))));
            }
            for d in downloads.into_iter().take(8) {
                list = list.child(self.download_row(theme, d, now, "pop", true, cx));
            }
            let card = popover_card(theme)
                .id("tor-dl-pop-card")
                .w(px(460.0))
                .max_h(px(420.0))
                .overflow_y_scroll()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    let t = &mut this.pages.torrents;
                    if let Some(k) = t.open.take() {
                        t.closed = Some((k, std::time::Instant::now()));
                    }
                    cx.notify();
                }))
                .child(list)
                .child(
                    div().flex().flex_row().justify_end().p(px(6.0)).child(
                        btn_ghost(theme, tr("Show all downloads"))
                            .id("tor-dl-pop-all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pages.torrents.open = None;
                                this.pages.torrents.tab = TorTab::Downloads;
                                cx.notify();
                            })),
                    ),
                );
            el = el.child(float_top("tor-dl-pop-float", div().child(card), 34.0));
        }
        el.into_any_element()
    }

    fn feed_table(
        &mut self,
        theme: &Theme,
        rows: &[FeedRow],
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let ui = &self.pages.torrents;
        let sort = ui.sort;
        let selected = ui.selected.clone();
        let collapsed = ui.collapsed;
        let focus = ui.focus.clone();
        let columns = feed_columns(self.state.read(cx));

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
                .cursor_pointer()
                .truncate()
                .hover(|s| s.text_color(theme.text))
                .child(SharedString::from(format!("{}{caret}", col.label())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = &mut this.pages.torrents;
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
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(hairline(0.08))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            // Header context menu: show/hide columns (9.1).
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.pages.torrents.col_menu = Some(ev.position);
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
            // Enter downloads the selected row whatever its check state (9.4).
            .on_action(cx.listener(|this, _: &crate::actions::OpenDetails, _, cx| {
                if let Some(k) = this.pages.torrents.selected.clone() {
                    this.tor_svc(cx).download(std::slice::from_ref(&k));
                    cx.notify();
                }
            }))
            // Shift+F10 / the Menu key open the context menu of the selected row (9.5).
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let menu_key = (k.key == "f10" && k.modifiers.shift)
                    || k.key == "menu"
                    || k.key == "contextmenu";
                if !menu_key {
                    return;
                }
                if let Some(key) = this.pages.torrents.selected.clone() {
                    this.pages.torrents.menu = Some((key, window.mouse_position()));
                    cx.stop_propagation();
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
            let mut group: Vec<&FeedRow> = rows.iter().filter(|r| r.group == cat).collect();
            if group.is_empty() {
                continue;
            }
            if let Some((col, desc)) = sort {
                sort_rows(&mut group, col, desc);
            }
            let is_collapsed = collapsed[gi];
            table = table.child(
                div()
                    .id(ElementId::from(SharedString::from(format!("tor-g-{gi}"))))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .bg(theme.band)
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::MEDIUM)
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
                        this.pages.torrents.collapsed[gi] = !this.pages.torrents.collapsed[gi];
                        cx.notify();
                    })),
            );
            if is_collapsed {
                continue;
            }
            let keys: Vec<String> = group.iter().map(|r| r.key.clone()).collect();
            for r in group {
                table =
                    table.child(self.feed_row(theme, r, &keys, &columns, selected.as_deref(), cx));
            }
        }
        table
    }

    fn feed_row(
        &mut self,
        theme: &Theme,
        r: &FeedRow,
        group_keys: &[String],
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
        let num = |v: Option<u32>| {
            v.map(|n| SharedString::from(n.to_string()))
                .unwrap_or_default()
        };
        let group_keys = group_keys.to_vec();
        let k_check = key.clone();
        let check = checkbox(theme, checked)
            .id(ElementId::from(SharedString::from(format!("tor-c-{key}"))))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let svc = this.tor_svc(cx);
                let new = !checked;
                let ui = &mut this.pages.torrents;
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
        let tooltip = format!("{}\n{}", r.raw_title, r.description);
        let mut row = div()
            .id(ElementId::from(SharedString::from(format!("tor-r-{key}"))))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(5.0))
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
                            .child(r.title.clone()),
                    ),
            );
        for &(col, w) in columns {
            row = row.child(match col {
                Col::Episode => cell(r.episode.clone(), w)
                    .when(r.new_episode && !inactive, |el| el.text_color(theme.accent)),
                Col::Group => cell(r.release_group.clone(), w),
                Col::Size => cell(r.size.clone(), w),
                Col::Video => cell(r.video.clone(), w),
                Col::Seeders => cell(num(r.seeders), w),
                Col::Leechers => cell(num(r.leechers), w),
                Col::Downloads => cell(num(r.downloads), w),
                Col::Description => {
                    cell(r.description.clone(), w).text_size(ui_size(layout::TEXT_SMALL))
                }
                Col::Filename => cell(r.filename.clone(), w).text_size(ui_size(layout::TEXT_SMALL)),
                Col::Date | Col::Title => {
                    cell(r.date.clone(), w).text_size(ui_size(layout::TEXT_SMALL))
                }
            });
        }
        row.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
            this.pages.torrents.selected = Some(k_click.clone());
            window.focus(&this.pages.torrents.focus, cx);
            // Double-click downloads whatever the check state (9.4).
            if ev.click_count() >= 2 {
                this.tor_svc(cx).download(std::slice::from_ref(&k_click));
            }
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.pages.torrents.selected = Some(k_menu.clone());
                this.pages.torrents.menu = Some((k_menu.clone(), ev.position));
                cx.notify();
            }),
        )
    }

    /// Header context menu: show/hide feed columns, reset widths (9.1, P2).
    fn render_feed_column_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = self.pages.torrents.col_menu?;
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
                .child(tr("Reset to defaults"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pages.torrents.col_menu = None;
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
                                this.pages.torrents.col_menu = None;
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
        let (key, position) = self.pages.torrents.menu.clone()?;
        let theme = Theme::of(cx).clone();
        let row = self
            .state
            .read(cx)
            .torrent
            .rows
            .iter()
            .find(|r| r.key == key)
            .cloned()?;
        let identified = row.media_id.is_some();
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
        let close = |this: &mut Shell| this.pages.torrents.menu = None;
        let k = key.clone();
        let mut card = popover_card(&theme).w(px(280.0)).child(
            item("download", Some(Icon::ArrowRight), "Download torrent", true)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.tor_svc(cx).download(std::slice::from_ref(&k));
                    cx.notify();
                })),
        );
        if let Some(id) = row.media_id {
            card = card.child(
                item("info", Some(Icon::Info), "View anime information", true).on_click(
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.open_details(id, cx);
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
            item("discard", Some(Icon::Close), "Discard", true).on_click(cx.listener(
                move |this, _, _, cx| {
                    close(this);
                    this.tor_svc(cx).discard(std::slice::from_ref(&k));
                    cx.notify();
                },
            )),
        );
        if identified {
            let k = key.clone();
            let k2 = key.clone();
            card = card
                .child(
                    item(
                        "discard-all",
                        Some(Icon::Filter),
                        "Discard all torrents for this anime",
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.tor_svc(cx).discard_all_for_anime(&k);
                        cx.notify();
                    })),
                )
                .child(
                    item(
                        "fansub",
                        Some(Icon::Filter),
                        "Select this fansub group for this anime",
                        !row.release_group.is_empty(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.tor_svc(cx).select_fansub(&k2);
                        cx.notify();
                    })),
                );
        }
        let k = key.clone();
        let title = row.parsed_title.clone();
        let title2 = row.parsed_title.clone();
        card = card
            .child(
                item("why", Some(Icon::Info), "Why is this item selected?", true).on_click(
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        let trace = this.tor_svc(cx).explain(&k);
                        let title = this
                            .state
                            .read(cx)
                            .torrent
                            .rows
                            .iter()
                            .find(|r| r.key == k)
                            .map(|r| r.raw_title.to_string())
                            .unwrap_or_default();
                        this.pages.torrents.explain = Some((title, trace));
                        cx.notify();
                    }),
                ),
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
                        this.search
                            .update(cx, |i, cx| i.set_value(title.clone(), window, cx));
                        this.tor_svc(cx).search(&title);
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
                        this.page_texts.set(Page::Search, title2.clone());
                        this.state.update(cx, |s, cx| s.navigate(Page::Search, cx));
                        this.run_search(title2.clone(), cx);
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
            card = card.child(
                item(
                    "rule",
                    Some(Icon::Plus),
                    "Create auto-download rule...",
                    true,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.open_new_rule(Some(id), Some((group.clone(), res.clone())), window, cx);
                })),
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
                                this.pages.torrents.menu = None;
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

    // ---- downloads (14.7) ----------------------------------------------------------------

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
        let state_badge = match d.state {
            DownloadState::HandedOff => badge_success(theme, "Done"),
            DownloadState::Failed => badge(theme, "Failed").text_color(theme.danger),
            DownloadState::Cancelled => badge(theme, "Cancelled"),
            DownloadState::Queued => badge(theme, "Queued"),
            DownloadState::Fetching => badge_accent(theme, "Fetching"),
            DownloadState::Adding => badge_accent(theme, "Adding"),
        };
        let mut details = vec![format!("{} · {}", d.origin.as_str(), d.client.label())];
        if d.attempts > 0 {
            details.push(format!("{} attempts", d.attempts));
        }
        if let Some(at) = d.next_attempt_at.filter(|at| *at > now) {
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
        if matches!(d.state, DownloadState::Failed | DownloadState::Cancelled)
            || (d.state == DownloadState::Queued && d.next_attempt_at.is_some())
        {
            actions = actions.child(btn_ghost(theme, "Retry now").id(eid("retry")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).retry_download(id);
                }),
            ));
        }
        if d.state.is_active() {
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
            .gap(px(if compact { 8.0 } else { 12.0 }))
            .px(px(if compact { 8.0 } else { 12.0 }))
            .py(px(if compact { 6.0 } else { 8.0 }))
            .border_b_1()
            .border_color(hairline(0.05))
            .child(state_badge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(div().truncate().child(SharedString::from(d.title.clone())))
                    .child(caption(theme, details.join(" · ")).truncate())
                    .children(d.last_error.clone().map(|e| {
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.danger)
                            .child(SharedString::from(e))
                    })),
            )
            .child(actions)
    }

    fn downloads_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let downloads = self.state.read(cx).torrent.downloads.clone();
        let now = AppState::now();
        let transfers = self.transfers_section(theme, cx);
        if downloads.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(empty_state(
                    theme,
                    Icon::Cloud,
                    "No downloads",
                    "Torrents you download from the feed, a search or a rule are queued here.",
                ))
                .children(transfers);
        }
        let finished = downloads
            .iter()
            .filter(|d| !d.state.is_active())
            .map(|d| d.id)
            .collect::<Vec<_>>();
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card);
        for d in downloads {
            list = list.child(self.download_row(theme, d, now, "dl", false, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(caption(
                        theme,
                        "Failed downloads are retried with increasing delays.",
                    ))
                    .child(div().flex_1())
                    .when(!finished.is_empty(), |el| {
                        el.child(
                            btn_ghost(theme, "Remove finished")
                                .id("dl-remove-finished")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let svc = this.tor_svc(cx);
                                    for id in &finished {
                                        svc.remove_download(*id);
                                    }
                                })),
                        )
                    }),
            )
            .child(list)
            .children(transfers)
    }

    /// Poll the client's transfers every 5 s while the Downloads tab is visible (15.4).
    fn poll_transfers(&mut self, cx: &mut Context<Self>) {
        if self.pages.torrents.transfers_polling {
            return;
        }
        self.pages.torrents.transfers_polling = true;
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
                    let visible = this.pages.torrents.tab == TorTab::Downloads
                        && this.state.read(cx).page() == Page::Torrents;
                    if !visible {
                        this.pages.torrents.transfers_polling = false;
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
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card);
        match transfers {
            None => list = list.child(div().p(px(12.0)).child(caption(theme, tr("Loading...")))),
            Some(Err(e)) => list = list.child(div().p(px(12.0)).child(notice_chip(theme, true, e))),
            Some(Ok(v)) if v.is_empty() => {
                list = list.child(
                    div()
                        .p(px(12.0))
                        .child(caption(theme, tr("The client has no torrents."))),
                )
            }
            Some(Ok(v)) => {
                use seiton_torrent::clients::TorrentStatus;
                for (i, t) in v.into_iter().enumerate() {
                    let paused = matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped);
                    let status = match t.status {
                        TorrentStatus::Downloading => badge_accent(theme, "Downloading"),
                        TorrentStatus::Seeding => badge_success(theme, "Seeding"),
                        TorrentStatus::Paused => badge(theme, "Paused"),
                        TorrentStatus::Stopped => badge(theme, "Stopped"),
                        TorrentStatus::Other => badge(theme, "Other"),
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
                                .px(px(12.0))
                                .py(px(8.0))
                                .border_b_1()
                                .border_color(hairline(0.05))
                                .child(status)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(div().truncate().child(SharedString::from(t.name)))
                                        .child(caption(theme, details.join(" · ")).truncate()),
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
                                        this.pages.torrents.confirm =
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
                                })),
                        );
                }
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(8.0))
                .child(
                    div()
                        .text_size(ui_size(layout::TEXT_BODY))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(tr("Transfers")),
                )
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
        let filter = read_input(&self.pages.torrents.archive_filter, cx).to_lowercase();
        let archive = self.state.read(cx).torrent.archive.clone();
        let offset = chrono::Local::now().offset().local_minus_utc();
        let total = archive.len();
        let shown: Vec<_> = archive
            .into_iter()
            .filter(|e| filter.is_empty() || e.title.to_lowercase().contains(&filter))
            .take(500)
            .collect();
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card);
        for e in &shown {
            let id = e.id;
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(e.title.clone())),
                    )
                    .child(badge(theme, e.reason.clone()))
                    .child(
                        caption(
                            theme,
                            seiton_torrent::util::format_local(e.created_at, offset),
                        )
                        .w(px(120.0))
                        .flex_none(),
                    )
                    .child(
                        btn_ghost(theme, "Remove")
                            .id(ElementId::from(SharedString::from(format!("arch-rm-{id}"))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tor_svc(cx).archive_remove(&[id]);
                            })),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(280.0))
                            .child(search_field(theme, &self.pages.torrents.archive_filter)),
                    )
                    .child(caption(
                        theme,
                        format!(
                            "{total} handled torrents. Archived items are discarded in the feed."
                        ),
                    ))
                    .child(div().flex_1())
                    .child(
                        btn_ghost(theme, "Refresh")
                            .id("arch-refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |s, _| {
                                    s.torrent.archive = s.services.torrents.archive()
                                });
                                cx.notify();
                            })),
                    )
                    .when(total > 0, |el| {
                        el.child(btn_danger(theme, "Clear all").id("arch-clear").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.pages.torrents.confirm = Some(TorConfirm::ClearArchive);
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .child(if shown.is_empty() {
                empty_state(
                    theme,
                    Icon::History,
                    "The archive is empty",
                    "Downloaded and discarded torrents are remembered here.",
                )
            } else {
                list
            })
    }

    // ---- overlays ------------------------------------------------------------------------

    /// Menus and dialogs of the torrent pages, plus the "Find torrents" drawer.
    pub(crate) fn render_torrent_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(id) = self.state.update(cx, |s, _| s.torrent.find_request.take()) {
            self.open_find_torrents(id, window, cx);
        }
        let mut out: Vec<AnyElement> = Vec::new();
        out.extend(self.render_feed_menu(cx));
        out.extend(self.render_feed_column_menu(cx));
        out.extend(self.render_explain(window, cx));
        out.extend(self.render_filter_editor(window, cx));
        out.extend(self.render_autodl_dialogs(window, cx));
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
        let (title, trace) = self.pages.torrents.explain.clone()?;
        let theme = Theme::of(cx).clone();
        let mut rows = div().flex().flex_col().gap(px(4.0));
        if trace.is_empty() {
            rows = rows.child(dialog_body(&theme, "No filter matched this item."));
        }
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
                this.pages.torrents.explain = None;
                cx.notify();
            }))
            .child(dialog_title(&theme, "Why is this item selected?"))
            .child(caption(&theme, title))
            .child(
                div()
                    .id("tor-explain-scroll")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .child(rows),
            )
            .child(
                div().flex().flex_row().justify_end().child(
                    btn_primary(&theme, "Close")
                        .id("tor-explain-close")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pages.torrents.explain = None;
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
        let confirm = self.pages.torrents.confirm.clone()?;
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
            TorConfirm::RemoveFinishedRules => (
                "Remove no longer airing media",
                "This action will remove all rules that no longer have media airing (finished). \
                 Are you sure you want to continue?",
                "Remove",
            ),
            TorConfirm::DeleteRule(_) => (
                "Delete this rule?",
                "The rule is removed. Queued items stay in the queue.",
                "Delete",
            ),
            TorConfirm::DeleteProfile(_) => (
                "Delete this profile?",
                "Rules that use it keep working without a profile.",
                "Delete",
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
                    this.pages.torrents.confirm = None;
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
                                    this.pages.torrents.confirm = None;
                                    cx.notify();
                                })),
                        )
                        .child(btn_danger(&theme, action).id("tor-confirm-ok").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.pages.torrents.confirm = None;
                                let svc = this.tor_svc(cx);
                                match confirm.clone() {
                                    TorConfirm::ClearArchive => svc.archive_clear(),
                                    TorConfirm::ResetFilters => {
                                        this.pages.torrents.filters.working =
                                            Some(seiton_torrent::filter::default_filters());
                                    }
                                    TorConfirm::RemoveFinishedRules => {
                                        let n = svc.remove_finished_rules();
                                        this.state.update(cx, |s, _| {
                                            s.flash(format!("Removed {n} rules."), false)
                                        });
                                    }
                                    TorConfirm::DeleteRule(id) => {
                                        svc.delete_rule(id);
                                        this.pages.torrents.autodl.rule = None;
                                    }
                                    TorConfirm::DeleteProfile(id) => {
                                        svc.delete_profile(id);
                                        this.pages.torrents.autodl.profile = None;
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

/// Anime the user can pick in torrent dialogs: list entries, sorted by title.
pub(crate) fn list_anime(s: &AppState, filter: &str) -> Vec<(AnimeId, SharedString)> {
    let f = filter.to_lowercase();
    s.rows
        .iter()
        .filter(|r| f.is_empty() || r.title.to_lowercase().contains(&f))
        .map(|r| (r.anime.id, r.title.clone()))
        .collect()
}

/// A text input with a label (dialog forms).
pub(crate) fn input_field(theme: &Theme, label: &str, e: &Entity<InputState>) -> Div {
    labeled(theme, label, text_input(theme, e))
}
