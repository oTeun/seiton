//! Torrents page (TOR-05): Seiton's own torrents and what happens to them (#438).
//!
//! Split into submodules by concern:
//! - [`rows`]: which downloads are shown, in which group and order
//! - [`table`]: the page itself
//! - [`overlays`]: the row menu and the confirmation
//! - [`widgets`]: shared widgets and formatting helpers
//! - [`find`]: "Find torrents" drawer

mod find;
mod overlays;
mod rows;
mod table;
mod widgets;

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    Context, Div, Entity, InteractiveElement as _, ParentElement as _, Pixels, Point, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::{InputEvent, InputState};
use seiton_core::AnimeId;
use seiton_ui::button::{btn_ghost, btn_primary};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::{Theme, layout};

pub(crate) use widgets::{SelectHost, caption, read_input, select_box, set_input};

use super::text_field;
use crate::state::AppState;

pub(crate) struct TorrentsUi {
    /// The open select or More menu.
    open: Option<String>,
    find: Option<find::FindDrawer>,
    /// The right-click menu: the downloads it is for, and where.
    menu: Option<(Vec<i64>, Point<Pixels>)>,
    /// Asked before the files of these downloads go.
    confirm: Option<Vec<i64>>,
    selected: HashSet<i64>,
    /// Where a Shift+click starts.
    anchor: Option<i64>,
    sort: (rows::Column, bool),
    filter: Entity<InputState>,
    /// The rows as last drawn, and what they were made from.
    views: Option<(table::ViewsKey, Rc<Vec<table::View>>)>,
}

impl TorrentsUi {
    fn new(window: &mut Window, cx: &mut Context<TorrentsPage>) -> Self {
        let filter = text_field(window, cx, "Filter torrents");
        cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            open: None,
            find: None,
            menu: None,
            confirm: None,
            selected: HashSet::new(),
            anchor: None,
            sort: (rows::Column::Title, true),
            filter,
            views: None,
        }
    }

    /// Esc on the Torrents page (#14): an open menu or the confirmation first, then the
    /// selection.
    fn close_on_escape(&mut self) -> bool {
        self.open.take().is_some()
            || self.menu.take().is_some()
            || self.confirm.take().is_some()
            || !std::mem::take(&mut self.selected).is_empty()
    }

    /// Leaving the page: drop the overlays that `close_on_escape` would close, so Esc on
    /// the next page does not act on one that is no longer drawn.
    pub(crate) fn close_overlays(&mut self) {
        while self.close_on_escape() {}
    }
}

/// What the Torrents page asks of the [`Shell`](crate::shell::Shell) (#126). Emitted rather than
/// called, so the page never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum PageEvent {
    /// Open Settings > Torrents.
    OpenTorrentSettings,
    /// Open the anime page (row menu).
    OpenDetails(AnimeId),
    /// Load anime that are not on the list, for their titles and covers.
    WantAnime(Vec<AnimeId>),
}

/// The Torrents page as its own view (#126). Its state and overlays live here, so the transfers
/// poll notifies this entity, not the [`Shell`](crate::shell::Shell). The Shell draws it as a
/// cached view and draws its overlays above every page (`render_torrent_overlays`), because the
/// Find drawer opens from other pages too.
pub struct TorrentsPage {
    state: Entity<AppState>,
    pub(crate) ui: TorrentsUi,
    scroll: ScrollHandle,
    /// Snapshot of `AppState` fields this page reads, so unrelated notifies skip redraws.
    seen_state: Seen,
}

type Seen = (u64, u64, u64, u64, bool, u32);

fn seen(s: &AppState) -> Seen {
    (
        s.torrent.version,
        s.list_version(),
        s.data_version,
        s.titles_version,
        s.sidebar_collapsed,
        s.sidebar_width.to_bits(),
    )
}

impl gpui::EventEmitter<PageEvent> for TorrentsPage {}

impl Render for TorrentsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.page(window, cx)
    }
}

impl TorrentsPage {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let seen_state = seen(state.read(cx));
        // The torrent caches, settings and list live in `AppState`.
        cx.observe(&state, |this, state, cx| {
            let now = seen(state.read(cx));
            if now != this.seen_state {
                this.seen_state = now;
                cx.notify();
            }
        })
        .detach();
        Self {
            state,
            ui: TorrentsUi::new(window, cx),
            scroll: ScrollHandle::new(),
            seen_state,
        }
    }

    /// Esc (#14), see [`TorrentsUi::close_on_escape`].
    pub(crate) fn close_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.ui.close_on_escape();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Whether the Find torrents drawer is open.
    pub(crate) fn is_find_open(&self) -> bool {
        self.ui.find.is_some()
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

    pub(crate) fn torrents_page_opened(&mut self, cx: &mut Context<Self>) {
        // Like the Shell's page scroll, the page opens at the top.
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.refresh(cx);
    }

    /// Read everything again (the page opens, F5), and ask the client too.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.refresh_torrents();
            s.ask_client(cx);
            cx.notify();
        });
    }

    /// When the queue starts on a button (#285), say where the new downloads went.
    fn flash_held(&mut self, n: usize, cx: &mut Context<Self>) {
        if n > 0 && self.tor_svc(cx).queue_held() {
            self.state.update(cx, |s, _| {
                s.flash(crate::torrent_service::queued_text(n), false)
            });
        }
    }

    fn tor_svc(&self, cx: &gpui::App) -> seiton_torrent::TorrentService {
        self.state.read(cx).services.torrents.clone()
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
                cx.emit(PageEvent::OpenTorrentSettings);
            }));
        Some(
            div()
                .mx(px(layout::PAGE_GUTTER))
                .mb(px(layout::SPACE_LG))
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
}
