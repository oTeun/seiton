//! Torrents page (TOR-05..07): the [`TorrentsPage`] entity, [`PageEvent`], the header and tab
//! dispatch.
//!
//! Split into submodules by concern:
//! - [`feed`]: feed table, marking, grouping, sorting
//! - [`queue`]: download queue and active client transfers
//! - [`archive`]: archived torrents tab
//! - [`overlays`]: menus, the "Why?" dialog and confirmations
//! - [`widgets`]: shared widgets and formatting helpers
//! - [`find`]: "Find torrents" drawer
//! - [`filters`]: torrent filters list and editor

mod archive;
mod feed;
mod filters;
mod find;
mod overlays;
mod queue;
mod widgets;

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_ui::button::{btn_ghost, btn_primary, icon_button};
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use widgets::select_box_placeholder;
pub(crate) use widgets::{SelectHost, caption, read_input, select_box, set_input};

use feed::Col;
use overlays::Explain;
use widgets::feed_search_field;

use super::text_field;
use crate::nav::Page;
use crate::state::AppState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TorTab {
    #[default]
    Feed,
    Downloads,
    Archive,
}

/// Pending torrent confirmations.
#[derive(Clone, Debug)]
enum TorConfirm {
    ClearArchive,
    ResetFilters,
    /// Remove a transfer from its client (files are kept).
    RemoveTransfer(seiton_torrent::ClientKind, String),
}

pub(crate) struct TorrentsUi {
    tab: TorTab,
    /// Open select popover.
    open: Option<String>,
    selected: Option<String>,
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
    /// Cached filtered, counted and sorted Feed groups for the current feed/verdicts/view/sort.
    feed_cache: Option<Rc<feed::PreparedFeed>>,
    /// The "Why?" dialog: raw title, filter trace, the row's verdict (8.11.4) and its anime.
    explain: Option<Explain>,
    /// Bumped each time the "Why?" dialog opens so an older trace never overwrites a newer one.
    explain_seq: u64,
    confirm: Option<TorConfirm>,
    archive_filter: Entity<InputState>,
    /// The Feed tab's search field (9.6, #103 item 6): shows the active feed search; Enter
    /// searches, clearing it goes back to the latest feed.
    feed_search: Entity<InputState>,
    /// Archive reason filter (redesign): None = all.
    archive_reason: Option<&'static str>,
    filters: filters::FilterUi,
    find: Option<find::FindDrawer>,
}

impl TorrentsUi {
    fn new(window: &mut Window, cx: &mut Context<TorrentsPage>) -> Self {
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
            feed_cache: None,
            explain: None,
            explain_seq: 0,
            confirm: None,
            archive_filter: text_field(window, cx, "Filter archive"),
            feed_search: feed_search_field(window, cx),
            archive_reason: None,
            filters: Default::default(),
            find: None,
        }
    }
    /// Esc on the Torrents page (#14): the open select or menu first, then the explain and
    /// confirm dialogs. The filter editor keeps its Cancel button so Esc
    /// cannot drop typed edits; `ClearSearch` closes the Find drawer.
    fn close_on_escape(&mut self) -> bool {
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
            || self.find.is_some()
    }
}

/// What the Torrents page asks of the [`Shell`] (#126). Emitted rather than called, so the
/// page never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum PageEvent {
    /// Open Settings at this page (the Torrents header's Settings button).
    OpenSettings(super::settings::SettingsPage),
    /// Open Settings > Torrents at this place.
    OpenTorrentSettings(super::settings::TorrentPlace),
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
    state: Entity<AppState>,
    pub(crate) ui: TorrentsUi,
    scroll: ScrollHandle,
    /// The filter editor's date pickers.
    dates: crate::date_picker::DatePickers,
    /// The Shell's focus, given back when the feed table goes away (#7).
    shell_focus: FocusHandle,
    /// Snapshot of `AppState` fields this page reads, so unrelated notifies skip redraws.
    seen_state: (u64, u64, u64, u64, seiton_sync::Connectivity, bool, u32),
}

impl gpui::EventEmitter<PageEvent> for TorrentsPage {}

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

impl TorrentsPage {
    pub fn new(
        state: Entity<AppState>,
        shell_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = {
            let s = state.read(cx);
            (
                s.torrent.version,
                s.list_version(),
                s.data_version,
                s.titles_version,
                s.connectivity,
                s.sidebar_collapsed,
                s.sidebar_width.to_bits(),
            )
        };
        // The torrent caches, settings and list live in `AppState`.
        cx.observe(&state, |this, state, cx| {
            let s = state.read(cx);
            let sig = (
                s.torrent.version,
                s.list_version(),
                s.data_version,
                s.titles_version,
                s.connectivity,
                s.sidebar_collapsed,
                s.sidebar_width.to_bits(),
            );
            if sig != this.seen_state {
                this.seen_state = sig;
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            ui: TorrentsUi::new(window, cx),
            scroll: ScrollHandle::new(),
            dates: Default::default(),
            shell_focus,
            seen_state: initial,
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

    fn segmented<T: Copy + PartialEq + 'static>(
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
    fn search_feed(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    fn tor_svc(&self, cx: &gpui::App) -> seiton_torrent::TorrentService {
        self.state.read(cx).services.torrents.clone()
    }

    fn torrents_body(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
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

    /// Once after updating: automatic downloads follow the Schedule (#438). Lists the filters that
    /// no longer count and what the old rules could not bring along, until "Got it".
    fn rules_notice_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let n = self.state.read(cx).torrent.rules_notice.clone()?;
        let mut text = "My list on the Schedule is what downloads.".to_string();
        if !n.dropped.is_empty() {
            text.push_str(&format!(
                " These filters no longer decide that: {}.",
                n.dropped.join(", ")
            ));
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
                    super::settings::TorrentPlace::Page,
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
                        .child("Automatic downloads follow the Schedule"),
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

    /// One line above the tabs: the client, the source and Check now.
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

        let check_label = if checking {
            "Checking\u{2026}"
        } else {
            "Check now"
        };
        let check = btn_primary(theme, check_label)
            .id("tor-check")
            .tooltip(text_tooltip("Ctrl+click to reload cached feed"))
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
        let source = select_box_placeholder(
            theme,
            self.ui.open.as_deref(),
            "tor-source",
            120.0,
            &source_id,
            source_options,
            "Choose feed\u{2026}",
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
            .size(ui_size(layout::CONTROL_H))
            .tooltip(text_tooltip("Torrent settings"))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(PageEvent::OpenSettings(
                    super::settings::SettingsPage::Torrents,
                ));
            }));
        let client = self.client_status_button(theme, cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .min_h(ui_size(layout::CONTROL_H))
            .gap(px(layout::SPACE_SM))
            .child(client)
            .child(source)
            .child(check)
            .child(settings_btn)
    }
}
