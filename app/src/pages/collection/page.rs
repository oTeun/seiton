//! The collection pages as their own view (#302, as #126 did for Torrents). One entity draws
//! the Anime List, Search and Seasons: they share the filter bar, the item cache ([`Views`]),
//! selection and keyboard focus ([`Collections`]), the column menu and the card zoom, and only
//! one of them shows at a time. The [`Shell`] draws it with `.cached(...)`, so a hover, a
//! scroll or a selection on these pages draws only this view again, not the sidebar.
//!
//! What stays on the Shell, because other pages use it too: the anime context menu with its
//! batch submenus, the batch input dialog and the confirm dialogs, the global search box and
//! its text. The page asks for those with [`CollectionEvent`]s; the Shell hands it the search
//! box text and the open context menu before each draw ([`CollectionPage::sync_from_shell`]).

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ListOffset,
    ParentElement as _, PathPromptOptions, Pixels, Point, Render, ScrollHandle, SharedString,
    Styled as _, Window, div,
};
use gpui_base::input::InputState;
use seiton_core::{Anime, AnimeId};

use super::{Collection, Column, Views, tag_field};
use crate::nav::Page;
use crate::pages::anime_item::{Collections, ItemHost};
use crate::pages::list_actions::{BatchInput, MenuSub};
use crate::pages::search::SearchState;
use crate::pages::seasons::SeasonsState;
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// What the collection pages ask of the [`Shell`] (#302). Emitted rather than called, so the
/// page never updates the Shell while the Shell is updating it.
#[derive(Clone, Debug)]
pub enum CollectionEvent {
    /// Open the anime page.
    OpenDetails(AnimeId),
    /// Open the anime context menu; straight into `sub` when given (the batch bar).
    OpenMenu {
        menu: ContextMenu,
        sub: Option<MenuSub>,
    },
    /// The batch bar's Episode... dialog for these entries.
    OpenBatchInput(BatchInput, Vec<AnimeId>),
    /// Empty the global search box; `focus` puts the caret back in it (the field's x).
    ClearSearchBox { focus: bool },
    /// Search AniList for this text (Search's recent searches).
    SearchFor(String),
}

/// The Anime List, Search and Seasons pages (#111) as one view (#302).
pub struct CollectionPage {
    pub(crate) state: Entity<AppState>,
    /// The global search box (the Shell's), drawn in the toolbar (UX.md N4).
    pub(crate) search_box: Entity<InputState>,
    pub(crate) search: SearchState,
    pub(crate) seasons: SeasonsState,
    /// Anime whose inline score popover is open (LIST-07).
    pub(crate) score_open: Option<AnimeId>,
    /// Position of the column show/hide menu (LIST-02), when open.
    pub(crate) column_menu: Option<Point<Pixels>>,
    /// Column whose header was right-clicked (for Move left/right).
    pub(crate) column_target: Option<Column>,
    /// Selection, displayed order and keyboard focus of the three collections (#104).
    pub(crate) items: Collections,
    /// Query, view and scroll state of the collections (#111), and their item cache (#117).
    pub(crate) views: Views,
    /// Whether Anime List shows the secondary filter row.
    pub(crate) list_filters_open: bool,
    /// The Tags filter's field (#111).
    pub(crate) tag_input: Entity<InputState>,
    /// Ctrl+wheel / pinch travel not yet turned into a card size step (MOTION.md G2).
    pub(crate) zoom_travel: f32,
    /// The item keyboard actions and the context menu act on. Kept across page changes, so
    /// the list keeps its highlight on return (#98).
    pub(crate) selected: Option<AnimeId>,
    /// Which filter, sort or menu popover is open (by id), if any.
    pub(crate) select_open: Option<&'static str>,
    /// The rubber-band selection under way (MOTION.md G5).
    pub(crate) marquee: Option<super::marquee::Marquee>,
    /// A list position to put back once the list is rebuilt for this page (UX.md N3).
    pub(crate) list_restore: Option<(Page, ListOffset)>,
    /// The scroll of an empty collection (its notice is not a list).
    pub(crate) scroll: ScrollHandle,
    /// When each collection first drew: its cards stagger in only then (MOTION.md 4.11).
    first_paint: HashMap<&'static str, std::time::Instant>,
    /// The search box text, lowercased (LIST-08), as the Shell last handed it over.
    pub(crate) filter: SharedString,
    /// The anime whose context menu the Shell shows, as it last handed it over.
    menu_anime: Option<AnimeId>,
}

impl gpui::EventEmitter<CollectionEvent> for CollectionPage {}

impl CollectionPage {
    pub fn new(
        state: Entity<AppState>,
        search_box: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The list, library, settings and session live in `AppState`: any of them may have
        // changed, so the collections filter and sort again (#117). Hovers, scrolls and the
        // page's own changes draw again without this (#246 is the rest: list-only notifies).
        cx.observe(&state, |this, _, cx| {
            this.views.invalidate();
            cx.notify();
        })
        .detach();
        Self {
            state,
            search_box,
            search: SearchState::default(),
            seasons: SeasonsState::default(),
            score_open: None,
            column_menu: None,
            column_target: None,
            items: Collections::default(),
            views: Views::default(),
            list_filters_open: false,
            tag_input: tag_field(window, cx),
            zoom_travel: 0.0,
            selected: None,
            select_open: None,
            marquee: None,
            list_restore: None,
            scroll: ScrollHandle::new(),
            first_paint: HashMap::new(),
            filter: SharedString::default(),
            menu_anime: None,
        }
    }

    /// What the page reads from the Shell, set by the Shell before it draws the page. The
    /// page draws again only when one of them changed.
    pub(crate) fn sync_from_shell(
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

    /// Another page is shown. Overlays belong to the page they opened on, otherwise Esc
    /// closes one that is no longer drawn; the selection goes with the page (#104).
    pub(crate) fn page_changed(&mut self, cx: &mut Context<Self>) {
        self.score_open = None;
        self.column_menu = None;
        self.select_open = None;
        self.marquee = None;
        self.items.clear_all();
        cx.notify();
    }

    /// Esc (#14): the score popover, then the column menu. True when one closed.
    pub(crate) fn close_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.score_open.take().is_some() || self.column_menu.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Esc on an open filter, sort or menu popover only closes it (SRCH-02, #238).
    pub(crate) fn close_select(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.select_open.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    /// Outside-press handler for a floated select: closes whichever is open.
    pub(crate) fn dismiss_select(
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(|this, _, _, cx| {
            this.select_open = None;
            cx.notify();
        })
    }

    /// Open the Shell's context menu at `menu`, straight into `sub` when given.
    pub(crate) fn open_menu_at(
        &mut self,
        menu: ContextMenu,
        sub: Option<MenuSub>,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(menu.anime);
        self.score_open = None;
        cx.emit(CollectionEvent::OpenMenu { menu, sub });
        cx.notify();
    }

    /// Empty the global search box (the "Clear" fix of No anime match).
    pub(crate) fn clear_search_box(&mut self, cx: &mut Context<Self>) {
        cx.emit(CollectionEvent::ClearSearchBox { focus: false });
    }

    /// Search AniList for `text` (Search's recent searches): the box takes the text.
    pub(crate) fn search_for(&mut self, text: String, cx: &mut Context<Self>) {
        cx.emit(CollectionEvent::SearchFor(text));
    }

    /// Whether `surface` is in its first-load entrance: the first 700 ms after it first drew
    /// in this session (MOTION.md 4.11). Later visits, filters and sorts swap instantly.
    pub(crate) fn first_load(&mut self, surface: &'static str) -> bool {
        self.first_paint
            .entry(surface)
            .or_insert_with(std::time::Instant::now)
            .elapsed()
            < std::time::Duration::from_millis(700)
    }

    /// The sidebar's width at rest, for the content width (see `Shell::sidebar_rest_width`).
    pub(crate) fn sidebar_rest_width(&self, window: &Window, cx: &App) -> f32 {
        let s = self.state.read(cx);
        if s.sidebar_collapsed {
            0.0
        } else if Shell::narrow_window(window) {
            seiton_ui::theme::layout::RAIL_WIDTH
        } else {
            s.sidebar_width
        }
    }

    /// The sidebar lists the statuses with their counts, so the Anime List needs no tabs
    /// (UX.md N1).
    pub(crate) fn sidebar_shows_statuses(&self, window: &Window, cx: &App) -> bool {
        let s = self.state.read(cx);
        !s.sidebar_collapsed && s.list_expanded && !Shell::narrow_window(window)
    }

    /// The page's filter field (UX.md N4): the Shell's search box in this page's toolbar.
    pub(crate) fn page_filter_field(
        &self,
        theme: &seiton_ui::theme::Theme,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_search = self.state.read(cx).page() == Page::Search;
        crate::searchbox::filter_field(
            theme,
            &self.search_box,
            on_search,
            width,
            |_: &mut Self, _, cx| cx.emit(CollectionEvent::ClearSearchBox { focus: true }),
            cx,
        )
    }

    /// An anime of the search results or the season shown.
    pub(crate) fn page_anime(&self, id: AnimeId) -> Option<Anime> {
        self.search.anime(id).or_else(|| self.seasons.anime(id))
    }

    /// Whether `page` (a collection) shows `id`, for the keyboard actions (#98).
    pub(crate) fn lists(&self, page: Page, id: AnimeId) -> bool {
        match page {
            Page::AnimeList(_) => self.items.order(Collection::List).contains(&id),
            Page::Search => self.search.shows(id),
            Page::Seasons => self.seasons.anime(id).is_some(),
            _ => false,
        }
    }

    /// LIST-16: write the whole list as Markdown into a chosen folder.
    pub(crate) fn export_markdown(&mut self, cx: &mut Context<Self>) {
        self.select_open = None;
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Export Location".into()),
        });
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            state.update(cx, |s, cx| {
                let items: Vec<_> = s
                    .rows
                    .iter()
                    .map(|r| seiton_core::export::ExportItem {
                        title: r.title.to_string(),
                        status: r.entry.status,
                        progress: r.entry.progress,
                        total: r.anime.total_episodes(),
                    })
                    .collect();
                let path = dir.join(seiton_core::export::markdown_file_name(AppState::now()));
                match std::fs::write(&path, seiton_core::export::list_markdown(&items)) {
                    Ok(()) => s.flash(format!("Exported list to {}.", path.display()), false),
                    Err(e) => s.flash(
                        format!("Could not export list to {}: {e}", path.display()),
                        true,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl ItemHost for CollectionPage {
    fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    fn items(&self) -> &Collections {
        &self.items
    }

    fn items_mut(&mut self) -> &mut Collections {
        &mut self.items
    }

    fn focused_item(&self) -> Option<AnimeId> {
        self.selected
    }

    fn set_focused_item(&mut self, id: Option<AnimeId>) {
        self.selected = id;
    }

    fn menu_anime(&self) -> Option<AnimeId> {
        self.menu_anime
    }

    fn previews_blocked(&self) -> bool {
        self.menu_anime.is_some() || self.column_menu.is_some()
    }

    fn find_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.state
            .read(cx)
            .row(id)
            .map(|r| r.anime.clone())
            .or_else(|| self.page_anime(id))
    }

    fn open_item(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        cx.emit(CollectionEvent::OpenDetails(id));
    }

    fn open_item_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        self.open_menu_at(menu, None, cx);
    }

    fn reveal_item(&mut self, c: Collection, index: usize) {
        self.reveal_focus(c, index);
    }

    fn item_anchor(&self, c: Collection, index: usize) -> Option<Point<Pixels>> {
        self.item_position(c, index)
    }
}

impl Render for CollectionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.current_collection(cx) {
            Some(c) if c != Collection::Library => Some(self.collection_page(c, window, cx)),
            _ => None,
        };
        div()
            .id("collection-page")
            .size_full()
            .children(page)
            .children(self.render_column_menu(cx))
    }
}
