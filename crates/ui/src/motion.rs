//! Motion (UI-06): an exact CSS `cubic-bezier()` evaluator, Zeron's preset table, and
//! element helpers over gpui's [`Animation`].
//!
//! gpui has no div scale transform at the pinned rev, so entrances approximate
//! Zeron's scale with fade + a small relative-position rise (which, like a CSS
//! transform, never moves siblings).

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, ElementId, InteractiveElement as _, IntoElement,
    ParentElement, Styled, div, px,
};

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
/// Popover in / out: ease-out, so the card responds at once and settles.
pub const MENU_IN: MotionSpec = MotionSpec::new(140, EASE_OUT_QUINT);
pub const MENU_OUT: MotionSpec = MotionSpec::new(100, EASE_OUT_QUINT);
/// Dialog entrance.
pub const DIALOG_IN: MotionSpec = MotionSpec::new(180, EASE_OUT_QUINT);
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

// ---- semantic tokens (docs/specs/MOTION.md 3.1) ------------------------------------------
//
// Call sites pick a token by what moves, not a duration: the whole app's feel is tuned here.

/// Press down / up, checkbox tick, chip toggle.
pub const MICRO: MotionSpec = MotionSpec::new(90, EASE_OUT);
/// Tab indicator, tooltip in, menu out, value crossfades.
pub const FAST: MotionSpec = MotionSpec::new(140, EASE_OUT_QUINT);
/// Menus in, collapses, dialog out, toasts.
pub const BASE: MotionSpec = MotionSpec::new(200, EASE_OUT_QUINT);
/// Dialog in, the Now Playing bar.
pub const SLOW: MotionSpec = MotionSpec::new(260, EASE_OUT_EXPO);
/// First-load entrances, the changed-value flash.
pub const LONG: MotionSpec = MotionSpec::new(450, EASE_OUT_EXPO);
/// Leaving: shorter than an entrance and ease-out too, so a close answers the click at once
/// instead of starting slow and snapping shut (no ease-in on UI).
pub const EXIT: MotionSpec = MotionSpec::new(115, EASE_OUT_QUINT);
// Exits stay shorter than entrances.
const _: () = assert!(EXIT.duration_ms < MENU_IN.duration_ms);
/// An element moving between two on-screen positions (tab indicator, selection).
pub const MOVE: MotionSpec = MotionSpec::new(160, EASE_TAILWIND);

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

/// Where an overlay is in its life: open (its entrance plays once), or closing with the
/// exit's eased progress (0 just closed, 1 gone).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    Open,
    Closing(f32),
}

impl Phase {
    pub fn is_closing(self) -> bool {
        matches!(self, Phase::Closing(_))
    }
}

/// Keeps an overlay drawn while it animates out (Zeron's `Popup` close, MOTION.md 3.2).
///
/// The owner keeps its plain `Option<T>` (every close site stays `menu = None`) and calls
/// [`Presence::sync`] with it from render: while the value is set it is shown, and after it
/// goes it is handed back as [`Phase::Closing`] for one [`EXIT`]-long fade. Evaluated from
/// render like [`Animated`], so remounts never replay it.
#[derive(Debug, Clone)]
pub struct Presence<T> {
    shown: Option<T>,
    exiting: Option<(T, Instant)>,
    spec: MotionSpec,
}

impl<T> Default for Presence<T> {
    fn default() -> Self {
        Self {
            shown: None,
            exiting: None,
            spec: EXIT,
        }
    }
}

impl<T: Clone> Presence<T> {
    pub fn new(spec: MotionSpec) -> Self {
        Self {
            shown: None,
            exiting: None,
            spec,
        }
    }

    /// What to draw this frame for the owner's `current` value, and whether a frame must
    /// follow (the exit is still running).
    pub fn sync(
        &mut self,
        current: Option<&T>,
        reduced_motion: bool,
    ) -> (Option<(T, Phase)>, bool) {
        if let Some(v) = current {
            self.shown = Some(v.clone());
            self.exiting = None;
            return (Some((v.clone(), Phase::Open)), false);
        }
        if let Some(prev) = self.shown.take()
            && !reduced_motion
        {
            self.exiting = Some((prev, Instant::now()));
        }
        let Some((value, started)) = self.exiting.as_ref() else {
            return (None, false);
        };
        let raw = started.elapsed().as_secs_f32() / self.spec.total().as_secs_f32();
        if reduced_motion || raw >= 1.0 {
            self.exiting = None;
            return (None, false);
        }
        (
            Some((value.clone(), Phase::Closing(self.spec.progress(raw)))),
            true,
        )
    }
}

/// A damped spring (MOTION.md 3.3): carries velocity, so a released drag or a retargeted
/// scroll glides on instead of restarting a curve. `response` is the period in seconds of
/// the undamped spring, `damping` the ratio (1 = critically damped, never overshoots).
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    response: f32,
    damping: f32,
    last: Option<Instant>,
}

impl Spring {
    pub fn new(value: f32, response: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            response,
            damping,
            last: None,
        }
    }

    /// Aim at `target` keeping the current velocity.
    pub fn set_target(&mut self, target: f32) {
        if target != self.target {
            self.target = target;
            if self.last.is_none() {
                self.last = Some(Instant::now());
            }
        }
    }

    /// Jump to `value` at rest (a drag in progress follows the pointer directly).
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
        self.last = None;
    }

    /// Whether it still moves.
    pub fn is_moving(&self) -> bool {
        self.last.is_some()
    }

    /// Advance by `dt` seconds (semi-implicit Euler in small steps, stable for any frame
    /// time), settling exactly on the target once close and slow enough.
    pub fn step(&mut self, dt: f32) {
        let omega = std::f32::consts::TAU / self.response.max(0.01);
        let k = omega * omega;
        let c = 2.0 * self.damping * omega;
        let mut left = dt.clamp(0.0, 0.1);
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            let accel = -k * (self.value - self.target) - c * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            left -= h;
        }
        if (self.value - self.target).abs() < 0.1 && self.velocity.abs() < 1.0 {
            self.snap(self.target);
        }
    }

    /// Advance to now and report the value and whether it still moves (request a frame).
    pub fn tick(&mut self, reduced_motion: bool) -> (f32, bool) {
        let Some(last) = self.last else {
            return (self.value, false);
        };
        if reduced_motion {
            self.snap(self.target);
            return (self.value, false);
        }
        let now = Instant::now();
        self.step(now.duration_since(last).as_secs_f32());
        if self.is_moving() {
            self.last = Some(now);
        }
        (self.value, self.is_moving())
    }
}

/// Direction of a page change, for the directional enter (MOTION.md 4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavDirection {
    /// A sibling page (sidebar): a small rise.
    #[default]
    Jump,
    /// Push or Forward: in from the right.
    Forward,
    /// Back: in from the left.
    Back,
}

/// Page entrance: a light fade plus a 4 px slide in the navigation direction over [`FAST`].
/// Pages change many times a session, so the motion stays close to invisible.
pub fn page_enter<E>(id: impl Into<ElementId>, element: E, dir: NavDirection) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, FAST.animation(), move |el, t| {
        let rest = 1.0 - t;
        let el = el.relative().opacity(0.75 + 0.25 * t);
        match dir {
            NavDirection::Jump => el.top(px(4.0 * rest)),
            NavDirection::Forward => el.left(px(4.0 * rest)),
            NavDirection::Back => el.left(px(-4.0 * rest)),
        }
    })
}

/// An overlay card through its life: [`menu_in`] while open; while closing it fades and
/// drifts 2 px back toward its anchor, and a cover takes the pointer so a row under a
/// closing menu can no longer be clicked.
pub fn overlay<E>(id: impl Into<ElementId>, element: E, phase: Phase) -> gpui::AnyElement
where
    E: Styled + IntoElement + ParentElement + 'static,
{
    match phase {
        Phase::Open => menu_in(id, element).into_any_element(),
        Phase::Closing(t) => element
            .relative()
            .opacity(1.0 - t)
            .top(px(-2.0 * t))
            .child(div().absolute().inset_0().occlude())
            .into_any_element(),
    }
}

/// [`overlay`] for dialogs: [`dialog_in`], and a 4 px drop while closing.
pub fn dialog_overlay<E>(id: impl Into<ElementId>, element: E, phase: Phase) -> gpui::AnyElement
where
    E: Styled + IntoElement + ParentElement + 'static,
{
    match phase {
        Phase::Open => dialog_in(id, element).into_any_element(),
        Phase::Closing(t) => element
            .relative()
            .opacity(1.0 - t)
            .top(px(4.0 * t))
            .child(div().absolute().inset_0().occlude())
            .into_any_element(),
    }
}

/// Quick fade + 4 px rise for content that just arrived (a decoded poster, a page's items
/// after loading, a toast).
pub fn arrive<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, BASE.animation(), |el, t| {
        el.relative().opacity(t).top(px(4.0 * (1.0 - t)))
    })
}

/// Opacity-only fade over [`BASE`] (images: never moves the layout).
pub fn fade_base<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, BASE.animation(), |el, t| el.opacity(t))
}

/// Horizontal shake for a refused action (not-aired episode, invalid input): about 4 px,
/// three swings, damped. `t` is the raw 0..1 progress.
pub fn shake_offset(t: f32) -> f32 {
    let swing = (t * std::f32::consts::PI * 6.0).sin();
    4.0 * swing * (1.0 - t)
}

/// Items that get a first-load entrance; the rest draw at once (~470 ms in total).
pub const STAGGER_CAP: usize = 10;
/// Delay between two staggered items.
pub const STAGGER_STEP_MS: u64 = 16;

/// Stagger delay for the `index`th item of a first-load entrance (MOTION.md 4.11):
/// [`STAGGER_STEP_MS`] apart, only the first [`STAGGER_CAP`] items move at all.
pub fn stagger(index: usize) -> Option<MotionSpec> {
    (index < STAGGER_CAP).then(|| {
        MotionSpec::new(FADE_IN.duration_ms.min(320), EASE_OUT_EXPO)
            .with_delay(index as u64 * STAGGER_STEP_MS)
    })
}

/// The `index`th item's first-load entrance (MOTION.md 4.11): a fade and a 4 px rise,
/// [`stagger`]ed. Items past the cap draw at once.
pub fn stagger_in(
    id: impl Into<ElementId>,
    index: usize,
    element: impl IntoElement,
) -> gpui::AnyElement {
    match stagger(index) {
        Some(spec) => div()
            .child(element)
            .with_animation(id, spec.animation(), |el, t| {
                el.relative().opacity(t).top(px(4.0 * (1.0 - t)))
            })
            .into_any_element(),
        None => element.into_any_element(),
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
    fn presence_holds_a_closed_value_through_its_exit() {
        let mut p = Presence::new(EXIT);
        assert_eq!(p.sync(Some(&7), false), (Some((7, Phase::Open)), false));
        let (shown, moving) = p.sync(None, false);
        assert!(matches!(shown, Some((7, Phase::Closing(_)))) && moving);
        // Reopening during the exit shows the new value at once.
        assert_eq!(p.sync(Some(&8), false), (Some((8, Phase::Open)), false));
        // Reduced motion: gone immediately.
        assert_eq!(p.sync(None, true), (None, false));
        assert_eq!(p.sync(None, false), (None, false));
    }

    #[test]
    fn spring_settles_on_target_without_overshoot_when_critical() {
        let mut s = Spring::new(0.0, 0.3, 1.0);
        s.set_target(100.0);
        let mut max: f32 = 0.0;
        for _ in 0..240 {
            s.step(1.0 / 60.0);
            max = max.max(s.value);
        }
        assert_eq!(s.value, 100.0);
        assert!(!s.is_moving());
        assert!(max <= 100.0 + 1e-3, "critically damped never overshoots");
    }

    #[test]
    fn spring_retarget_keeps_velocity() {
        let mut s = Spring::new(0.0, 0.3, 1.0);
        s.set_target(100.0);
        s.step(0.05);
        let v = s.velocity;
        s.set_target(200.0);
        assert_eq!(s.velocity, v, "a retarget does not reset the motion");
    }

    #[test]
    fn shake_starts_and_ends_at_rest() {
        assert!(shake_offset(0.0).abs() < 1e-4 && shake_offset(1.0).abs() < 1e-4);
        assert!(stagger(0).is_some() && stagger(STAGGER_CAP).is_none());
    }

    #[test]
    fn overlay_tokens_ease_out() {
        // #366: no ease-in on UI. A quarter of the way through, an ease-out curve is already
        // past a quarter of its travel; an ease-in one (the old EXIT) is not.
        for (name, spec) in [
            ("EXIT", EXIT),
            ("MENU_IN", MENU_IN),
            ("MENU_OUT", MENU_OUT),
            ("DIALOG_IN", DIALOG_IN),
        ] {
            assert!(spec.progress(0.25) > 0.25, "{name} starts slow");
        }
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
