//! Torrents page (TOR-05..07): the [`TorrentsPage`] entity, [`PageEvent`], the header and
//! automatic-downloads status bar, and tab dispatch.
//!
//! Split into submodules by concern:
//! - [`feed`]: feed table, marking, grouping, sorting
//! - [`queue`]: download queue and active client transfers
//! - [`archive`]: archived torrents tab
//! - [`overlays`]: menus, the "Why?" dialog and confirmations
//! - [`widgets`]: shared widgets and formatting helpers
//! - [`find`]: "Find torrents" drawer
//! - [`filters`]: torrent filters list and editor
//! - [`prefs`]: per-anime Torrent preferences dialog

mod archive;
mod feed;
mod filters;
mod find;
mod overlays;
mod prefs;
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
use seiton_ui::menu::popover_card;
use seiton_ui::tabs::{underline_bar, underline_tab};
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

pub(crate) use filters::action_pill;
use widgets::select_box_placeholder;
pub(crate) use widgets::{SelectHost, caption, clock_time, read_input, select_box, set_input};

use feed::Col;
use overlays::Explain;
use widgets::{POPOVER_OFFSET, client_short, feed_search_field, float_top};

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
    transfers_polling: bool,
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
    /// The Torrent preferences dialog (8.12).
    prefs: Option<prefs::PrefsDialog>,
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
            transfers_polling: false,
            explain: None,
            explain_seq: 0,
            confirm: None,
            archive_filter: text_field(window, cx, "Filter archive"),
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
            || self.prefs.is_some()
            || self.find.is_some()
    }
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
    /// Open the setup helper from the Downloads popover when qBittorrent does not answer.
    OpenSetupHelper(crate::setup_helper::Tool),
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

    /// Once after updating (#165): the auto-downloader is gone and its rules became Torrent
    /// preferences. Lists the anime and what could not come along, until "Got it".
    fn rules_notice_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let n = self.state.read(cx).torrent.rules_notice.clone()?;
        let mut text = match n.converted.as_slice() {
            [] => {
                "Auto-downloader was replaced by filters in Settings \u{203a} Torrents.".to_string()
            }
            titles => format!(
                "Auto-downloader rules for {} moved to Torrent preferences.",
                titles.join(", ")
            ),
        };
        if n.turned_on {
            text.push_str(" Automatic downloads stay on.");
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
        let check_label = if checking {
            "Checking\u{2026}"
        } else {
            "Check now"
        };
        let check = if intro_up {
            btn_ghost(theme, check_label)
        } else {
            btn_primary(theme, check_label)
        }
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
        let client = self.downloads_popover_button(theme, cx);
        let automatic = self.automatic_card(theme, cx);
        // One line: the page is the feed below it. Automation on the left, the client, the
        // source and Check now on the right. Every control is one control high and the status
        // truncates instead of wrapping, so the row keeps its height in every state (#348); only
        // a window too narrow for the switch and title wraps the right group whole.
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .min_h(ui_size(layout::CONTROL_H))
            .gap(px(layout::SPACE_MD))
            .child(automatic)
            .child(
                div()
                    .flex_none()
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

    /// Automatic downloads status (8.11.4): the switch, what the last check did (which opens its
    /// details, the next check in its tooltip), and what holds downloads back (offline,
    /// background checks off, the client starting). The client's state shows once, on its chip.
    fn automatic_card(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        const KEY: &str = "tor-check-pop";
        let svc = self.tor_svc(cx);
        let now = AppState::now();
        // Only the three settings the card shows are copied, not all of them (#253), and the
        // selected client's wait (#285).
        let (on, client, auto_check, last, checking, offline, waiting, wait) = {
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
                t.waiting.len(),
                t.client_wait.clone().filter(|w| w.client == client),
            )
        };
        let switch = seiton_ui::toggle::toggle_switch(theme, "tor-auto", on)
            .id("tor-auto-sw")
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
        let title = div()
            .flex_none()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child("Automatic downloads");

        // What the last check did.
        let mut outcome: Vec<String> = Vec::new();
        if checking {
            outcome.push("Checking\u{2026}".into());
        } else if let Some(c) = &last {
            outcome.push(format!("Last check {}", clock_time(c.at, now)));
            if c.automatic && !c.downloaded.is_empty() {
                // #285: a queue that starts on a button has not downloaded them yet.
                let what = if c.held { "on hold" } else { "downloading" };
                outcome.push(format!("{} {what}", c.downloaded.len()));
            }
            // Waiting releases now, not at the check: Download now and Skip remove them.
            if on && waiting > 0 {
                outcome.push(format!("{waiting} delayed"));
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

        // What stops it, on the same row. The routine next check goes in the outcome's tooltip.
        let starting = wait.as_ref().is_some_and(|w| w.starting);
        let next_check = svc
            .next_check_at()
            .filter(|_| !checking)
            .map(|at| format!("Next check {}", clock_time(at, now)));
        let next: Option<AnyElement> = if offline {
            Some(caption(theme, "Offline").flex_none().into_any_element())
        } else if on && !auto_check {
            Some(
                div()
                    .id("tor-auto-bg-off")
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.warning)
                    .child("Background checks off \u{2014} click to enable")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(PageEvent::OpenTorrentSettings(
                            super::settings::TorrentTab::Automatic,
                        ));
                    }))
                    .into_any_element(),
            )
        } else if on && starting {
            Some(
                caption(theme, format!("Starting {}\u{2026}", client_short(client)))
                    .flex_none()
                    .into_any_element(),
            )
        } else {
            None
        };

        // The outcome itself opens the check's details. It is one control high, so its
        // popover opens at the same offset as the selects beside it, and it truncates before
        // anything wraps (#348).
        let open = self.ui.open.as_deref() == Some(KEY);
        let outcome_text = div()
            .min_w_0()
            .truncate()
            .text_size(ui_size(layout::TEXT_SMALL))
            .child(SharedString::from(outcome.join(" \u{b7} ")));
        let outcome_el = match last.clone() {
            Some(c) => {
                let text_color = theme.text;
                let trigger = div()
                    .id("tor-check-details")
                    .h(ui_size(layout::CONTROL_H))
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_XS))
                    .cursor_pointer()
                    .text_color(if open { theme.text } else { theme.text_muted })
                    .hover(move |s| s.text_color(text_color))
                    .child(outcome_text)
                    .child(icon(Icon::ChevronDown).size(px(12.0)).flex_none())
                    .when_some(next_check, |el, t| el.tooltip(text_tooltip(t)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let t = &mut this.ui;
                        t.open = if t.open.as_deref() == Some(KEY) {
                            None
                        } else {
                            Some(KEY.to_string())
                        };
                        cx.notify();
                    }));
                let mut el = div().relative().min_w_0().child(trigger);
                if open {
                    let card = self.check_summary_card(theme, &c, now, cx);
                    el = el.child(float_top(
                        "tor-check-pop-float",
                        div().child(card),
                        POPOVER_OFFSET,
                        cx,
                    ));
                }
                el
            }
            None => div()
                .min_w_0()
                .text_color(theme.text_muted)
                .child(outcome_text),
        };

        div()
            .flex_1()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .child(switch)
            .child(title)
            .child(outcome_el)
            .children(next)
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
        let torrent_word = if c.looked_at == 1 {
            "torrent"
        } else {
            "torrents"
        };
        let mut intro = format!(
            "Checked {} · {} {torrent_word}",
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
            body = body.child(caption(theme, "Automatic downloads were off."));
        }
        if !c.downloaded.is_empty() {
            let what = if c.held { "On hold" } else { "Downloading" };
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
                        btn_ghost(theme, "Settings")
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
}
