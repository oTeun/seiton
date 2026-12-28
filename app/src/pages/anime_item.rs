//! One set of click and selection rules for every anime card and row (#104, FEATURES.md
//! Decisions 14). A left click opens the anime page, or toggles the item while anything in
//! its collection is selected; Ctrl+click toggles, Shift+click selects a range; right click
//! opens the context menu; buttons inside an item stop propagation; double and middle clicks
//! mean nothing. Pages never write their own handlers: they call [`ItemHost::item_events`].
//!
//! Multi-selection lives per collection (Anime List, Browse, Library). On Home,
//! Schedule, Now Playing and History items are [`ItemScope::Plain`]: modified clicks open
//! too, because those pages have no batch bar. The keyboard follows the same rules: arrows
//! move a visible focus, Space toggles, Shift+arrows extend, Enter opens, Ctrl+A selects all,
//! Esc clears and Shift+F10 / the menu key opens the menu at the focused item.

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _, MouseButton,
    MouseClickEvent, MouseDownEvent, MouseUpEvent, Pixels, Point, Stateful,
    StatefulInteractiveElement as _, Styled as _,
};
use seiton_core::{Anime, AnimeId};

use super::selection::{Click, Selection};
use crate::anime_drag::{AnimeDrag, AnimeGhost, Dragged};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};
use crate::state::AppState;

/// A page whose items can be multi-selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    List,
    Browse,
    Library,
}

impl Collection {
    /// Its key for `first_load` (MOTION.md 4.11).
    pub fn surface(self) -> &'static str {
        match self {
            Collection::List => "list",
            Collection::Browse => "browse",
            Collection::Library => "library",
        }
    }

    /// The collection `page` shows, if any.
    pub fn of(page: Page) -> Option<Collection> {
        match page {
            Page::AnimeList(_) => Some(Collection::List),
            Page::Browse => Some(Collection::Browse),
            Page::Library => Some(Collection::Library),
            _ => None,
        }
    }

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// Where an item is shown: in a collection (with multi-selection) or on a plain page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemScope {
    In(Collection),
    /// Home, Schedule, Now Playing, History: Ctrl/Shift+click open like a plain click.
    Plain,
}

/// Selection, displayed order and keyboard focus of every collection. The Shell keeps one
/// for the Library, the collection page entity one for the Anime List and Browse.
pub struct Collections {
    selections: [Selection; 3],
    /// Ids as last drawn, for Shift ranges, Ctrl+A and the arrow keys.
    order: [std::rc::Rc<[AnimeId]>; 3],
    /// Items per line as last drawn (1 in a table), for Up and Down.
    per_line: [usize; 3],
    /// The arrow keys moved the focus since the last click: draw the focus ring.
    pub keyboard: bool,
}

impl Default for Collections {
    fn default() -> Self {
        Self {
            selections: Default::default(),
            order: std::array::from_fn(|_| std::rc::Rc::from([])),
            per_line: [0; 3],
            keyboard: false,
        }
    }
}

impl Collections {
    pub fn selection(&self, c: Collection) -> &Selection {
        &self.selections[c.index()]
    }

    pub fn selection_mut(&mut self, c: Collection) -> &mut Selection {
        &mut self.selections[c.index()]
    }

    /// Record what `c` shows, in order, and how many items share a line.
    /// A selection keeps only what is still shown once the items change.
    pub fn set_order(&mut self, c: Collection, ids: Vec<AnimeId>, per_line: usize) {
        self.set_order_rc(c, ids.into(), per_line);
    }

    /// [`Self::set_order`] from a shared `Rc<[AnimeId]>`, skipping slice comparison on cache hits.
    pub fn set_order_rc(&mut self, c: Collection, ids: std::rc::Rc<[AnimeId]>, per_line: usize) {
        let i = c.index();
        self.per_line[i] = per_line.max(1);
        if std::rc::Rc::ptr_eq(&self.order[i], &ids) {
            return;
        }
        if *self.order[i] != *ids {
            self.selections[i].retain(&ids);
        }
        self.order[i] = ids;
    }

    pub fn order(&self, c: Collection) -> &[AnimeId] {
        &self.order[c.index()]
    }

    pub fn order_rc(&self, c: Collection) -> std::rc::Rc<[AnimeId]> {
        self.order[c.index()].clone()
    }

    pub fn per_line(&self, c: Collection) -> usize {
        self.per_line[c.index()].max(1)
    }

    /// The selected ids of `c` in displayed order.
    pub fn selected(&self, c: Collection) -> Vec<AnimeId> {
        self.selection(c).in_order(self.order(c))
    }

    /// The page changed: every selection goes (#104).
    pub fn clear_all(&mut self) {
        for s in &mut self.selections {
            s.clear();
        }
        self.keyboard = false;
    }
}

/// Where the arrow keys move the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
}

/// The index the focus moves to from `current` among `len` items laid out `per_line` to a
/// line; stops at the ends. Without a focus, any step picks the first item.
pub fn step_index(
    current: Option<usize>,
    len: usize,
    per_line: usize,
    step: Step,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let Some(i) = current.filter(|i| *i <= last) else {
        return Some(0);
    };
    let per_line = per_line.max(1);
    Some(match step {
        Step::Left => i.saturating_sub(1),
        Step::Right => (i + 1).min(last),
        Step::Up => i.checked_sub(per_line).unwrap_or(i),
        Step::Down => (i + per_line).min(last).max(i),
    })
}

/// A view that draws anime items with the shared click and keyboard rules (#104): the
/// [`Shell`] (for the pages it draws itself, like the Library) and the page entities
/// (#299, #302). Each keeps its own [`Collections`] and focused item;
/// the rules below are written once against these accessors.
pub(crate) trait ItemHost: 'static + Sized {
    /// Items can be dragged onto a list status (NAV-13).
    const DRAGS_ITEMS: bool = true;

    fn app_state(&self) -> &Entity<AppState>;
    fn items(&self) -> &Collections;
    fn items_mut(&mut self) -> &mut Collections;
    /// The item keyboard actions and the context menu act on (`selected`).
    fn focused_item(&self) -> Option<AnimeId>;
    fn set_focused_item(&mut self, id: Option<AnimeId>);
    /// The anime whose context menu is open, if any.
    fn menu_anime(&self) -> Option<AnimeId>;
    /// A menu is open over the items: hover previews stay hidden.
    fn previews_blocked(&self) -> bool;
    /// Any anime the view knows (the list, results, the season, the anime page).
    fn find_anime(&self, id: AnimeId, cx: &App) -> Option<Anime>;
    /// Open the anime page of `id`.
    fn open_item(&mut self, id: AnimeId, cx: &mut Context<Self>);
    /// Open the anime context menu.
    fn open_item_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>);
    /// Scroll the line of item `index` of `c` into view (#104 arrow keys).
    fn reveal_item(&mut self, _c: Collection, _index: usize) {}
    /// Where Shift+F10 opens the menu of item `index`: inside its card or row, else `None`.
    fn item_anchor(&self, _c: Collection, _index: usize) -> Option<Point<Pixels>> {
        None
    }

    /// The collection the current page shows.
    fn current_collection(&self, cx: &App) -> Option<Collection> {
        Collection::of(self.app_state().read(cx).page())
    }

    /// Attach the shared click rules (#104) to an anime card or row.
    fn item_events(
        el: Stateful<Div>,
        id: AnimeId,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let el = if Self::DRAGS_ITEMS {
            Self::item_drag(el, id, scope, cx)
        } else {
            el
        };
        el.cursor_pointer()
            .on_click(cx.listener(move |this: &mut Self, ev: &ClickEvent, _, cx| {
                this.item_click(id, scope, ev, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this: &mut Self, ev: &MouseDownEvent, _, cx| {
                    this.item_menu(id, scope, ev.position, cx);
                }),
            )
    }

    /// Dragging an item takes it, or the selection it is part of, to a list status (NAV-13).
    fn item_drag(
        el: Stateful<Div>,
        id: AnimeId,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let host = cx.weak_entity();
        el.on_drag(AnimeDrag(id), move |_, grabbed, window, cx| {
            let from = window.mouse_position();
            let Some(host) = host.upgrade() else {
                return cx.new(|_| AnimeGhost::default());
            };
            let this = host.read(cx);
            let ids = match scope {
                ItemScope::In(c) if this.items().selection(c).contains(id) => {
                    this.items().selected(c)
                }
                _ => vec![id],
            };
            let animes: Vec<Anime> = ids
                .into_iter()
                .filter_map(|id| this.find_anime(id, cx))
                .collect();
            let state = this.app_state().clone();
            let cover = this
                .find_anime(id, cx)
                .and_then(|a| crate::posters::poster_for(&state, &a, cx));
            let ghost = AnimeGhost::new(cover, animes.len(), grabbed, from);
            state.update(cx, |s, cx| {
                s.dragged = Some(Dragged { animes, from });
                cx.notify();
            });
            cx.new(|_| ghost)
        })
        // A press that slips a few pixels is a drag to gpui and swallows the click: when it
        // ends where it began, it is the click it was meant to be.
        .on_drop(
            cx.listener(move |this: &mut Self, drag: &AnimeDrag, window, cx| {
                let at = window.mouse_position();
                let slipped = this
                    .app_state()
                    .read(cx)
                    .dragged
                    .as_ref()
                    .is_some_and(|d| drag.0 == id && !d.moved(at));
                if slipped {
                    let up = MouseUpEvent {
                        position: at,
                        modifiers: window.modifiers(),
                        ..Default::default()
                    };
                    let click = ClickEvent::Mouse(MouseClickEvent {
                        down: Default::default(),
                        up,
                    });
                    this.item_click(id, scope, &click, cx);
                }
            }),
        )
    }

    /// A left click (or Enter/Space on a focused item): open, or select with modifiers.
    fn item_click(
        &mut self,
        id: AnimeId,
        scope: ItemScope,
        ev: &ClickEvent,
        cx: &mut Context<Self>,
    ) {
        let m = ev.modifiers();
        self.items_mut().keyboard = false;
        let ItemScope::In(c) = scope else {
            self.open_item(id, cx);
            return;
        };
        let order = self.items().order(c).to_vec();
        let outcome = self
            .items_mut()
            .selection_mut(c)
            .click(id, m.secondary(), m.shift, &order);
        self.set_focused_item(Some(id));
        match outcome {
            Click::Open => self.open_item(id, cx),
            Click::Selected => cx.notify(),
        }
    }

    /// The checkbox in an item: like Ctrl+click.
    fn item_check(&mut self, id: AnimeId, c: Collection, cx: &mut Context<Self>) {
        let order = self.items().order(c).to_vec();
        self.items_mut()
            .selection_mut(c)
            .click(id, true, false, &order);
        self.set_focused_item(Some(id));
        self.items_mut().keyboard = false;
        cx.notify();
    }

    /// Right click: the menu acts on the selection when the item is in it, else on the item
    /// alone (a selection it is not part of is dropped, as in Explorer).
    fn item_menu(
        &mut self,
        id: AnimeId,
        scope: ItemScope,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let ItemScope::In(c) = scope {
            let sel = self.items_mut().selection_mut(c);
            if !sel.contains(id) {
                sel.clear();
            }
        }
        self.open_item_menu(
            ContextMenu {
                anime: id,
                episode: None,
                position,
            },
            cx,
        );
    }

    /// Whether `id` is highlighted in `c`: selected, or the item a menu or the keyboard
    /// acts on while nothing is selected.
    fn item_highlighted(&self, id: AnimeId, c: Collection) -> bool {
        let sel = self.items().selection(c);
        sel.contains(id)
            || (sel.is_empty() && self.focused_item() == Some(id) && self.menu_anime().is_some())
    }

    /// Arrow keys (#104): move the focus, or extend the selection with Shift.
    fn step_focus(&mut self, step: Step, extend: bool, cx: &mut Context<Self>) {
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        let order = self.items().order(c).to_vec();
        let per_line = self.items().per_line(c);
        let current = self
            .focused_item()
            .and_then(|id| order.iter().position(|&x| x == id));
        let Some(next) = step_index(current, order.len(), per_line, step) else {
            return;
        };
        let to = order[next];
        if extend {
            let from = current.map_or(to, |i| order[i]);
            self.items_mut().selection_mut(c).extend(from, to, &order);
        }
        self.set_focused_item(Some(to));
        self.items_mut().keyboard = true;
        self.reveal_item(c, next);
        cx.notify();
    }

    /// Space: toggle the focused item.
    fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        let (Some(c), Some(id)) = (self.current_collection(cx), self.focused_item()) else {
            return;
        };
        if !self.items().order(c).contains(&id) {
            return;
        }
        self.items_mut().selection_mut(c).toggle(id);
        self.items_mut().keyboard = true;
        cx.notify();
    }

    /// Shift+F10 / the menu key: the context menu at the focused item.
    fn focus_menu(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        let Some(id) = self.focused_item() else {
            return;
        };
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        let Some(i) = self.items().order(c).iter().position(|&x| x == id) else {
            return;
        };
        let position = self
            .item_anchor(c, i)
            .unwrap_or_else(|| window.mouse_position());
        self.item_menu(id, ItemScope::In(c), position, cx);
    }

    /// Esc: clear the current collection's selection. True when there was one.
    fn clear_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.current_collection(cx) else {
            return false;
        };
        let sel = self.items_mut().selection_mut(c);
        if sel.is_empty() {
            return false;
        }
        sel.clear();
        cx.notify();
        true
    }

    /// Ctrl+A in a collection (#104).
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        let order = self.items().order(c).to_vec();
        if order.is_empty() {
            return;
        }
        self.items_mut().selection_mut(c).select_all(&order);
        if self.focused_item().is_none_or(|id| !order.contains(&id)) {
            self.set_focused_item(order.first().copied());
        }
        cx.notify();
    }

    /// The selected ids of the current collection in displayed order.
    fn collection_selected(&self, cx: &App) -> Vec<AnimeId> {
        self.current_collection(cx)
            .map(|c| self.items().selected(c))
            .unwrap_or_default()
    }
}

impl ItemHost for Shell {
    fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }

    fn items(&self) -> &Collections {
        &self.pages.items
    }

    fn items_mut(&mut self) -> &mut Collections {
        &mut self.pages.items
    }

    fn focused_item(&self) -> Option<AnimeId> {
        self.selected
    }

    fn set_focused_item(&mut self, id: Option<AnimeId>) {
        self.selected = id;
    }

    fn menu_anime(&self) -> Option<AnimeId> {
        self.menu.as_ref().map(|m| m.anime)
    }

    fn previews_blocked(&self) -> bool {
        self.menu.is_some()
    }

    fn find_anime(&self, id: AnimeId, cx: &App) -> Option<Anime> {
        self.shell_anime(id, cx)
    }

    fn open_item(&mut self, id: AnimeId, cx: &mut Context<Self>) {
        self.open_details(id, cx);
    }

    fn open_item_menu(&mut self, menu: ContextMenu, cx: &mut Context<Self>) {
        self.open_menu(menu, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_move_in_a_grid_and_stop_at_the_ends() {
        // 10 cards, 4 to a line.
        assert_eq!(step_index(None, 10, 4, Step::Down), Some(0));
        assert_eq!(step_index(Some(0), 10, 4, Step::Right), Some(1));
        assert_eq!(step_index(Some(0), 10, 4, Step::Left), Some(0));
        assert_eq!(step_index(Some(1), 10, 4, Step::Down), Some(5));
        assert_eq!(step_index(Some(5), 10, 4, Step::Up), Some(1));
        assert_eq!(step_index(Some(1), 10, 4, Step::Up), Some(1));
        // The last line is short: Down lands on the last item.
        assert_eq!(step_index(Some(7), 10, 4, Step::Down), Some(9));
        assert_eq!(step_index(Some(9), 10, 4, Step::Right), Some(9));
        // A table is one item per line; a focus that was filtered out restarts at the top.
        assert_eq!(step_index(Some(3), 10, 1, Step::Down), Some(4));
        assert_eq!(step_index(Some(42), 10, 1, Step::Down), Some(0));
        assert_eq!(step_index(None, 0, 1, Step::Down), None);
    }

    #[test]
    fn collections_keep_their_own_selection() {
        let mut c = Collections::default();
        let order = vec![AnimeId(1), AnimeId(2), AnimeId(3)];
        c.set_order(Collection::List, order.clone(), 0);
        c.selection_mut(Collection::List)
            .click(AnimeId(2), true, false, &order);
        assert_eq!(c.selected(Collection::List), vec![AnimeId(2)]);
        assert!(c.selection(Collection::Browse).is_empty());
        assert_eq!(c.per_line(Collection::List), 1);
        c.clear_all();
        assert!(c.selection(Collection::List).is_empty());
    }
}
