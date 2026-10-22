//! Thin auto-fading scrollbars (gpui-base), scroll containers (UI-08) and smooth wheel
//! scrolling (MOTION.md 3.4).

use std::collections::HashMap;

use gpui::{
    App, DispatchPhase, Div, Global, HitboxBehavior, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollDelta, ScrollHandle, ScrollWheelEvent,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use gpui_base::Scrollbar;

use crate::frost::edge_faded;
use crate::motion::Spring;

/// A vertically scrolling column: content in `body`, an overlay thin scrollbar,
/// and the top/bottom edge fade wherever content overflows. `id` must be unique.
/// Mouse-wheel notches glide instead of jumping a line height each (MOTION.md 3.4).
pub fn scroll_column(id: &'static str, handle: &ScrollHandle, body: Div) -> Div {
    div()
        .relative()
        .size_full()
        .child(edge_faded(
            handle,
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(body),
        ))
        .child(smooth_wheel(id, handle.clone()))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(2.0))
                .child(Scrollbar::vertical(handle)),
        )
}

/// Running glides by scroll container id.
#[derive(Default)]
struct Glides {
    by_id: HashMap<&'static str, Spring>,
}

impl Global for Glides {}

/// How a glide feels: settles in about 200 ms without overshooting.
const GLIDE_RESPONSE: f32 = 0.24;

/// Smoothly scroll the container `id` (tracked by `handle`) to the vertical offset `y`
/// (0 is the top; further down is more negative, as in gpui). The caller redraws.
pub fn glide_to(id: &'static str, handle: &ScrollHandle, y: f32, cx: &mut App) {
    let current = f32::from(handle.offset().y);
    let max = f32::from(handle.max_offset().y).max(0.0);
    let spring = cx
        .default_global::<Glides>()
        .by_id
        .entry(id)
        .or_insert_with(|| Spring::new(current, GLIDE_RESPONSE, 1.0));
    spring.set_target(y.clamp(-max, 0.0));
}

/// A layer over a scroll container that turns mouse-wheel notches (line deltas) into a
/// glide and advances any running glide each frame. Touchpads already send smooth pixel
/// deltas and pass through, as do Shift+wheel (horizontal) and Ctrl+wheel (zoom).
fn smooth_wheel(id: &'static str, handle: ScrollHandle) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window: &mut Window, cx: &mut App| {
            let reduced = cx.reduce_motion();
            let glides = cx.default_global::<Glides>();
            if let Some(spring) = glides.by_id.get_mut(id) {
                let (y, moving) = spring.tick(reduced);
                let mut offset = handle.offset();
                offset.y = px(y);
                handle.set_offset(offset);
                if moving {
                    window.request_animation_frame();
                } else {
                    glides.by_id.remove(id);
                }
            }
            let view = window.current_view();
            let wheel_handle = handle.clone();
            window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.is_hovered(window) {
                    return;
                }
                let ScrollDelta::Lines(lines) = ev.delta else {
                    // A touchpad took over: it owns the offset now.
                    cx.default_global::<Glides>().by_id.remove(id);
                    return;
                };
                let m = ev.modifiers;
                if lines.y == 0.0 || lines.x != 0.0 || m.shift || m.control || m.platform {
                    return;
                }
                if cx.reduce_motion() {
                    return;
                }
                let max = f32::from(wheel_handle.max_offset().y).max(0.0);
                if max <= 0.0 {
                    return;
                }
                cx.stop_propagation();
                let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
                let current = f32::from(wheel_handle.offset().y);
                let glides = cx.default_global::<Glides>();
                let spring = glides
                    .by_id
                    .entry(id)
                    .or_insert_with(|| Spring::new(current, GLIDE_RESPONSE, 1.0));
                let target = (spring.target + dy).clamp(-max, 0.0);
                spring.set_target(target);
                cx.notify(view);
            });
        },
    )
    .absolute()
    .inset_0()
}
