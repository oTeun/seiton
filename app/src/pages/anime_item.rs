//! One set of click and selection rules for every anime card and row (#104, FEATURES.md
//! Decisions 14). A left click opens the anime page, or toggles the item while anything in
//! its collection is selected; Ctrl+click toggles, Shift+click selects a range; right click
//! opens the context menu; buttons inside an item stop propagation; double and middle clicks
//! mean nothing. Pages never write their own handlers: they call [`Shell::item_events`].
//!
//! Multi-selection lives per collection (Anime List, Search, Seasons, Library). On Home,
//! Schedule, Now Playing and History items are [`ItemScope::Plain`]: modified clicks open
//! too, because those pages have no batch bar. The keyboard follows the same rules: arrows
//! move a visible focus, Space toggles, Shift+arrows extend, Enter opens, Ctrl+A selects all,
//! Esc clears and Shift+F10 / the menu key opens the menu at the focused item.

use gpui::{
    ClickEvent, Context, Div, InteractiveElement as _, MouseButton, MouseDownEvent, Pixels, Point,
    Stateful, StatefulInteractiveElement as _, Styled as _,
};
use seiton_core::AnimeId;

use super::selection::{Click, Selection};
use crate::nav::Page;
use crate::shell::{ContextMenu, Shell};

/// A page whose items can be multi-selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    List,
    Search,
    Seasons,
    Library,
}

impl Collection {
    /// Its key for [`crate::shell::Shell::first_load`].
    pub fn surface(self) -> &'static str {
        match self {
            Collection::List => "list",
            Collection::Search => "search",
            Collection::Seasons => "seasons",
            Collection::Library => "library",
        }
    }

    /// The collection `page` shows, if any.
    pub fn of(page: Page) -> Option<Collection> {
        match page {
            Page::AnimeList(_) => Some(Collection::List),
            Page::Search => Some(Collection::Search),
            Page::Seasons => Some(Collection::Seasons),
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

/// Selection, displayed order and keyboard focus of every collection (in `PageState`).
#[derive(Default)]
pub struct Collections {
    selections: [Selection; 4],
    /// Ids as last drawn, for Shift ranges, Ctrl+A and the arrow keys.
    order: [Vec<AnimeId>; 4],
    /// Items per line as last drawn (1 in a table), for Up and Down.
    per_line: [usize; 4],
    /// The arrow keys moved the focus since the last click: draw the focus ring.
    pub keyboard: bool,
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
        self.per_line[c.index()] = per_line.max(1);
        if self.order[c.index()] != ids {
            self.selections[c.index()].retain(&ids);
            self.order[c.index()] = ids;
        }
    }

    pub fn order(&self, c: Collection) -> &[AnimeId] {
        &self.order[c.index()]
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

impl Shell {
    /// Attach the shared click rules (#104) to an anime card or row.
    pub(crate) fn item_events(
        el: Stateful<Div>,
        id: AnimeId,
        scope: ItemScope,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        el.cursor_pointer()
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.item_click(id, scope, ev, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.item_menu(id, scope, ev.position, cx);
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
        self.pages.items.keyboard = false;
        let ItemScope::In(c) = scope else {
            self.open_details(id, cx);
            return;
        };
        let order = self.pages.items.order(c).to_vec();
        let outcome = self
            .pages
            .items
            .selection_mut(c)
            .click(id, m.secondary(), m.shift, &order);
        self.selected = Some(id);
        match outcome {
            Click::Open => self.open_details(id, cx),
            Click::Selected => cx.notify(),
        }
    }

    /// The checkbox in an item: like Ctrl+click.
    pub(crate) fn item_check(&mut self, id: AnimeId, c: Collection, cx: &mut Context<Self>) {
        let order = self.pages.items.order(c).to_vec();
        self.pages
            .items
            .selection_mut(c)
            .click(id, true, false, &order);
        self.selected = Some(id);
        self.pages.items.keyboard = false;
        cx.notify();
    }

    /// Right click: the menu acts on the selection when the item is in it, else on the item
    /// alone (a selection it is not part of is dropped, as in Explorer).
    pub(crate) fn item_menu(
        &mut self,
        id: AnimeId,
        scope: ItemScope,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let ItemScope::In(c) = scope {
            let sel = self.pages.items.selection_mut(c);
            if !sel.contains(id) {
                sel.clear();
            }
        }
        self.open_menu(
            ContextMenu {
                anime: id,
                position,
            },
            cx,
        );
    }

    /// The collection the current page shows.
    pub(crate) fn current_collection(&self, cx: &Context<Self>) -> Option<Collection> {
        Collection::of(self.state.read(cx).page())
    }

    /// Whether `id` is highlighted in `c`: selected, or the item a menu or the keyboard
    /// acts on while nothing is selected.
    pub(crate) fn item_highlighted(&self, id: AnimeId, c: Collection) -> bool {
        let sel = self.pages.items.selection(c);
        sel.contains(id) || (sel.is_empty() && self.selected == Some(id) && self.menu.is_some())
    }

    /// Arrow keys (#104): move the focus, or extend the selection with Shift.
    pub(crate) fn step_focus(&mut self, step: Step, extend: bool, cx: &mut Context<Self>) {
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        let order = self.pages.items.order(c).to_vec();
        let per_line = self.pages.items.per_line(c);
        let current = self
            .selected
            .and_then(|id| order.iter().position(|&x| x == id));
        let Some(next) = step_index(current, order.len(), per_line, step) else {
            return;
        };
        let to = order[next];
        if extend {
            let from = current.map_or(to, |i| order[i]);
            self.pages.items.selection_mut(c).extend(from, to, &order);
        }
        self.selected = Some(to);
        self.pages.items.keyboard = true;
        self.reveal_focus(c, next, cx);
        cx.notify();
    }

    /// Space: toggle the focused item.
    pub(crate) fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        let (Some(c), Some(id)) = (self.current_collection(cx), self.selected) else {
            return;
        };
        if !self.pages.items.order(c).contains(&id) {
            return;
        }
        self.pages.items.selection_mut(c).toggle(id);
        self.pages.items.keyboard = true;
        cx.notify();
    }

    /// Shift+F10 / the menu key: the context menu at the focused item.
    pub(crate) fn focus_menu(&mut self, window: &gpui::Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let Some(c) = self.current_collection(cx) else {
            return;
        };
        let Some(i) = self.pages.items.order(c).iter().position(|&x| x == id) else {
            return;
        };
        let position = self
            .item_position(c, i)
            .unwrap_or_else(|| window.mouse_position());
        self.item_menu(id, ItemScope::In(c), position, cx);
    }

    /// Esc: clear the current collection's selection. True when there was one.
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.current_collection(cx) else {
            return false;
        };
        let sel = self.pages.items.selection_mut(c);
        if sel.is_empty() {
            return false;
        }
        sel.clear();
        cx.notify();
        true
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
        assert!(c.selection(Collection::Search).is_empty());
        assert_eq!(c.per_line(Collection::List), 1);
        c.clear_all();
        assert!(c.selection(Collection::List).is_empty());
    }
}
