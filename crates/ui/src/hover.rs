//! Hover fades: Zeron's `hover_blend` / `hover_listener` pair. Instead of gpui's
//! instant `.hover()` style swap, each keyed element eases its wash in and out
//! over [`HOVER_FADE`] (150 ms, Tailwind curve), CSS `transition-colors` style.
//!
//! The element reports hover changes through [`hover_listener`]; the view reads
//! the eased amount with [`hover_amount`] while rendering and mixes its rest and
//! hover colors with [`blend`]. Frames are only requested while a fade is in
//! flight, so there is no timer when nothing moves.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, Bounds, Corners, DispatchPhase, Element, ElementId, Global, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Position, Rgba, SharedString, Style, Window, fill, px,
};

use crate::motion::{Animated, HOVER_FADE, MICRO, lerp};

/// Per-key hover state. Retargeting mid-fade continues from the current amount,
/// so a quick in-out never jumps.
#[derive(Default)]
pub struct HoverFades {
    fades: HashMap<SharedString, Animated>,
}

impl Global for HoverFades {}

impl HoverFades {
    /// Record that `key` is now hovered (or not).
    pub fn set(&mut self, key: SharedString, hovered: bool, reduced_motion: bool) {
        self.fades
            .entry(key)
            .or_insert_with(|| Animated::new(0.0, HOVER_FADE))
            .set_target(if hovered { 1.0 } else { 0.0 }, reduced_motion);
    }

    /// Eased hover amount (0 at rest, 1 fully hovered) and whether it still moves.
    pub fn amount(&self, key: &str, reduced_motion: bool) -> (f32, bool) {
        self.fades
            .get(key)
            .map_or((0.0, false), |fade| fade.value(reduced_motion))
    }
}

/// The `on_hover` listener for the element keyed `key`. Call from the owning view's render:
/// a hover change redraws only that view, not the whole window (a `refresh` would also
/// throw away every cached view, the sidebar and Torrents included).
pub fn hover_listener(
    key: impl Into<SharedString>,
    window: &Window,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let key = key.into();
    let view = window.current_view();
    move |hovered, _window, cx| {
        let reduced = cx.reduce_motion();
        cx.default_global::<HoverFades>()
            .set(key.clone(), *hovered, reduced);
        cx.notify(view);
    }
}

/// Current hover amount for `key`. Call from the owning view's render: while the
/// fade runs it asks for the next frame, which re-renders that view.
pub fn hover_amount(key: &str, window: &Window, cx: &App) -> f32 {
    let reduced = cx.reduce_motion();
    let (t, moving) = cx
        .try_global::<HoverFades>()
        .map_or((0.0, false), |fades| fades.amount(key, reduced));
    if moving {
        window.request_animation_frame();
    }
    t
}

/// Mix two colors in RGBA space: `t = 0` is `rest`, `t = 1` is `hover`.
pub fn blend(rest: Hsla, hover: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return rest;
    }
    if t >= 1.0 {
        return hover;
    }
    let (a, b) = (rest.to_rgb(), hover.to_rgb());
    Rgba {
        r: lerp(a.r, b.r, t),
        g: lerp(a.g, b.g, t),
        b: lerp(a.b, b.b, t),
        a: lerp(a.a, b.a, t),
    }
    .into()
}

/// A wash that fades in from fully transparent: `color` at `t` of its alpha.
pub fn fade_wash(color: Hsla, t: f32) -> Hsla {
    color.opacity(t.clamp(0.0, 1.0))
}

/// Hover and press feedback as a layer (MOTION.md 4.1): an absolutely positioned child
/// that fills its parent (which must be `relative`) with `hover` while the pointer is over
/// it, easing in and out over [`HOVER_FADE`], and eases towards `press` while a button is
/// held over it ([`MICRO`]). Add it as the parent's *first* child so text and icons paint on
/// top. It keeps its own state, so a widget adds it once and every call site fades,
/// including inside cached views; it never takes clicks from the parent.
pub fn wash_layer(id: impl Into<ElementId>, hover: Hsla, press: Hsla, radius: f32) -> WashLayer {
    wash_layer_corners(id, hover, press, Corners::all(px(radius)))
}

/// Like [`wash_layer`], with per-corner radii (for one half of a split button).
pub fn wash_layer_corners(
    id: impl Into<ElementId>,
    hover: Hsla,
    press: Hsla,
    radii: Corners<Pixels>,
) -> WashLayer {
    WashLayer {
        id: id.into(),
        hover,
        press,
        radii,
        state: None,
    }
}

/// See [`wash_layer`].
pub struct WashLayer {
    id: ElementId,
    hover: Hsla,
    press: Hsla,
    radii: Corners<Pixels>,
    state: Option<Rc<RefCell<WashState>>>,
}

struct WashState {
    hovered: bool,
    pressed: bool,
    hover: Animated,
    press: Animated,
}

impl Default for WashState {
    fn default() -> Self {
        Self {
            hovered: false,
            pressed: false,
            hover: Animated::new(0.0, HOVER_FADE),
            press: Animated::new(0.0, MICRO),
        }
    }
}

impl IntoElement for WashLayer {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for WashLayer {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        style.inset.top = px(0.0).into();
        style.inset.right = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        style.inset.left = px(0.0).into();
        if let Some(id) = global_id {
            let state =
                window.with_element_state(id, |state: Option<Rc<RefCell<WashState>>>, _| {
                    let state = state.unwrap_or_default();
                    (state.clone(), state)
                });
            self.state = Some(state);
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let reduced = cx.reduce_motion();
        let (h, p) = {
            let mut s = state.borrow_mut();
            // Mounted under the pointer (a list redrew, a page opened): start from here.
            let now = hitbox.is_hovered(window);
            if now != s.hovered {
                s.hovered = now;
                s.hover.set_target(if now { 1.0 } else { 0.0 }, reduced);
            }
            let (h, h_moving) = s.hover.value(reduced);
            let (p, p_moving) = s.press.value(reduced);
            if h_moving || p_moving {
                window.request_animation_frame();
            }
            (h, p)
        };
        let color = blend(fade_wash(self.hover, h), self.press, p);
        if color.a > 0.0 {
            window.paint_quad(fill(bounds, color).corner_radii(self.radii));
        }
        let view = window.current_view();
        {
            let (state, hitbox) = (state.clone(), hitbox.clone());
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let hovered = hitbox.is_hovered(window);
                let mut s = state.borrow_mut();
                if hovered != s.hovered {
                    let reduced = cx.reduce_motion();
                    s.hovered = hovered;
                    s.hover.set_target(if hovered { 1.0 } else { 0.0 }, reduced);
                    drop(s);
                    cx.notify(view);
                }
            });
        }
        {
            let (state, hitbox) = (state.clone(), hitbox.clone());
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && ev.button == MouseButton::Left
                    && hitbox.is_hovered(window)
                {
                    let mut s = state.borrow_mut();
                    s.pressed = true;
                    s.press.set_target(1.0, cx.reduce_motion());
                    drop(s);
                    cx.notify(view);
                }
            });
        }
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let mut s = state.borrow_mut();
            if s.pressed {
                s.pressed = false;
                s.press.set_target(0.0, cx.reduce_motion());
                drop(s);
                cx.notify(view);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_key_rests() {
        assert_eq!(HoverFades::default().amount("x", false), (0.0, false));
    }

    #[test]
    fn hover_starts_a_fade_and_reduced_motion_snaps() {
        let mut fades = HoverFades::default();
        fades.set("a".into(), true, false);
        let (t, moving) = fades.amount("a", false);
        assert!(moving, "a fresh hover is still fading");
        assert!(t < 0.5);
        assert_eq!(fades.amount("a", true), (1.0, false));
        fades.set("b".into(), true, true);
        fades.set("b".into(), false, true);
        assert_eq!(fades.amount("b", true), (0.0, false));
    }

    #[test]
    fn blend_endpoints_and_midpoint() {
        let black: Hsla = gpui::black();
        let white: Hsla = gpui::white();
        assert_eq!(blend(black, white, 0.0), black);
        assert_eq!(blend(black, white, 1.0), white);
        let mid = blend(black, white, 0.5).to_rgb();
        assert!((mid.r - 0.5).abs() < 1e-3 && (mid.a - 1.0).abs() < 1e-3);
        let wash = fade_wash(white.opacity(0.4), 0.5);
        assert!((wash.a - 0.2).abs() < 1e-3);
    }
}
