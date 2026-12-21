//! The [`Shell`]'s side of the collection page entity (#302): drawing it cached, answering
//! its [`CollectionEvent`]s, and handing the keyboard actions, Refresh, Esc and the sidebar's
//! clicks to it while one of its pages shows. The Library's collection stays on the Shell, so
//! these pick whichever holds the collection shown.

use gpui::{AnyElement, App, Context, Entity, IntoElement as _, Styled as _, Window};
use seiton_core::AnimeId;

use super::{Collection, CollectionEvent, CollectionPage};
use crate::nav::Page;
use crate::pages::Step;
use crate::pages::anime_item::ItemHost;
use crate::shell::Shell;
use crate::state::{AppState, PosterLoaded};

impl Shell {
    /// Poster loads (#302, #246): notify only the active page entity that displays posters,
    /// and the Shell only while the now playing bar shows a cover (or on the inline Library
    /// page), avoiding full-Shell and sidebar redraw storms on every decoded cover.
    pub(crate) fn watch_posters(state: &Entity<AppState>, cx: &mut Context<Self>) {
        cx.subscribe(state, |this, state, _: &PosterLoaded, cx| {
            match state.read(cx).page() {
                Page::AnimeList(_) | Page::Search | Page::Seasons => {
                    this.collections.update(cx, |_, cx| cx.notify());
                }
                Page::Home => this.home.update(cx, |_, cx| cx.notify()),
                Page::Schedule => this.schedule.update(cx, |_, cx| cx.notify()),
                Page::History => this.history.update(cx, |_, cx| cx.notify()),
                Page::Anime(_) => this.anime.update(cx, |_, cx| cx.notify()),
                Page::NowPlaying => this.now_playing.update(cx, |_, cx| cx.notify()),
                Page::Library => {
                    cx.notify();
                    return;
                }
                Page::Torrents | Page::Statistics | Page::Settings => {}
            }
            if state.read(cx).now.recognized.is_some() {
                cx.notify();
            }
        })
        .detach();
    }

    /// The collection page entity, while it draws the page shown (not the Library).
    pub(crate) fn shown_collection(&self, cx: &App) -> Option<Entity<CollectionPage>> {
        Collection::of(self.state.read(cx).page())
            .filter(|c| *c != Collection::Library)
            .map(|_| self.collections.clone())
    }

    /// The collection pages, cached: they draw again only when notified (their input, hover,
    /// scroll, `AppState`, or a change in what [`CollectionPage::sync_from_shell`] hands over),
    /// not for every Shell redraw.
    pub(crate) fn collection_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let (filter, menu) = (self.filter.clone(), self.menu.as_ref().map(|m| m.anime));
        self.collections
            .update(cx, |p, cx| p.sync_from_shell(&filter, menu, cx));
        self.collections
            .clone()
            .cached(gpui::StyleRefinement::default().size_full())
            .into_any_element()
    }

    /// Requests from the collection page entity (#302).
    pub(crate) fn on_collection_event(
        &mut self,
        ev: CollectionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            CollectionEvent::OpenDetails(id) => self.open_details(id, cx),
            CollectionEvent::OpenMenu { menu, sub } => {
                self.open_menu(menu, cx);
                // `open_menu` resets the submenu; open straight into this one.
                self.pages.list.menu_sub = sub;
            }
            CollectionEvent::OpenBatchInput(kind, ids) => {
                self.open_batch_input(kind, ids, window, cx)
            }
            CollectionEvent::ClearSearchBox { focus } => {
                self.clear_search_box(window, cx);
                if focus {
                    self.search.update(cx, |i, cx| i.focus(window, cx));
                }
            }
            CollectionEvent::SearchFor(text) => self.search_for(text, false, window, cx),
        }
        cx.notify();
    }

    /// Open `target` from the sidebar; on the page already, glide back to its top.
    pub(crate) fn go_to(&mut self, target: Page, cx: &mut Context<Self>) {
        if self.state.read(cx).page() != target {
            self.state.update(cx, |s, cx| s.navigate(target, cx));
            return;
        }
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.scroll_to_top(target, cx)),
            None => {
                seiton_ui::scroll::glide_to("page-scroll", &self.scroll, 0.0, cx);
                // The page advances the glide as it draws; notify only the active cached view.
                match target {
                    Page::Home => self.home.update(cx, |_, cx| cx.notify()),
                    Page::Schedule => self.schedule.update(cx, |_, cx| cx.notify()),
                    Page::History => self.history.update(cx, |_, cx| cx.notify()),
                    Page::Statistics => self.statistics.update(cx, |_, cx| cx.notify()),
                    Page::Settings => self.settings.update(cx, |_, cx| cx.notify()),
                    Page::Torrents => self.torrents.update(cx, |_, cx| cx.notify()),
                    Page::Anime(_) => self.anime.update(cx, |_, cx| cx.notify()),
                    Page::NowPlaying => self.now_playing.update(cx, |_, cx| cx.notify()),
                    Page::Library | Page::AnimeList(_) | Page::Search | Page::Seasons => {}
                }
            }
        }
        cx.notify();
    }

    /// Where the collection list of `page` is scrolled, if `page` is one of the entity's.
    pub(crate) fn collection_scroll_top(&self, page: Page, cx: &App) -> Option<gpui::ListOffset> {
        self.collections.read(cx).scroll_top(page)
    }

    /// Search AniList for `text` on the Search page (NAV-05).
    pub(crate) fn run_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.collections.update(cx, |p, cx| p.run_search(text, cx));
    }

    /// Ctrl+Enter (SRCH-05): search this computer only.
    pub(crate) fn run_local_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.collections
            .update(cx, |p, cx| p.run_local_search(text, cx));
    }

    pub(crate) fn search_page_opened(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.collections
            .update(cx, |p, cx| p.search_page_opened(cx));
    }

    /// F5 on Search: search again.
    pub(crate) fn search_filters_changed(&mut self, cx: &mut Context<Self>) {
        self.collections
            .update(cx, |p, cx| p.search_filters_changed(cx));
    }

    /// Load the season shown; `force` fetches even when it is fresh (F5).
    pub(crate) fn load_season(&mut self, force: bool, cx: &mut Context<Self>) {
        self.collections
            .update(cx, |p, cx| p.load_season(force, cx));
    }

    /// The search box text changed: it filters the list and Seasons live, so their
    /// selection goes (#104). Search keeps its own until Enter.
    pub(crate) fn search_text_typed(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        if c == Collection::Search {
            return;
        }
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| {
                p.items.selection_mut(c).clear();
                cx.notify();
            }),
            None => self.pages.items.selection_mut(c).clear(),
        }
    }

    /// Set the focused item of the collection shown.
    pub(crate) fn set_shown_focus(&mut self, id: Option<AnimeId>, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| {
                p.selected = id;
                cx.notify();
            }),
            None => self.selected = id,
        }
    }

    /// Arrow keys (#104), on whichever view holds the collection shown.
    pub(crate) fn step_focus(&mut self, step: Step, extend: bool, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.step_focus(step, extend, cx)),
            None => ItemHost::step_focus(self, step, extend, cx),
        }
    }

    /// Space: toggle the focused item.
    pub(crate) fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.toggle_focus(cx)),
            None => ItemHost::toggle_focus(self, cx),
        }
    }

    /// Shift+F10 / the menu key: the context menu at the focused item.
    pub(crate) fn focus_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.focus_menu(window, cx)),
            None => ItemHost::focus_menu(self, window, cx),
        }
    }

    /// Esc: clear the shown collection's selection. True when there was one.
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) -> bool {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.clear_selection(cx)),
            None => ItemHost::clear_selection(self, cx),
        }
    }

    /// Ctrl+A in a collection (#104).
    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.select_all(cx)),
            None => ItemHost::select_all(self, cx),
        }
    }

    /// MEDIA-07: invert the selection among the items shown (the batch menu).
    pub(crate) fn invert_selection(&mut self, cx: &mut Context<Self>) {
        match self.shown_collection(cx) {
            Some(page) => page.update(cx, |p, cx| p.invert_selection(cx)),
            None => ItemHost::invert_selection(self, cx),
        }
    }
}
