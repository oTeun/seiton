//! How the Schedule's days move (AIR-01): one strip that follows the pointer, keeps gliding
//! when it is let go and only springs back past its two ends. No gpui windows or clocks here,
//! so the feel can be tested: times come in, positions go out.
//!
//! The strip never settles on a day by itself. Only what names a day (the arrow keys, the
//! buttons, the date picker) lands on one. The carousel of Now Playing (NP-01) is the same strip
//! with episodes for days, and always lands on one ([`Strip::release_to_day`]).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Travel before a press becomes a drag; below it the press is a click.
const DRAG_START: f32 = 4.0;
/// How closely the strip follows the pointer, in seconds: just enough to round off its jitter.
const FOLLOW: f32 = 0.045;
/// The same for the coarse steps of a mouse wheel.
const WHEEL: f32 = 0.09;
/// How long a glide lasts after letting go: its speed drops to a third in this many seconds.
const COAST: f32 = 0.28;
/// The pointer's speed is measured over this much time before letting go.
const SPEED_WINDOW: Duration = Duration::from_millis(110);
/// Holding still this long before letting go leaves no glide.
const HOLD_STILL: f32 = 0.14;
/// The fastest glide, px/s.
const MAX_SPEED: f32 = 3500.0;
/// The share of a day a drag needs to reach the next one.
const LEAST_DRAG: f32 = 0.18;
/// Below this speed (px/s) a glide has stopped: a quarter of a pixel per frame.
const REST_SPEED: f32 = 16.0;
/// Stiffness of the critically damped spring behind keys, buttons and the ends.
pub(crate) const SPRING: f32 = 13.0;

/// One step of the critically damped spring of stiffness `spring` from `at` toward `goal` over
/// `dt` seconds, with `px` pixels per unit. Twice the stiffness arrives in half the time. Returns
/// `false` once it has come to rest at `goal`.
pub(crate) fn step_critical_spring(
    at: &mut f32,
    speed: &mut f32,
    goal: f32,
    dt: f32,
    px: f32,
    spring: f32,
) -> bool {
    let x = *at - goal;
    let c = *speed + spring * x;
    let k = (-spring * dt).exp();
    *at = goal + (x + c * dt) * k;
    *speed = (*speed - spring * c * dt) * k;
    if (*at - goal).abs() * px < 0.3 && speed.abs() * px < REST_SPEED {
        *at = goal;
        *speed = 0.0;
        false
    } else {
        true
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Motion {
    #[default]
    Rest,
    /// Closing in on the goal, slower as it gets nearer; the number is the time constant.
    Ease(f32),
    /// Landing on the goal without overshooting.
    Spring,
}

/// One direction the strip moves in.
#[derive(Clone, Copy, Debug)]
struct Axis {
    at: f32,
    /// Units per second, for the spring.
    speed: f32,
    goal: f32,
    motion: Motion,
    lo: f32,
    hi: f32,
    /// Pixels per unit.
    px: f32,
}

impl Axis {
    fn new(px: f32) -> Self {
        Self {
            at: 0.0,
            speed: 0.0,
            goal: 0.0,
            motion: Motion::Rest,
            lo: 0.0,
            hi: 0.0,
            px,
        }
    }

    fn stop(&mut self) {
        self.goal = self.at;
        self.speed = 0.0;
        self.motion = Motion::Rest;
    }

    fn speed_now(&self) -> f32 {
        match self.motion {
            Motion::Rest => 0.0,
            Motion::Ease(tau) => (self.goal - self.at) / tau,
            Motion::Spring => self.speed,
        }
    }

    fn ease_to(&mut self, goal: f32, tau: f32) {
        self.goal = goal;
        self.motion = Motion::Ease(tau);
    }

    fn spring_to(&mut self, goal: f32) {
        self.speed = self.speed_now();
        self.goal = goal.clamp(self.lo, self.hi);
        self.motion = Motion::Spring;
    }

    /// Let go at `speed` px/s.
    fn release(&mut self, speed: f32) {
        if self.at < self.lo || self.at > self.hi {
            self.spring_to(self.at);
        } else if speed.abs() < REST_SPEED {
            // What is left of following the pointer: a pixel or two.
            self.goal = self.goal.clamp(self.lo, self.hi);
        } else {
            self.ease_to(self.goal + speed / self.px * COAST, COAST);
        }
    }

    fn step(&mut self, dt: f32, held: bool) {
        match self.motion {
            Motion::Rest => {}
            Motion::Ease(tau) => {
                let speed = self.speed_now();
                self.at += (self.goal - self.at) * (1.0 - (-dt / tau).exp());
                let left = (self.goal - self.at).abs() * self.px;
                if !held && (self.at < self.lo || self.at > self.hi) {
                    self.motion = Motion::Spring;
                    self.speed = speed;
                    self.goal = self.at.clamp(self.lo, self.hi);
                } else if tau == COAST && speed.abs() * self.px < REST_SPEED {
                    self.stop();
                } else if left < 0.2 {
                    self.at = self.goal;
                    self.stop();
                }
            }
            Motion::Spring => {
                if !step_critical_spring(
                    &mut self.at,
                    &mut self.speed,
                    self.goal,
                    dt,
                    self.px,
                    SPRING,
                ) {
                    self.stop();
                }
            }
        }
    }
}

/// Past an end the strip gives way less and less, never more than one unit.
fn rubber(at: f32, lo: f32, hi: f32) -> f32 {
    let give = |over: f32| 1.0 - 1.0 / (over * 0.55 + 1.0);
    if at < lo {
        lo - give(lo - at)
    } else if at > hi {
        hi + give(at - hi)
    } else {
        at
    }
}

/// A press on the strip, until the button comes up.
struct Press {
    /// Where the pointer was when the press, and later the drag, started.
    from: (f32, f32),
    at: (f32, f32),
    dragging: bool,
    trail: VecDeque<(Instant, f32, f32)>,
}

/// The strip: `days` sideways, and the page's scroll while it is dragged.
pub(in crate::pages) struct Strip {
    x: Axis,
    y: Axis,
    press: Option<Press>,
    /// The next click belongs to a drag, or caught a moving strip.
    swallow: bool,
    last: Option<Instant>,
    /// How long the last frame took.
    frame: Duration,
    last_key: Option<Instant>,
}

impl Strip {
    pub(in crate::pages) fn new() -> Self {
        Self {
            x: Axis::new(1.0),
            y: Axis::new(1.0),
            press: None,
            swallow: false,
            last: None,
            frame: Duration::ZERO,
            last_key: None,
        }
    }

    /// The left edge of the view, in days from today.
    pub(in crate::pages) fn at(&self) -> f32 {
        self.x.at
    }

    /// The first day in view, for everything that names a day.
    pub(in crate::pages) fn day(&self) -> i32 {
        self.x.at.round() as i32
    }

    /// Whether the left edge is on `day`.
    pub(in crate::pages) fn is_on(&self, day: i32) -> bool {
        (self.x.at - day as f32).abs() * self.x.px < 1.0
    }

    /// Whether the button is down on it.
    pub(in crate::pages) fn is_held(&self) -> bool {
        self.press.is_some()
    }

    pub(in crate::pages) fn is_dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.dragging)
    }

    pub(in crate::pages) fn is_moving(&self) -> bool {
        self.x.motion != Motion::Rest || self.y.motion != Motion::Rest
    }

    /// Too fast to read, so not worth loading what passes by.
    pub(in crate::pages) fn is_rushing(&self) -> bool {
        self.x.speed_now().abs() * self.x.px > 1200.0
    }

    /// The page scroll a drag asks for; `None` while something else scrolls the page.
    pub(in crate::pages) fn scroll(&self) -> Option<f32> {
        (self.is_dragging() || self.y.motion != Motion::Rest).then_some(self.y.at)
    }

    /// The width of a day and the first and last day the left edge can be on.
    pub(in crate::pages) fn set_range(&mut self, day_px: f32, first: i32, last: i32) {
        self.x.px = day_px.max(1.0);
        let (lo, hi) = (first as f32, last.max(first) as f32);
        if (lo, hi) == (self.x.lo, self.x.hi) {
            return;
        }
        (self.x.lo, self.x.hi) = (lo, hi);
        if self.press.is_none() {
            self.x.at = self.x.at.clamp(lo, hi);
            self.x.goal = self.x.goal.clamp(lo, hi);
        }
    }

    /// How far the page can scroll.
    pub(in crate::pages) fn set_scroll_max(&mut self, max: f32) {
        self.y.hi = max.max(0.0);
    }

    /// Put the left edge on `day` without moving there.
    pub(in crate::pages) fn jump(&mut self, day: i32) {
        self.x.at = (day as f32).clamp(self.x.lo, self.x.hi);
        self.x.stop();
    }

    /// Move the left edge to `day`.
    pub(in crate::pages) fn glide(&mut self, day: i32, now: Instant) {
        self.wake(now);
        self.x.spring_to(day as f32);
    }

    /// Move `days` on from the day it is on, or is on its way to.
    pub(in crate::pages) fn step_days(&mut self, days: i32, now: Instant) {
        self.glide(self.heading() + days, now);
    }

    /// The day it is on its way to, else the one it is on.
    pub(in crate::pages) fn heading(&self) -> i32 {
        let to = if self.x.motion == Motion::Spring {
            self.x.goal
        } else {
            self.x.at
        };
        to.round() as i32
    }

    /// An arrow key. A held key repeats faster than the days can follow, so a repeat waits
    /// until the strip has nearly arrived: it then moves evenly and stops soon after the key.
    pub(in crate::pages) fn key(&mut self, days: i32, now: Instant) {
        let repeat = self
            .last_key
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(60));
        self.last_key = Some(now);
        let left = (self.x.goal - self.x.at).abs();
        if !(repeat && self.x.motion == Motion::Spring && left > days.abs() as f32 * 0.6) {
            self.step_days(days, now);
        }
    }

    /// A sideways scroll by `px` (positive is later); `coarse` for the notches of a wheel.
    pub(in crate::pages) fn wheel(&mut self, px: f32, coarse: bool, now: Instant) {
        self.y.stop();
        let from = match self.x.motion {
            Motion::Ease(WHEEL) => self.x.goal,
            _ => self.x.at,
        };
        let goal = (from + px / self.x.px).clamp(self.x.lo, self.x.hi);
        if coarse {
            self.wake(now);
            self.x.ease_to(goal, WHEEL);
        } else {
            self.x.at = goal;
            self.x.stop();
        }
    }

    /// Something else scrolls the page.
    pub(in crate::pages) fn leave_scroll(&mut self) {
        self.y.stop();
    }

    /// The button went down at `p` with the page scrolled by `scroll`: a moving strip stops.
    pub(in crate::pages) fn press(&mut self, p: (f32, f32), scroll: f32, now: Instant) {
        let caught = self.x.speed_now().abs() * self.x.px > 40.0 || self.y.speed_now().abs() > 40.0;
        self.x.stop();
        self.y.at = scroll;
        self.y.stop();
        self.swallow = caught;
        self.press = Some(Press {
            from: p,
            at: (self.x.at, self.y.at),
            dragging: false,
            trail: VecDeque::from([(now, p.0, p.1)]),
        });
    }

    /// The pointer moved to `p` with the button down. True when the strip moves with it.
    pub(in crate::pages) fn drag(&mut self, p: (f32, f32), now: Instant) -> bool {
        let Some(press) = self.press.as_mut() else {
            return false;
        };
        if !press.dragging {
            if (p.0 - press.from.0).hypot(p.1 - press.from.1) < DRAG_START {
                return false;
            }
            // From here, so the strip does not jump by the travel that started the drag.
            press.from = p;
            press.dragging = true;
            self.swallow = true;
        }
        press.trail.push_back((now, p.0, p.1));
        // One move from before the window stays: it says where the pointer was when it began.
        while press
            .trail
            .get(1)
            .is_some_and(|t| now.duration_since(t.0) > SPEED_WINDOW + self.frame * 2)
        {
            press.trail.pop_front();
        }
        let x = press.at.0 - (p.0 - press.from.0) / self.x.px;
        let y = press.at.1 - (p.1 - press.from.1);
        self.wake(now);
        self.x.ease_to(rubber(x, self.x.lo, self.x.hi), FOLLOW);
        self.y.ease_to(y.clamp(0.0, self.y.hi), FOLLOW);
        true
    }

    /// The button came up. True when that click must not reach a card.
    pub(in crate::pages) fn release(&mut self, now: Instant, reduced: bool) -> bool {
        let Some(press) = self.press.take() else {
            return false;
        };
        if press.dragging {
            let (vx, vy) = if reduced {
                (0.0, 0.0)
            } else {
                speed(&press.trail, now, self.frame)
            };
            self.wake(now);
            self.x.release(-vx);
            self.y.release(-vy);
            self.y.goal = self.y.goal.clamp(self.y.lo, self.y.hi);
        }
        std::mem::take(&mut self.swallow)
    }

    /// [`Self::release`] for a strip that always comes to rest on a day: where the glide would
    /// end, and a drag that clearly went one way is at least one day.
    pub(in crate::pages) fn release_to_day(&mut self, now: Instant, reduced: bool) -> bool {
        let Some(press) = &self.press else {
            return false;
        };
        let (from, dragged) = (press.at.0.round(), press.dragging);
        let swallow = self.release(now, reduced);
        let way = self.x.goal - from;
        let to = if dragged && way.round() == 0.0 && way.abs() > LEAST_DRAG {
            from + way.signum()
        } else {
            self.x.goal.round()
        };
        self.wake(now);
        self.x.spring_to(to);
        swallow
    }

    /// Land on the nearest day.
    pub(in crate::pages) fn settle(&mut self, now: Instant) {
        self.glide(self.day(), now);
    }

    /// Move on to `now`. True while it still moves, so another frame is needed.
    pub(in crate::pages) fn tick(&mut self, now: Instant, reduced: bool) -> bool {
        if !self.is_moving() {
            self.last = None;
            return false;
        }
        let frame = self.last.map_or(Duration::ZERO, |t| now.duration_since(t));
        // A pointer event only counts from the frame that could handle it.
        self.frame = frame.min(Duration::from_millis(250));
        let dt = frame.as_secs_f32().min(0.1);
        self.last = Some(now);
        let held = self.press.is_some();
        for axis in [&mut self.x, &mut self.y] {
            if reduced && axis.motion != Motion::Rest {
                axis.at = axis.goal;
                axis.stop();
            } else {
                axis.step(dt, held);
            }
        }
        if !self.is_moving() {
            self.last = None;
        }
        self.is_moving()
    }

    fn wake(&mut self, now: Instant) {
        if !self.is_moving() {
            self.last = Some(now);
        }
    }
}

/// How fast the pointer moved (px/s) when it was let go. It fades out over a short pause
/// instead of dropping to nothing, so letting go a little late still glides. The pointer waits
/// for slow frames (`frame`), which is no pause.
fn speed(trail: &VecDeque<(Instant, f32, f32)>, now: Instant, frame: Duration) -> (f32, f32) {
    let (Some(a), Some(b)) = (trail.front(), trail.back()) else {
        return (0.0, 0.0);
    };
    let still = now
        .duration_since(b.0)
        .saturating_sub(frame.saturating_sub(Duration::from_millis(17)))
        .as_secs_f32();
    let keep = (1.0 - (still - 0.02) / (HOLD_STILL - 0.02)).clamp(0.0, 1.0);
    if trail.len() < 2 || keep == 0.0 {
        return (0.0, 0.0);
    }
    // The first move may be from before a pause; then the pointer left it when the window began.
    let window = (SPEED_WINDOW + frame * 2).as_secs_f32();
    let dt = b.0.duration_since(a.0).as_secs_f32().clamp(0.008, window);
    let of = |d: f32| (d / dt * keep).clamp(-MAX_SPEED, MAX_SPEED);
    (of(b.1 - a.1), of(b.2 - a.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f32 = 380.0;

    fn strip() -> (Strip, Instant) {
        let mut s = Strip::new();
        s.set_range(DAY, -7, 19);
        s.set_scroll_max(500.0);
        (s, Instant::now())
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Drag by `dx` px in ten moves of `each` ms.
    fn drag(s: &mut Strip, t: &mut Instant, dx: f32, each: u64) {
        s.press((900.0, 300.0), 0.0, *t);
        for i in 0..=10 {
            *t += ms(each);
            s.drag((900.0 + dx * i as f32 / 10.0, 300.0), *t);
            s.tick(*t, false);
        }
    }

    /// Hold the pointer still for `for_ms`.
    fn pause(s: &mut Strip, t: &mut Instant, for_ms: u64) {
        for _ in 0..for_ms / 10 {
            *t += ms(10);
            s.tick(*t, false);
        }
    }

    /// Run until it rests: how long that took.
    fn settle(s: &mut Strip, t: &mut Instant) -> f32 {
        let from = *t;
        for _ in 0..2000 {
            *t += ms(16);
            if !s.tick(*t, false) {
                return t.duration_since(from).as_secs_f32();
            }
        }
        panic!("the strip never comes to rest");
    }

    #[test]
    fn a_strip_let_go_at_rest_stays_where_it_is() {
        let (mut s, mut t) = strip();
        drag(&mut s, &mut t, -500.0, 20);
        pause(&mut s, &mut t, 300);
        assert!(s.release(t, false), "the click ends a drag");
        settle(&mut s, &mut t);
        // Between two days: nothing picked one. The first 4 px only started the drag.
        assert!((s.at() - 450.0 / DAY).abs() < 0.15, "{}", s.at());
        assert!(!s.is_on(1));
    }

    #[test]
    fn a_flick_keeps_gliding() {
        let (mut s, mut t) = strip();
        drag(&mut s, &mut t, -200.0, 16);
        let released = s.at();
        s.release(t, false);
        t += ms(16);
        s.tick(t, false);
        let early = s.at();
        assert!(early > released, "it goes on right away");
        let took = settle(&mut s, &mut t);
        let glide = (s.at() - released) * DAY;
        assert!((250.0..500.0).contains(&glide), "{glide} px");
        assert!((0.6..1.8).contains(&took), "{took} s");
    }

    #[test]
    fn slow_frames_measure_the_same_flick() {
        // Every move of a 140 ms flick reaches the strip at once, after a 200 ms frame.
        let (mut s, mut t) = strip();
        s.press((900.0, 300.0), 0.0, t);
        t += ms(200);
        for i in 0..=10 {
            s.drag((900.0 - 30.0 * i as f32, 300.0), t);
        }
        s.release(t, false);
        settle(&mut s, &mut t);
        assert!((1.2..4.0).contains(&s.at()), "{}", s.at());
    }

    #[test]
    fn a_flick_after_a_long_hold_is_a_flick() {
        let (mut s, mut t) = strip();
        s.press((900.0, 300.0), 0.0, t);
        t += ms(1500);
        for i in 1..=6 {
            t += ms(16);
            s.drag((900.0 - 30.0 * i as f32, 300.0), t);
            s.tick(t, false);
        }
        let from = s.at();
        s.release(t, false);
        settle(&mut s, &mut t);
        let glide = (s.at() - from) * DAY;
        assert!((350.0..750.0).contains(&glide), "{glide} px");
    }

    #[test]
    fn the_fastest_release_stays_within_three_days() {
        let (mut s, mut t) = strip();
        s.set_range(570.0, -7, 19);
        drag(&mut s, &mut t, -900.0, 10);
        let released = s.at();
        s.release(t, false);
        settle(&mut s, &mut t);
        let days = s.at() - released;
        assert!((1.5..=3.0).contains(&days), "{days} days");
    }

    #[test]
    fn a_short_pause_softens_the_glide() {
        let glide = |still| {
            let (mut s, mut t) = strip();
            drag(&mut s, &mut t, -200.0, 16);
            pause(&mut s, &mut t, still);
            let from = s.at();
            s.release(t, false);
            settle(&mut s, &mut t);
            s.at() - from
        };
        assert!(glide(60) > 0.5 && glide(60) < glide(0));
        assert!(glide(200) < 0.05);
    }

    #[test]
    fn a_press_catches_the_strip() {
        let (mut s, mut t) = strip();
        drag(&mut s, &mut t, -200.0, 16);
        s.release(t, false);
        t += ms(100);
        s.tick(t, false);
        s.press((500.0, 300.0), 0.0, t);
        let at = s.at();
        t += ms(500);
        assert!(!s.tick(t, false));
        assert_eq!(s.at(), at);
        assert!(s.release(t, false), "the catch opens no card");
        // At rest a press is a click.
        s.press((500.0, 300.0), 0.0, t);
        assert!(!s.drag((502.0, 301.0), t), "a wobble is not a drag");
        assert!(!s.release(t, false));
    }

    #[test]
    fn the_ends_give_way_and_spring_back() {
        let (mut s, mut t) = strip();
        s.jump(-7);
        drag(&mut s, &mut t, 900.0, 16);
        pause(&mut s, &mut t, 300);
        assert!(s.at() < -7.3 && s.at() > -8.0, "{}", s.at());
        s.release(t, false);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), -7.0);
        // A flick into the end stops there too.
        s.jump(18);
        drag(&mut s, &mut t, -300.0, 10);
        s.release(t, false);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), 19.0);
    }

    /// The carousel: every way of letting go ends on an episode.
    #[test]
    fn a_strip_of_episodes_always_lands_on_one() {
        // (dragged px, ms per move, held still before letting go) -> episodes further.
        for (dx, each, still, to) in [
            (-100.0, 20, 300, 1),
            (-40.0, 20, 300, 0),
            (100.0, 20, 300, -1),
            (-60.0, 10, 0, 1),
            (-800.0, 30, 300, 2),
        ] {
            let (mut s, mut t) = strip();
            s.jump(5);
            drag(&mut s, &mut t, dx, each);
            pause(&mut s, &mut t, still);
            assert!(s.release_to_day(t, false));
            settle(&mut s, &mut t);
            assert_eq!(s.at(), (5 + to) as f32, "{dx} px");
        }
        // Past the last one, and after a press that caught it on its way.
        let (mut s, mut t) = strip();
        s.jump(19);
        drag(&mut s, &mut t, -300.0, 10);
        s.release_to_day(t, false);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), 19.0);
        s.glide(15, t);
        for _ in 0..8 {
            t += ms(16);
            s.tick(t, false);
        }
        s.press((900.0, 300.0), 0.0, t);
        assert!(s.release_to_day(t, false), "the catch plays nothing");
        settle(&mut s, &mut t);
        assert_eq!(s.at(), s.at().round());
        // A click at rest is one, and moves nothing.
        s.press((900.0, 300.0), 0.0, t);
        assert!(!s.release_to_day(t, false));
        assert!(!s.tick(t, false));
        // Reduced motion: there at once.
        drag(&mut s, &mut t, -200.0, 16);
        let from = s.at();
        s.release_to_day(t, true);
        assert!(!s.tick(t + ms(16), true));
        assert!(s.at() == s.at().round() && s.at() != from);
    }

    #[test]
    fn keys_and_buttons_land_on_a_day() {
        let (mut s, mut t) = strip();
        drag(&mut s, &mut t, -500.0, 20);
        t += ms(300);
        s.release(t, false);
        settle(&mut s, &mut t);
        s.key(1, t);
        settle(&mut s, &mut t);
        assert!(s.is_on(2) && s.at() == 2.0, "{}", s.at());
        // Two quick presses count twice.
        s.key(1, t);
        t += ms(120);
        s.tick(t, false);
        s.key(1, t);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), 4.0);
        s.step_days(-3, t);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), 1.0);
        s.glide(99, t);
        settle(&mut s, &mut t);
        assert_eq!(s.at(), 19.0);
    }

    #[test]
    fn a_held_key_moves_evenly_and_stops_soon_after() {
        let (mut s, mut t) = strip();
        for _ in 0..30 {
            s.key(1, t);
            t += ms(33);
            s.tick(t, false);
        }
        let at = s.at();
        assert!((3.0..12.0).contains(&at), "{at} days in a second");
        settle(&mut s, &mut t);
        assert!(s.at() - at < 1.3);
        assert_eq!(s.at(), s.at().round());
    }

    #[test]
    fn the_wheel_moves_without_picking_a_day() {
        let (mut s, mut t) = strip();
        s.wheel(100.0, false, t);
        assert_eq!(s.at(), 100.0 / DAY);
        assert!(!s.is_moving());
        s.wheel(144.0, true, t);
        s.wheel(144.0, true, t);
        settle(&mut s, &mut t);
        assert!((s.at() - 388.0 / DAY).abs() < 0.01);
        s.wheel(-1e6, false, t);
        assert_eq!(s.at(), -7.0);
    }

    #[test]
    fn a_drag_scrolls_the_page_along() {
        let (mut s, mut t) = strip();
        assert_eq!(s.scroll(), None);
        s.press((500.0, 500.0), 40.0, t);
        for i in 0..30 {
            t += ms(16);
            s.drag((500.0, 500.0 - 4.0 * i as f32), t);
            s.tick(t, false);
        }
        assert!(s.scroll().is_some_and(|y| y > 120.0));
        assert_eq!(s.at(), 0.0);
        s.release(t, false);
        settle(&mut s, &mut t);
        assert_eq!(s.scroll(), None, "the page scrolls itself again");
    }

    #[test]
    fn a_drag_up_does_not_scroll_a_page_that_fits() {
        let (mut s, mut t) = strip();
        s.set_scroll_max(0.0);
        s.press((500.0, 500.0), 0.0, t);
        for i in 1..=10 {
            t += ms(16);
            s.drag((500.0, 500.0 - 20.0 * i as f32), t);
            s.tick(t, false);
            assert_eq!(s.scroll(), Some(0.0));
        }
        s.release(t, false);
        t += ms(16);
        s.tick(t, false);
        assert!(s.scroll().is_none_or(|y| y == 0.0));
    }

    #[test]
    fn reduced_motion_does_not_glide() {
        let (mut s, mut t) = strip();
        drag(&mut s, &mut t, -200.0, 16);
        s.release(t, true);
        assert!(!s.tick(t, true));
        assert!(s.at() < 0.6);
        s.key(1, t);
        s.tick(t, true);
        assert_eq!(s.at(), s.at().round());
    }
}
