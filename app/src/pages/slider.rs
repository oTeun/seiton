//! Pointer tracking shared by the sliders: the anime page's progress, the colour picker and
//! the backdrop adjustments.
use gpui::{
    Bounds, Context, DispatchPhase, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Styled as _, WeakEntity, Window, canvas,
};
use std::cell::Cell;
use std::rc::Rc;

pub(super) type Slot = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Where `p` falls across `b`, 0..1, leaving `inset` px at each end.
pub(super) fn fraction(p: Pixels, b: Bounds<Pixels>, inset: f32) -> f32 {
    let w = (f32::from(b.size.width) - 2.0 * inset).max(1.0);
    ((f32::from(p - b.left()) - inset) / w).clamp(0.0, 1.0)
}

/// Records where its parent was laid out into `slot`, and while `dragging`, follows the
/// pointer anywhere in the window (calling `on` with `done` false) until the button comes
/// up (`done` true).
pub(super) fn drag_tracker<V: 'static>(
    slot: Slot,
    dragging: bool,
    view: WeakEntity<V>,
    on: fn(&mut V, Point<Pixels>, bool, &mut Window, &mut Context<V>),
) -> impl gpui::IntoElement {
    canvas(
        move |bounds, _, _| slot.set(Some(bounds)),
        move |_, _, window, _| {
            if !dragging {
                return;
            }
            let moved = view.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.pressed_button == Some(MouseButton::Left) {
                    let _ = moved.update(cx, |this, cx| on(this, ev.position, false, window, cx));
                }
            });
            let released = view.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    let _ = released.update(cx, |this, cx| on(this, ev.position, true, window, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}
