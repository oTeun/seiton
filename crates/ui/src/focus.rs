//! Keyboard focus (issue #14): focusable controls with a visible focus ring, and focus
//! scopes for menus and dialogs.
//!
//! gpui does the low-level work: an element with an id and a `tab_index` gets its own
//! focus handle and joins the tab order, `focus_visible` styles apply only while the
//! keyboard is in use (a mouse click focuses without a ring), and Enter or Space on a
//! focused element fires its `on_click`.
//!
//! The recipes in this crate apply [`control`] or [`menu_item`] themselves, so every
//! button, toggle, tab, select and menu row the app gives an `.id(..)` is reachable with
//! Tab. A menu ([`crate::menu::popover_card`]) or dialog ([`crate::dialog::modal`]) is a
//! scope: on its first frame focus moves to its first control, the arrow keys move
//! inside a menu, Tab stays inside the innermost scope ([`tab`]), and when the scope
//! closes the app hands focus back to where it was ([`restore`]).

use std::rc::{Rc, Weak};

use gpui::{
    App, BoxShadow, ElementId, FocusHandle, Global, InteractiveElement, IntoElement, KeyBinding,
    KeyDownEvent, NoAction, Styled, WeakFocusHandle, Window, canvas, point, px,
};

use crate::theme::{Theme, wash};

/// Key context of a focusable control. Enter there clicks the control (see [`init`]).
pub const CONTROL: &str = "SeitonControl";
/// Key context of a menu or popover card.
pub const MENU: &str = "SeitonMenu";
/// Key context of a modal dialog.
pub const DIALOG: &str = "SeitonDialog";

/// Upper bound on tab stops visited while looking for one inside a scope.
const MAX_WALK: usize = 4096;

/// Install the scope registry and the control key bindings.
pub fn init(cx: &mut App) {
    cx.set_global(Scopes::default());
    // gpui turns Enter on a focused element into a click, but only when no key binding
    // takes the key first. Shadow page shortcuts on Enter (Open details) while a control
    // has focus; outside controls they work as before.
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some(CONTROL))]);
}

/// The ring drawn inside a control that has keyboard focus: 2 px of the accent, or 1.5 px
/// for rows that sit edge to edge (`thin`). Always inset: gpui paints an outer shadow under
/// the whole element, so a control without a fill would turn solid accent (UX.md A1).
pub fn ring(theme: &Theme, thin: bool) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: theme.focus_ring(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(if thin { 1.5 } else { 2.0 }),
        inset: true,
    }]
}

/// Make `el` a keyboard control: a tab stop (once the caller gives it an `.id(..)`)
/// with the focus ring while it has keyboard focus.
pub fn control<E: InteractiveElement>(el: E, theme: &Theme) -> E {
    let ring = ring(theme, false);
    el.tab_index(0)
        .key_context(CONTROL)
        .focus_visible(move |s| s.shadow(ring))
}

/// [`control`] for a menu row: the hover wash plus an inset ring.
pub fn menu_item<E: InteractiveElement>(el: E, theme: &Theme) -> E {
    let (ring, text) = (ring(theme, true), theme.text);
    el.tab_index(0)
        .key_context(CONTROL)
        .focus_visible(move |s| s.bg(wash(0.08)).text_color(text).shadow(ring))
}

/// Whether keyboard focus is inside an element with key context `scope`.
pub fn in_scope(scope: &str, window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains(scope))
}

/// How many menu cards focus is inside: 2 in a submenu, which hangs off a row of its menu.
fn menu_depth(window: &Window) -> usize {
    let stack = window.context_stack();
    stack.iter().filter(|c| c.contains(MENU)).count()
}

/// Move focus to the next (or previous) tab stop inside `scope`, wrapping at its ends.
/// Returns false, leaving focus where it was, when the scope has no tab stop. Focus in a menu
/// stays in that card: not into its submenu, nor back out of one.
pub fn step(scope: &str, forward: bool, window: &mut Window, cx: &mut App) -> bool {
    match menu_depth(window) {
        depth if depth > 0 && scope == MENU => {
            step_to(|w| menu_depth(w) == depth, forward, window, cx)
        }
        _ => step_to(|w| in_scope(scope, w), forward, window, cx),
    }
}

/// Move focus from a menu row into the submenu open beside it; closing that one brings it back.
pub fn enter_submenu(window: &mut Window, cx: &mut App) {
    let from = window.focused(cx).map(|f| f.downgrade());
    let depth = menu_depth(window) + 1;
    if step_to(|w| menu_depth(w) == depth, true, window, cx)
        && let Some(scope) = cx.default_global::<Scopes>().0.last_mut()
    {
        scope.return_to = from;
    }
}

/// [`step`] to the next tab stop where `inside` holds.
fn step_to(
    inside: impl Fn(&Window) -> bool,
    forward: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let start = window.focused(cx);
    let mut first: Option<FocusHandle> = None;
    for _ in 0..MAX_WALK {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let Some(now) = window.focused(cx) else {
            break;
        };
        if inside(window) {
            return true;
        }
        // Back at the first stop seen: a full turn without finding the scope.
        if first.as_ref() == Some(&now) {
            break;
        }
        if first.is_none() {
            first = Some(now);
        }
    }
    if let Some(start) = start {
        window.focus(&start, cx);
    }
    false
}

/// Focus the first (or last) tab stop inside `scope` (Home/End in a menu).
fn edge(scope: &str, last: bool, window: &mut Window, cx: &mut App) {
    if !in_scope(scope, window) {
        if !step(scope, !last, window, cx) {
            return;
        }
        if !last {
            // Entering from outside lands on the first stop already.
            return;
        }
    }
    let depth = menu_depth(window);
    // Walk towards the edge until the next step would leave the scope.
    for _ in 0..MAX_WALK {
        let Some(here) = window.focused(cx) else {
            return;
        };
        if last {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        let wrapped = !in_scope(scope, window)
            || menu_depth(window) != depth
            || window.focused(cx).as_ref() == Some(&here);
        if wrapped {
            window.focus(&here, cx);
            return;
        }
    }
}

/// Arrow keys, Home and End inside a menu card (`on_key_down` of [`crate::menu::popover_card`]).
pub fn menu_keys(ev: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if ev.keystroke.modifiers.modified() {
        return;
    }
    match ev.keystroke.key.as_str() {
        "down" => {
            step(MENU, true, window, cx);
        }
        "up" => {
            step(MENU, false, window, cx);
        }
        "home" => edge(MENU, false, window, cx),
        "end" => edge(MENU, true, window, cx),
        _ => return,
    }
    cx.stop_propagation();
}

/// Tab / Shift+Tab: the next or previous control, kept inside the innermost open dialog
/// or menu.
pub fn tab(forward: bool, window: &mut Window, cx: &mut App) {
    if let Some(kind) = innermost(cx) {
        // A dialog never lets focus go behind it; a menu without controls (a calendar) does.
        if step(kind, forward, window, cx) || kind == DIALOG {
            return;
        }
    }
    if forward {
        window.focus_next(cx);
    } else {
        window.focus_prev(cx);
    }
}

/// The open menus and dialogs, oldest first.
#[derive(Default)]
struct Scopes(Vec<Scope>);

impl Global for Scopes {}

struct Scope {
    kind: &'static str,
    /// Dies with the scope's element state, i.e. the first frame it is not drawn.
    alive: Weak<()>,
    /// What had focus when the scope opened.
    return_to: Option<WeakFocusHandle>,
}

/// Kind of the most recently opened scope still on screen.
fn innermost(cx: &App) -> Option<&'static str> {
    cx.try_global::<Scopes>()?
        .0
        .iter()
        .rev()
        .find(|s| s.alive.strong_count() > 0)
        .map(|s| s.kind)
}

/// Whether a menu or popover card is on screen.
pub(crate) fn menu_open(cx: &App) -> bool {
    cx.try_global::<Scopes>().is_some_and(|scopes| {
        scopes
            .0
            .iter()
            .any(|s| s.kind == MENU && s.alive.strong_count() > 0)
    })
}

/// A zero-size child of a scope container. On the scope's first frame it registers the
/// scope and, after that frame is drawn, moves focus to the scope's first control unless
/// focus is already inside (a dialog that focuses its own field).
pub fn scope_marker(kind: &'static str) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            window.with_global_id(ElementId::from(kind), |id, window| {
                window.with_element_state(id, |token: Option<Rc<()>>, window| {
                    let token = token.unwrap_or_else(|| {
                        let token = Rc::new(());
                        open(kind, &token, window, cx);
                        token
                    });
                    ((), token)
                })
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
}

fn open(kind: &'static str, token: &Rc<()>, window: &mut Window, cx: &mut App) {
    let return_to = window.focused(cx).map(|f| f.downgrade());
    let scopes = cx.default_global::<Scopes>();
    // Scopes closed in earlier frames were handled by `restore` then.
    scopes.0.retain(|s| s.alive.strong_count() > 0);
    scopes.0.push(Scope {
        kind,
        alive: Rc::downgrade(token),
        return_to,
    });
    window.on_next_frame(move |window, cx| {
        if !in_scope(kind, window) {
            step(kind, true, window, cx);
        } else if kind == MENU && window.last_input_was_keyboard() {
            enter_submenu(window, cx);
        }
    });
}

/// Focus left the frame (the focused control was in a menu or dialog that closed, or was
/// removed). Hand it back to what had focus when the closed scope opened, if that is
/// still drawn inside `root`; false when there is nothing to return to.
pub fn restore(root: &FocusHandle, window: &mut Window, cx: &mut App) -> bool {
    let Some(scopes) = cx.try_global::<Scopes>() else {
        return false;
    };
    // Oldest first: when a dialog and the select inside it close together, the dialog's
    // opener is the one still on screen.
    let candidates: Vec<WeakFocusHandle> = scopes
        .0
        .iter()
        .filter(|s| s.alive.strong_count() == 0)
        .filter_map(|s| s.return_to.clone())
        .collect();
    cx.default_global::<Scopes>()
        .0
        .retain(|s| s.alive.strong_count() > 0);
    for weak in candidates {
        if let Some(handle) = weak.upgrade()
            && root.contains(&handle, window)
        {
            window.focus(&handle, cx);
            // This runs at the end of a draw, when `focus` asks for no other: show the ring.
            window.defer(cx, |window, _| window.refresh());
            return true;
        }
    }
    false
}
