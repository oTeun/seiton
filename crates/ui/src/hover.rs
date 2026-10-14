//! Hover fades: Zeron's `hover_blend` / `hover_listener` pair. Instead of gpui's
//! instant `.hover()` style swap, each keyed element eases its wash in and out
//! over [`HOVER_FADE`] (150 ms, Tailwind curve), CSS `transition-colors` style.
//!
//! The element reports hover changes through [`hover_listener`]; the view reads
//! the eased amount with [`hover_amount`] while rendering and mixes its rest and
//! hover colors with [`blend`]. Frames are only requested while a fade is in
//! flight, so there is no timer when nothing moves.

use std::collections::HashMap;

use gpui::{App, Global, Hsla, Rgba, SharedString, Window};

use crate::motion::{Animated, HOVER_FADE, lerp};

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

/// The `on_hover` listener for the element keyed `key`.
pub fn hover_listener(
    key: impl Into<SharedString>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let key = key.into();
    move |hovered, window, cx| {
        let reduced = cx.reduce_motion();
        cx.default_global::<HoverFades>()
            .set(key.clone(), *hovered, reduced);
        window.refresh();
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
