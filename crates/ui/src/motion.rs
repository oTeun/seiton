//! Motion (UI-06): an exact CSS `cubic-bezier()` evaluator, Zeron's preset table, and
//! element helpers over gpui's [`Animation`].
//!
//! gpui has no div scale transform at the pinned rev, so entrances approximate
//! Zeron's scale with fade + a small relative-position rise (which, like a CSS
//! transform, never moves siblings).

use std::time::{Duration, Instant};

use gpui::{Animation, AnimationElement, AnimationExt, ElementId, IntoElement, Styled, px};

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function (endpoints fixed at
/// (0,0) and (1,1)), solved with Newton iteration and a bisection fallback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    /// Polynomial coefficients (a, b, c) of one axis: `((a t + b) t + c) t`.
    fn coefficients(p1: f32, p2: f32) -> (f32, f32, f32) {
        let c = 3.0 * p1;
        let b = 3.0 * (p2 - p1) - c;
        (1.0 - c - b, b, c)
    }

    fn sample(p1: f32, p2: f32, t: f32) -> f32 {
        let (a, b, c) = Self::coefficients(p1, p2);
        ((a * t + b) * t + c) * t
    }

    fn sample_dx(&self, t: f32) -> f32 {
        let (a, b, c) = Self::coefficients(self.x1, self.x2);
        (3.0 * a * t + 2.0 * b) * t + c
    }

    /// Curve parameter `t` whose x equals `x`.
    fn solve_t(&self, x: f32) -> f32 {
        let mut t = x;
        for _ in 0..8 {
            let err = Self::sample(self.x1, self.x2, t) - x;
            if err.abs() < 1e-6 {
                return t;
            }
            let d = self.sample_dx(t);
            if d.abs() < 1e-6 {
                break;
            }
            t -= err / d;
        }
        // x(t) is monotonic for valid CSS curves, so bisection always converges.
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        for _ in 0..32 {
            let mid = (lo + hi) / 2.0;
            if Self::sample(self.x1, self.x2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) / 2.0
    }

    /// Eased output for progress `x`, clamped to `0..=1` (gpui asserts its
    /// animation delta stays in range, and f32 rounding can overshoot).
    pub fn eval(&self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        Self::sample(self.y1, self.y2, self.solve_t(x)).clamp(0.0, 1.0)
    }
}

/// Zeron's signature entrance curve.
pub const EASE_OUT_EXPO: CubicBezier = CubicBezier::new(0.16, 1.0, 0.3, 1.0);
/// CSS `ease-out`.
pub const EASE_OUT: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
/// CSS `ease`.
pub const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);
/// `easeOutQuint`.
pub const EASE_OUT_QUINT: CubicBezier = CubicBezier::new(0.22, 1.0, 0.36, 1.0);
/// CSS `ease-in-out`.
pub const EASE_IN_OUT: CubicBezier = CubicBezier::new(0.42, 0.0, 0.58, 1.0);
/// Tailwind's default transition curve.
pub const EASE_TAILWIND: CubicBezier = CubicBezier::new(0.4, 0.0, 0.2, 1.0);

/// One preset: duration, optional delay and curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpec {
    pub duration_ms: u64,
    pub delay_ms: u64,
    pub curve: CubicBezier,
}

impl MotionSpec {
    pub const fn new(duration_ms: u64, curve: CubicBezier) -> Self {
        Self {
            duration_ms,
            delay_ms: 0,
            curve,
        }
    }

    pub const fn with_delay(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    /// Wall-clock span of delay + duration.
    pub fn total(&self) -> Duration {
        Duration::from_millis(self.delay_ms + self.duration_ms)
    }

    /// Eased progress for a raw timeline fraction (0..1 across [`Self::total`]).
    /// Holds 0 until the delay has elapsed.
    pub fn progress(&self, raw: f32) -> f32 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        let total = (self.delay_ms + self.duration_ms) as f32;
        let t = (raw.clamp(0.0, 1.0) * total - self.delay_ms as f32) / self.duration_ms as f32;
        self.curve.eval(t.clamp(0.0, 1.0))
    }

    /// A oneshot gpui animation for this preset.
    pub fn animation(&self) -> Animation {
        let spec = *self;
        Animation::new(spec.total()).with_easing(move |d| spec.progress(d))
    }
}

/// Entrances: 0.5 s expo-out fade + 4 px rise.
pub const FADE_IN: MotionSpec = MotionSpec::new(500, EASE_OUT_EXPO);
/// Quick fade.
pub const FADE_QUICK: MotionSpec = MotionSpec::new(150, EASE);
/// Popover in / out.
pub const MENU_IN: MotionSpec = MotionSpec::new(140, EASE);
pub const MENU_OUT: MotionSpec = MotionSpec::new(100, EASE);
/// Dialog entrance.
pub const DIALOG_IN: MotionSpec = MotionSpec::new(180, EASE);
/// Sidebar / pane width transitions.
pub const RESIZE: MotionSpec = MotionSpec::new(200, EASE_OUT);
/// Tab indicator slide.
pub const TAB_SLIDE: MotionSpec = MotionSpec::new(150, EASE_OUT);
/// Collapsible section height.
pub const COLLAPSE: MotionSpec = MotionSpec::new(180, EASE_OUT);
/// Toggle-switch thumb travel.
pub const TOGGLE: MotionSpec = MotionSpec::new(180, EASE_OUT);
/// Every hover wash rides this (CSS `transition-colors`).
pub const HOVER_FADE: MotionSpec = MotionSpec::new(150, EASE_TAILWIND);

/// The user's reduced-motion preference (UI-19).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReduceMotion {
    /// Follow the OS accessibility setting.
    #[default]
    System,
    On,
    Off,
}

/// Whether animations should be static: the preference combined with the OS setting,
/// plus a pause while the window is in the background when `pause_in_background`.
/// The app feeds the result to `cx.set_reduce_motion`, which every gpui
/// `with_animation` honours (end state for oneshots, rest state for loops).
pub fn resolve_reduced_motion(
    preference: ReduceMotion,
    system: bool,
    pause_in_background: bool,
    window_active: bool,
) -> bool {
    let reduced = match preference {
        ReduceMotion::System => system,
        ReduceMotion::On => true,
        ReduceMotion::Off => false,
    };
    reduced || (pause_in_background && !window_active)
}

/// Linear interpolation.
pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// A manually evaluated tween between two values (sidebar width and friends).
///
/// gpui's `with_animation` keys its clock on element id, so a wrapper that
/// remounts silently replays from zero. Evaluating a `Tween` from render at the
/// frame time keeps the element tree shape constant: a finished tween *is* the
/// steady state. While [`Tween::value`] reports `active`, the caller must
/// request another frame (`window.request_animation_frame()`).
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    from: f32,
    to: f32,
    started: Instant,
    spec: MotionSpec,
}

impl Tween {
    pub fn new(from: f32, to: f32, spec: MotionSpec) -> Self {
        Self {
            from,
            to,
            started: Instant::now(),
            spec,
        }
    }

    /// Current value and whether the tween is still running.
    pub fn value(&self, reduced_motion: bool) -> (f32, bool) {
        let raw = self.started.elapsed().as_secs_f32() / self.spec.total().as_secs_f32();
        if reduced_motion || raw >= 1.0 {
            return (self.to, false);
        }
        (lerp(self.from, self.to, self.spec.progress(raw)), true)
    }
}

/// A value that eases toward a target whenever the target changes (sidebar
/// width, collapsible height). Retargeting mid-flight restarts from the current
/// value, so quick toggles never jump.
#[derive(Debug, Clone, Copy)]
pub struct Animated {
    target: f32,
    tween: Option<Tween>,
    spec: MotionSpec,
}

impl Animated {
    pub fn new(value: f32, spec: MotionSpec) -> Self {
        Self {
            target: value,
            tween: None,
            spec,
        }
    }

    /// Aim at `target`; a no-op when already aimed there.
    pub fn set_target(&mut self, target: f32, reduced_motion: bool) {
        if target == self.target {
            return;
        }
        let from = self.value(reduced_motion).0;
        self.target = target;
        self.tween = Some(Tween::new(from, target, self.spec));
    }

    /// Current value and whether it is still moving (request another frame).
    pub fn value(&self, reduced_motion: bool) -> (f32, bool) {
        match self.tween {
            Some(tween) => tween.value(reduced_motion),
            None => (self.target, false),
        }
    }
}

/// Standard entrance: opacity 0 to 1 plus a 4 px rise over [`FADE_IN`].
pub fn fade_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, FADE_IN.animation(), |el, t| {
        el.relative().opacity(t).top(px(4.0 * (1.0 - t)))
    })
}

/// Opacity-only quick fade.
pub fn fade_quick<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, FADE_QUICK.animation(), |el, t| el.opacity(t))
}

/// Popover entrance: fade + 2 px rise.
pub fn menu_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, MENU_IN.animation(), |el, t| {
        el.relative()
            .opacity(0.3 + 0.7 * t)
            .top(px(-2.0 * (1.0 - t)))
    })
}

/// Dialog entrance: fade + 2 px rise.
pub fn dialog_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, DIALOG_IN.animation(), |el, t| {
        el.relative().opacity(t).top(px(2.0 * (1.0 - t)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn linear_bezier_is_identity() {
        let linear = CubicBezier::new(0.0, 0.0, 1.0, 1.0);
        for x in [0.0, 0.1, 0.5, 0.9, 1.0] {
            assert!(close(linear.eval(x), x));
        }
    }

    #[test]
    fn css_ease_reference_values() {
        // Values from browsers' `ease` (0.25, 0.1, 0.25, 1).
        assert!(close(EASE.eval(0.5), 0.8024));
        assert!(close(EASE_IN_OUT.eval(0.5), 0.5));
        assert!(
            EASE_OUT_EXPO.eval(0.1) > 0.4,
            "expo-out front-loads progress"
        );
    }

    #[test]
    fn output_never_leaves_unit_range() {
        for i in 0..=1000 {
            let y = EASE_OUT_EXPO.eval(i as f32 / 1000.0);
            assert!((0.0..=1.0).contains(&y));
        }
    }

    #[test]
    fn delay_holds_start_value() {
        let spec = MotionSpec::new(500, EASE).with_delay(150);
        assert_eq!(spec.progress(0.1), 0.0);
        assert_eq!(spec.progress(1.0), 1.0);
    }

    #[test]
    fn reduced_motion_resolution() {
        use ReduceMotion::*;
        assert!(resolve_reduced_motion(System, true, false, true));
        assert!(!resolve_reduced_motion(System, false, false, true));
        assert!(resolve_reduced_motion(On, false, false, true));
        assert!(
            !resolve_reduced_motion(Off, true, false, true),
            "Off ignores the OS"
        );
        assert!(
            resolve_reduced_motion(Off, false, true, false),
            "background pauses"
        );
        assert!(
            !resolve_reduced_motion(Off, false, false, false),
            "pause is opt-in"
        );
    }

    #[test]
    fn finished_tween_is_target() {
        let tween = Tween {
            from: 0.0,
            to: 100.0,
            started: Instant::now() - Duration::from_secs(1),
            spec: RESIZE,
        };
        assert_eq!(tween.value(false), (100.0, false));
        let fresh = Tween::new(0.0, 100.0, RESIZE);
        assert_eq!(fresh.value(true), (100.0, false));
    }
}
