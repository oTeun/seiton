//! Thin auto-fading scrollbars (gpui-base), scroll containers (UI-08) and smooth wheel
//! scrolling (MOTION.md 3.4).

use std::collections::HashMap;

use gpui::{
    App, Bounds, DispatchPhase, Div, Edges, Element, ElementId, Global, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId, ListState,
    ParentElement as _, Pixels, Position, ScrollDelta, ScrollHandle, ScrollWheelEvent,
    StatefulInteractiveElement as _, Style, Styled as _, Window, div, px,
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

/// Something [`smooth_wheel`] can scroll: a div's [`ScrollHandle`] or a list's
/// [`ListState`]. Offsets are gpui's: 0 at the top, more negative further down.
pub trait Glidable: Clone + 'static {
    fn offset_y(&self) -> f32;
    /// How far it can scroll (positive).
    fn max_y(&self) -> f32;
    fn set_offset_y(&self, y: f32);
}

impl Glidable for ScrollHandle {
    fn offset_y(&self) -> f32 {
        f32::from(self.offset().y)
    }
    fn max_y(&self) -> f32 {
        f32::from(self.max_offset().y).max(0.0)
    }
    fn set_offset_y(&self, y: f32) {
        let mut offset = self.offset();
        offset.y = px(y);
        self.set_offset(offset);
    }
}

impl Glidable for ListState {
    fn offset_y(&self) -> f32 {
        f32::from(self.scroll_px_offset_for_scrollbar().y)
    }
    fn max_y(&self) -> f32 {
        f32::from(self.max_offset_for_scrollbar().y).max(0.0)
    }
    fn set_offset_y(&self, y: f32) {
        self.set_offset_from_scrollbar(gpui::point(px(0.0), px(y)));
    }
}

/// A div's horizontal scroll as a [`Glidable`] (shelves): `offset_y` is the x offset.
#[derive(Clone)]
pub struct Sideways(pub ScrollHandle);

impl Glidable for Sideways {
    fn offset_y(&self) -> f32 {
        f32::from(self.0.offset().x)
    }
    fn max_y(&self) -> f32 {
        f32::from(self.0.max_offset().x).max(0.0)
    }
    fn set_offset_y(&self, x: f32) {
        let mut offset = self.0.offset();
        offset.x = px(x);
        self.0.set_offset(offset);
    }
}

/// Advances a glide started with [`glide_to`] without taking the wheel: for containers
/// that scroll only from buttons (shelf arrows).
pub fn glide_layer(id: &'static str, handle: impl Glidable) -> impl IntoElement {
    GlideLayer {
        id,
        handle,
        capture_wheel: false,
    }
}

/// Move the glide of `id` one frame on.
fn tick(id: &'static str, handle: &impl Glidable, window: &mut Window, cx: &mut App) {
    let reduced = cx.reduce_motion();
    let glides = cx.default_global::<Glides>();
    if let Some(spring) = glides.by_id.get_mut(id) {
        let (y, moving) = spring.tick(reduced);
        handle.set_offset_y(y);
        if moving {
            window.request_animation_frame();
        } else {
            glides.by_id.remove(id);
        }
    }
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
pub fn glide_to(id: &'static str, handle: &impl Glidable, y: f32, cx: &mut App) {
    let current = handle.offset_y();
    let max = handle.max_y();
    let spring = cx
        .default_global::<Glides>()
        .by_id
        .entry(id)
        .or_insert_with(|| Spring::new(current, GLIDE_RESPONSE, 1.0));
    spring.set_target(y.clamp(-max, 0.0));
}

/// Stop every running glide (the page changed under it).
pub fn stop_glides(cx: &mut App) {
    cx.default_global::<Glides>().by_id.clear();
}

/// A layer over a scroll container that turns mouse-wheel notches (line deltas) into a
/// glide and advances any running glide each frame. Touchpads already send smooth pixel
/// deltas and pass through, as do Shift+wheel (horizontal) and Ctrl+wheel (zoom).
/// [`scroll_column`] has one; put one over a [`gpui::list`] as its last child.
pub fn smooth_wheel(id: &'static str, handle: impl Glidable) -> impl IntoElement {
    GlideLayer {
        id,
        handle,
        capture_wheel: true,
    }
}

/// Advances a glide during `request_layout` — before sibling scroll containers, virtualized
/// lists, and scrollbars run `prepaint` — so content and scrollbar always read the new offset
/// on the same frame without a 1-frame lag or a dropped settle frame.
struct GlideLayer<H> {
    id: &'static str,
    handle: H,
    capture_wheel: bool,
}

impl<H: Glidable> Element for GlideLayer<H> {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        tick(self.id, &self.handle, window, cx);
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.0).into()),
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<Hitbox> {
        self.capture_wheel
            .then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let Some(hitbox) = hitbox.clone() else {
            return;
        };
        let id = self.id;
        let view = window.current_view();
        let wheel_handle = self.handle.clone();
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
            let max = wheel_handle.max_y();
            if max <= 0.0 {
                return;
            }
            cx.stop_propagation();
            let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
            let current = wheel_handle.offset_y();
            let glides = cx.default_global::<Glides>();
            let spring = glides
                .by_id
                .entry(id)
                .or_insert_with(|| Spring::new(current, GLIDE_RESPONSE, 1.0));
            let target = (spring.target + dy).clamp(-max, 0.0);
            spring.set_target(target);
            cx.notify(view);
        });
    }
}

impl<H: Glidable> IntoElement for GlideLayer<H> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
