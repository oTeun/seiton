//! Popover cards, menu rows and the select/dropdown recipes (UI-07).

use std::cell::Cell;
use std::rc::Rc;

use crate::cut_text::cut_text;
use crate::typography::ui_size;
use gpui::{
    Anchor, AnyElement, App, Bounds, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    MouseDownEvent, ParentElement as _, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, canvas, deferred, div, point,
    prelude::FluentBuilder as _, px,
};

use crate::focus;
use crate::frost::frosted;
use crate::icons::{Icon, icon};
use crate::theme::{Theme, hairline, layout, wash};

/// The floating-menu surface: 1 px border, radius 12, inset 4, frosted.
/// Pass the result through [`float`] (or [`crate::frost::frosted`]) when mounting.
///
/// The card is a keyboard menu scope (issue #14): when it opens, focus moves to its
/// first row; Up/Down, Home and End move between rows, Tab stays inside, and focus
/// returns to the opener when it closes (the app wires Esc to closing it).
pub fn popover_card(theme: &Theme) -> Div {
    div()
        .key_context(focus::MENU)
        .on_key_down(focus::menu_keys)
        .child(focus::scope_marker(focus::MENU))
        .border_1()
        .border_color(theme.float_border())
        .rounded(px(layout::CARD_RADIUS))
        .bg(theme.float_bg())
        .shadow(theme.float_shadow())
        .p(px(layout::CARD_INSET))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .overflow_hidden()
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
}

/// Mount `card` as a floating layer whose top-left sits `offset_y` px below the
/// top-left of its parent (pass the trigger's height plus a gap), above everything
/// else, with the frosted backdrop and menu entrance.
///
/// While open, a transparent window-sized scrim sits between the card and the
/// page: a press anywhere outside the card calls `dismiss` and goes no further
/// (so pressing the trigger again closes instead of closing and reopening), and
/// hover, clicks and wheel never reach the rows underneath.
pub fn float(
    id: impl Into<ElementId>,
    card: Div,
    offset_y: f32,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    float_at(1, id, card, offset_y, dismiss)
}

/// [`float`] at an explicit deferred `priority`, e.g. above modal dialogs.
pub fn float_at(
    priority: usize,
    id: impl Into<ElementId>,
    card: Div,
    offset_y: f32,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    let scrim = anchored().position(point(px(0.0), px(0.0))).child(
        div()
            .id("menu-scrim")
            .size(px(SCRIM_SIZE))
            .occlude()
            .on_any_mouse_down(move |ev, window, cx| {
                cx.stop_propagation();
                dismiss(ev, window, cx);
            }),
    );
    let card = anchored()
        .anchor(Anchor::TopLeft)
        .offset(point(px(0.0), px(offset_y)))
        .snap_to_window_with_margin(px(8.0))
        .child(crate::motion::menu_in(
            id,
            div()
                .occlude()
                // A press inside must not reach the row or page that owns the menu.
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .child(frosted(layout::CARD_RADIUS, card)),
        ));
    // Pinned to the parent's top-left: as a plain child the layer would sit wherever the
    // layout puts it after the trigger (below it in a column, beside it in a row), adding
    // the trigger's height or width to `offset_y`.
    div()
        .absolute()
        .top_0()
        .left_0()
        .child(
            deferred(div().child(scrim).child(card))
                .priority(priority)
                .into_any_element(),
        )
        .into_any_element()
}

/// Like [`float`], opening upward above its parent (`gap` px above the trigger's top edge)
/// so controls near the bottom of the window stay uncovered.
pub fn float_above(
    id: impl Into<ElementId>,
    card: Div,
    gap: f32,
    align_right: bool,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = id.into();
    let scrim = anchored().position(point(px(0.0), px(0.0))).child(
        div()
            .id("menu-scrim")
            .size(px(SCRIM_SIZE))
            .occlude()
            .on_any_mouse_down(move |ev, window, cx| {
                cx.stop_propagation();
                dismiss(ev, window, cx);
            }),
    );
    let anchor = if align_right {
        Anchor::BottomRight
    } else {
        Anchor::BottomLeft
    };
    let card = anchored()
        .anchor(anchor)
        .offset(point(px(0.0), px(-gap)))
        .snap_to_window_with_margin(px(layout::SPACE_SM))
        .child(crate::motion::menu_in(
            id,
            div()
                .occlude()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .child(frosted(layout::CARD_RADIUS, card)),
        ));
    let pin = div().absolute().top_0();
    let pin = if align_right {
        pin.right_0()
    } else {
        pin.left_0()
    };
    pin.child(
        deferred(div().child(scrim).child(card))
            .priority(1)
            .into_any_element(),
    )
    .into_any_element()
}

/// Where a menu card was last drawn. Submenus are placed beside it, and presses inside it are
/// not outside the menu.
pub type CardBounds = Rc<Cell<Bounds<Pixels>>>;

/// `card` frosted, with its place on screen kept in `bounds`.
pub fn measured_card(card: Div, bounds: &CardBounds) -> Div {
    let bounds = bounds.clone();
    div()
        .relative()
        .child(frosted(layout::CARD_RADIUS, card))
        .child(
            canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
}

/// Space between a menu and its submenu.
const SUBMENU_GAP: f32 = 4.0;
/// How far a menu row sits inside its card: the border and the inset.
const ROW_INSET: f32 = 1.0 + layout::CARD_INSET;

/// The left edge of a submenu `width` wide beside the card at `menu`: on its right, or on its
/// left without room there. From a card that went left itself (`leftward`) it goes on left.
fn submenu_left(menu: Bounds<Pixels>, width: f32, leftward: bool, viewport: f32) -> f32 {
    let right = f32::from(menu.right()) + SUBMENU_GAP;
    let left = f32::from(menu.left()) - SUBMENU_GAP - width;
    if left >= 0.0 && (leftward || right + width > viewport) {
        left
    } else {
        right
    }
}

/// Mount `card`, `width` wide, as the submenu of the menu row this is a child of, their first
/// rows level. `cards` are the open cards: the row's own last but one, then this one's.
pub fn submenu(
    id: impl Into<ElementId>,
    card: Div,
    width: f32,
    cards: &[CardBounds],
    window: &Window,
) -> Div {
    let [before @ .., menu, own] = cards else {
        return div();
    };
    let menu = menu.get();
    let leftward = before.last().is_some_and(|b| menu.left() < b.get().left());
    let viewport = f32::from(window.viewport_size().width);
    let left = px(submenu_left(menu, width, leftward, viewport));
    let card = anchored()
        .anchor(Anchor::TopLeft)
        .offset(point(left - menu.left() - px(ROW_INSET), px(-ROW_INSET)))
        .snap_to_window_with_margin(px(8.0))
        .child(crate::motion::menu_in(
            id,
            measured_card(card.w(px(width)), own).occlude(),
        ));
    div()
        .absolute()
        .top_0()
        .left_0()
        .child(deferred(card).priority(1))
}

/// Whether the pointer, last on the submenu's row at `from`, is on its way to the submenu at
/// `target`: inside the triangle between `from` and the submenu's near edge. The rows it
/// crosses then leave the submenu open.
pub fn heading_to(from: Point<Pixels>, at: Point<Pixels>, target: Bounds<Pixels>) -> bool {
    let near = if from.x <= target.left() {
        target.left()
    } else if from.x >= target.right() {
        target.right()
    } else {
        return false;
    };
    let t = f32::from(at.x - from.x) / f32::from(near - from.x);
    if !(t > 0.0 && t <= 1.0) {
        return false;
    }
    let edge = |y: Pixels| from.y + (y - from.y) * t;
    let slack = px(AIM_SLACK);
    (edge(target.top()) - slack..=edge(target.bottom()) + slack).contains(&at.y)
}

/// How far outside the triangle still counts, in px: a hand is not a ruler.
const AIM_SLACK: f32 = 6.0;

/// Larger than any window; the scrim snaps to the window origin and overhangs.
const SCRIM_SIZE: f32 = 16384.0;

/// The scrolling option list inside a select card, for lists that can outgrow
/// the window (scores, years). `id` must be unique while open.
pub fn menu_list(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(2.0))
        .max_h(px(320.0))
        .overflow_y_scroll()
}

/// One menu row (gap 10, px 8, py 6, radius 7, 13 px). `active` paints the
/// selected wash; otherwise hover does. The caller adds `.id(..)` and click, which
/// makes the row a keyboard control ([`focus::menu_item`]).
pub fn menu_row(theme: &Theme, active: bool) -> Div {
    menu_row_toned(theme, active, theme.text)
}

/// [`menu_row`] for a destructive item (Remove, Delete…): danger text that stays danger on
/// hover, with its icon (#348).
pub fn menu_row_danger(theme: &Theme) -> Div {
    menu_row_toned(theme, false, theme.danger)
}

fn menu_row_toned(theme: &Theme, active: bool, text: Hsla) -> Div {
    focus::menu_item(div(), theme)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(layout::MENU_ITEM_RADIUS))
        .text_size(ui_size(layout::TEXT_BODY))
        .cursor_pointer()
        .text_color(if active { text } else { text.opacity(0.9) })
        .relative()
        .when(active, |el| el.bg(theme.selected_bg()))
        .when(!active, |el| {
            el.child(crate::hover::wash_layer(
                "wash",
                wash(0.08),
                wash(0.12),
                layout::MENU_ITEM_RADIUS,
            ))
            .hover(move |s| s.text_color(text))
        })
}

/// Small sentence-case section heading inside a menu.
pub fn menu_heading(theme: &Theme, label: &str) -> Div {
    div()
        .px(px(8.0))
        .pb(px(4.0))
        .pt(px(6.0))
        .text_size(ui_size(layout::TEXT_SMALL))
        .text_color(theme.text_faint)
        .child(SharedString::from(label.to_string()))
}

/// Uppercase with hair-space tracking; gpui has no letter-spacing at this rev.
pub fn tracked_upper(label: &str) -> String {
    let mut out = String::with_capacity(label.len() * 4);
    for (i, ch) in label.to_uppercase().chars().enumerate() {
        if i > 0 {
            out.push('\u{200A}');
        }
        out.push(ch);
    }
    out
}

/// Full-bleed hairline between menu sections.
pub fn menu_separator() -> Div {
    div()
        .h(px(1.0))
        .mx(px(-layout::CARD_INSET))
        .my(px(2.0))
        .bg(hairline(0.07))
}

/// The closed state of a select: label, chevron, field chrome. `open` brightens
/// the border. The caller wires `.id(..)`, click, and mounts [`float`] as a
/// child of a `relative` wrapper when open.
pub fn select_trigger(theme: &Theme, label: impl Into<SharedString>, open: bool) -> Div {
    field_trigger(theme, cut_text(label), open, Icon::ChevronDown)
}

/// [`select_trigger`] for a score, whose smileys are icons.
pub fn score_trigger(theme: &Theme, score: impl Into<SharedString>, open: bool) -> Div {
    let label = crate::score::score_text(theme, score);
    field_trigger(theme, label, open, Icon::ChevronDown)
}

/// A colour field (#161): a swatch of `colour` and its `hex`, opening a picker.
pub fn colour_trigger(
    theme: &Theme,
    colour: Hsla,
    hex: impl Into<SharedString>,
    open: bool,
) -> Div {
    let label = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .size(px(16.0))
                .rounded_full()
                .border_1()
                .border_color(hairline(0.2))
                .bg(colour),
        )
        .child(hex.into());
    field_trigger(theme, label, open, Icon::ChevronDown)
}

/// A date picker field: like [`select_trigger`] with a calendar glyph.
pub fn date_trigger(theme: &Theme, label: impl Into<SharedString>, open: bool) -> Div {
    field_trigger(theme, cut_text(label), open, Icon::Calendar)
}

fn field_trigger(theme: &Theme, label: impl IntoElement, open: bool, glyph: Icon) -> Div {
    focus::control(div(), theme)
        .h(ui_size(layout::CONTROL_H))
        .overflow_hidden()
        .px(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .rounded(px(layout::CONTROL_RADIUS))
        .border_1()
        .border_color(if open {
            theme.border_strong
        } else {
            hairline(0.08)
        })
        .bg(crate::theme::ink(0.04))
        .relative()
        .child(crate::hover::wash_layer(
            "wash",
            wash(0.04),
            wash(0.08),
            8.0,
        ))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
        .cursor_pointer()
        // A long label (a font family, a feed name) ends in an ellipsis, not a second line.
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            icon(glyph)
                .flex_none()
                .size(px(14.0))
                .text_color(theme.text_muted),
        )
}

/// A select option row: label plus a check mark when `selected`.
pub fn select_row(theme: &Theme, label: impl IntoElement, selected: bool) -> Div {
    menu_row(theme, selected)
        .justify_between()
        .child(label)
        .when(selected, |el| {
            el.child(icon(Icon::Check).size(px(14.0)).text_color(theme.accent))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn card(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_submenu_opens_where_it_fits() {
        let left = |x, leftward| submenu_left(card(x, 50.0, 220.0, 300.0), 200.0, leftward, 1000.0);
        assert_eq!(left(100.0, false), 324.0);
        assert_eq!(left(772.0, false), 568.0);
        // A submenu that went left goes on left, off the first menu.
        assert_eq!(left(500.0, true), 296.0);
        // Without room on either side it stays on the right.
        let narrow = card(50.0, 50.0, 220.0, 300.0);
        assert_eq!(submenu_left(narrow, 200.0, false, 400.0), 274.0);
    }

    #[test]
    fn the_triangle_keeps_a_submenu_open() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let from = at(100.0, 110.0);
        let right = card(220.0, 100.0, 180.0, 200.0);
        // Down and right, over the next rows.
        assert!(heading_to(from, at(160.0, 180.0), right));
        // Straight down, back, and too steep.
        assert!(!heading_to(from, at(100.0, 150.0), right));
        assert!(!heading_to(from, at(80.0, 115.0), right));
        assert!(!heading_to(from, at(120.0, 190.0), right));
        let left = card(-200.0, 100.0, 180.0, 200.0);
        assert!(heading_to(from, at(40.0, 160.0), left));
        assert!(!heading_to(from, at(160.0, 160.0), left));
    }
}
