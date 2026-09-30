//! `AppState`: the UI-facing snapshot every view reads. One entity, mutated with
//! `cx.notify()`; services (later milestones) push into it via `cx.spawn`.

use gpui::Context;

use crate::demo;
use crate::nav::{ListStatus, NavHistory, Page};

/// How the Anime List renders its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListView {
    Cards,
    Table,
}

pub struct AppState {
    nav: NavHistory<Page>,
    pub sidebar_collapsed: bool,
    /// Whether the "Anime List" group shows its status children.
    pub list_expanded: bool,
    pub list_view: ListView,
    /// Entries per status, indexed by [`ListStatus::index`].
    pub list_counts: [usize; 5],
    /// Pending AniList updates (History badge).
    pub queue_len: usize,
    /// Placeholder settings so the Settings page can show real controls.
    pub demo_notifications: bool,
    pub demo_title_language: usize,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            // NAV-02: startup page is Anime List > Watching when non-empty.
            nav: NavHistory::new(Page::AnimeList(ListStatus::Watching)),
            sidebar_collapsed: false,
            list_expanded: true,
            list_view: ListView::Cards,
            list_counts: demo::list_counts(),
            queue_len: demo::queue_len(),
            demo_notifications: true,
            demo_title_language: 0,
        }
    }

    pub fn page(&self) -> Page {
        self.nav.current()
    }

    pub fn can_go_back(&self) -> bool {
        self.nav.can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.nav.can_go_forward()
    }

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.nav.visit(page) {
            if matches!(page, Page::AnimeList(_)) {
                self.list_expanded = true;
            }
            cx.notify();
        }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.nav.go_back() {
            cx.notify();
        }
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if self.nav.go_forward() {
            cx.notify();
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    pub fn toggle_list_expanded(&mut self, cx: &mut Context<Self>) {
        self.list_expanded = !self.list_expanded;
        cx.notify();
    }

    pub fn set_list_view(&mut self, view: ListView, cx: &mut Context<Self>) {
        if self.list_view != view {
            self.list_view = view;
            cx.notify();
        }
    }
}
