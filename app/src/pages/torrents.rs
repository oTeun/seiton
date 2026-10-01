//! Torrents page (TOR-05..07, TOR-14 queue UI): the feed table with marking, grouping,
//! sorting and the row context menu (9.1-9.6), the persistent download queue (14.7), the
//! archive (16) and the auto-downloader tab (13.9, `autodl.rs`). Also hosts the shared
//! widgets of the torrent pages and every torrent overlay (menus and dialogs).

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_core::AnimeId;
use seiton_torrent::download::DownloadState;
use seiton_torrent::model::{FilterTrace, SeriesStatus};
use seiton_torrent::{ItemState, TorrentCategory};
use seiton_ui::badge::{badge, badge_accent, badge_success, notice_chip};
use seiton_ui::button::{btn_danger, btn_ghost, btn_primary};
use seiton_ui::dialog::{dialog_body, dialog_card, dialog_title, modal, text_tooltip};
use seiton_ui::frost::frosted;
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
    Date,
}

impl Col {
    /// First click sorts descending for numbers and dates (9.2).
    fn first_desc(self) -> bool {
        matches!(
            self,
            Col::Episode | Col::Size | Col::Seeders | Col::Leechers | Col::Downloads | Col::Date
        )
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
            Col::Date => a
                .pub_date
                .unwrap_or(i64::MIN)
                .cmp(&b.pub_date.unwrap_or(i64::MIN)),
        };
        if desc { o.reverse() } else { o }
    });
}

const COLS: &[(Col, &str, f32)] = &[
    (Col::Episode, "Episode", 64.0),
    (Col::Group, "Group", 120.0),
    (Col::Size, "Size", 76.0),
    (Col::Video, "Video", 130.0),
    (Col::Seeders, "S", 40.0),
    (Col::Leechers, "L", 40.0),
    (Col::Downloads, "D", 50.0),
    (Col::Date, "Release date", 130.0),
];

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
        let (feed, rows, status, checking, new_results, settings, sources, offline) = {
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
            )
        };
        let next = svc.next_check_at();
        if next.is_some() {
            self.tick_countdown(cx);
        }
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
            .on_click(cx.listener(|this, _, _, cx| {
                this.tor_svc(cx).discard_marked();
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
            self.feed_table(theme, &rows, cx).into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(toolbar)
            .child(chips)
            .child(table)
            .children(status.map(|s| caption(theme, s)))
    }

    fn feed_table(&mut self, theme: &Theme, rows: &[FeedRow], cx: &mut Context<Self>) -> Div {
        let ui = &self.pages.torrents;
        let sort = ui.sort;
        let selected = ui.selected.clone();
        let collapsed = ui.collapsed;

        let header_cell = |col: Col, label: &str, width: Option<f32>, cx: &mut Context<Self>| {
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
            let cell = div()
                .id(ElementId::from(SharedString::from(format!(
                    "tor-h-{label}"
                ))))
                .cursor_pointer()
                .truncate()
                .hover(|s| s.text_color(theme.text))
                .child(SharedString::from(format!("{label}{caret}")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = &mut this.pages.torrents;
                    ui.sort = match ui.sort {
                        Some((c, desc)) if c == col => Some((col, !desc)),
                        _ => Some((col, col.first_desc())),
                    };
                    cx.notify();
                }));
            match width {
                Some(w) => cell.w(px(w)).flex_none(),
                None => cell.flex_1().min_w_0(),
            }
        };
        let mut header = div()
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
            .child(div().w(px(16.0)).flex_none())
            .child(header_cell(Col::Title, "Anime title", None, cx));
        for (col, label, w) in COLS {
            header = header.child(header_cell(*col, label, Some(*w), cx));
        }

        let mut table = div()
            .flex()
            .flex_col()
            .rounded(px(layout::PANEL_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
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
                table = table.child(self.feed_row(theme, r, &keys, selected.as_deref(), cx));
            }
        }
        table
    }

    fn feed_row(
        &mut self,
        theme: &Theme,
        r: &FeedRow,
        group_keys: &[String],
        selected: Option<&str>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let key = r.key.clone();
        let checked = r.state == ItemState::Selected;
        let inactive = r.state == ItemState::DiscardedInactive;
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
        div()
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
            )
            .child(
                cell(r.episode.clone(), 64.0)
                    .when(r.new_episode && !inactive, |el| el.text_color(theme.accent)),
            )
            .child(cell(r.release_group.clone(), 120.0))
            .child(cell(r.size.clone(), 76.0))
            .child(cell(r.video.clone(), 130.0))
            .child(cell(num(r.seeders), 40.0))
            .child(cell(num(r.leechers), 40.0))
            .child(cell(num(r.downloads), 50.0))
            .child(cell(r.date.clone(), 130.0).text_size(ui_size(layout::TEXT_SMALL)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.pages.torrents.selected = Some(k_click.clone());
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

    fn downloads_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let downloads = self.state.read(cx).torrent.downloads.clone();
        let now = AppState::now();
        if downloads.is_empty() {
            return div().child(empty_state(
                theme,
                Icon::Cloud,
                "No downloads",
                "Torrents you download from the feed, a search or a rule are queued here.",
            ));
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
            if let Some(dest) = &d.destination {
                details.push(dest.display().to_string());
            }
            let folder = d.destination.clone().or_else(|| {
                d.torrent_file
                    .as_ref()
                    .and_then(|p| p.parent().map(Into::into))
            });
            let mut actions = div().flex().flex_row().gap(px(4.0)).flex_none();
            if matches!(d.state, DownloadState::Failed | DownloadState::Cancelled)
                || (d.state == DownloadState::Queued && d.next_attempt_at.is_some())
            {
                actions = actions.child(
                    btn_ghost(theme, "Retry now")
                        .id(ElementId::from(SharedString::from(format!(
                            "dl-retry-{id}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).retry_download(id);
                        })),
                );
            }
            if d.state.is_active() {
                actions = actions.child(
                    btn_ghost(theme, "Cancel")
                        .id(ElementId::from(SharedString::from(format!(
                            "dl-cancel-{id}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).cancel_download(id);
                        })),
                );
            } else {
                actions = actions.child(
                    btn_ghost(theme, "Remove")
                        .id(ElementId::from(SharedString::from(format!(
                            "dl-remove-{id}"
                        ))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).remove_download(id);
                        })),
                );
            }
            if let Some(f) = folder.filter(|f| f.is_dir()) {
                actions = actions.child(
                    btn_ghost(theme, "Open folder")
                        .id(ElementId::from(SharedString::from(format!("dl-open-{id}"))))
                        .on_click(cx.listener(move |_, _, _, _| {
                            let _ = seiton_platform::shell::open_path(&f);
                        })),
                );
            }
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(8.0))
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
                    .child(actions),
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
                                match confirm {
                                    TorConfirm::ClearArchive => svc.archive_clear(),
                                    TorConfirm::ResetFilters => svc.reset_filters(),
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
