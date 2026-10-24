//! G1 (MOTION.md 5): a two-finger horizontal swipe on a touchpad goes Back or Forward. A
//! round chevron follows the fingers in from the window edge and fills once the swipe is far
//! enough; letting go there commits. Mouse wheels (line deltas) never swipe.

use gpui::{
    Context, Div, ParentElement as _, ScrollDelta, ScrollWheelEvent, Styled as _, TouchPhase,
    Window, div, px,
};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::theme::Theme;

use crate::shell::Shell;

/// Travel that decides the swipe's axis.
const DECIDE: f32 = 8.0;
/// Travel past which letting go commits.
pub const COMMIT: f32 = 100.0;
const CHEVRON: f32 = 40.0;

/// One touchpad gesture, from its first event to the fingers lifting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Swipe {
    dx: f32,
    dy: f32,
    /// `Some(true)` horizontal (a swipe), `Some(false)` a vertical pan, `None` undecided.
    horizontal: Option<bool>,
}

/// What a gesture event did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeEnd {
    Back,
    Forward,
    Cancel,
}

impl Swipe {
    /// Add one event's travel. The axis is decided once, on the first [`DECIDE`] px: a pan
    /// that starts vertical stays a scroll however it bends.
    pub fn moved(&mut self, x: f32, y: f32) {
        self.dx += x;
        self.dy += y;
        if self.horizontal.is_none() && self.dx.hypot(self.dy) >= DECIDE {
            self.horizontal = Some(self.dx.abs() > self.dy.abs() * 1.5);
        }
    }

    /// Horizontal travel when this is a swipe.
    pub fn travel(&self) -> Option<f32> {
        (self.horizontal == Some(true)).then_some(self.dx)
    }

    /// The fingers lifted: fingers moving right go Back, left go Forward (the browser
    /// convention), when far enough.
    pub fn end(&self) -> SwipeEnd {
        match self.travel() {
            Some(dx) if dx >= COMMIT => SwipeEnd::Back,
            Some(dx) if dx <= -COMMIT => SwipeEnd::Forward,
            _ => SwipeEnd::Cancel,
        }
    }
}

impl Shell {
    /// Touchpad scroll events that bubbled to the shell root (G1).
    pub(crate) fn on_swipe_wheel(
        &mut self,
        ev: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ScrollDelta::Pixels(p) = ev.delta else {
            return;
        };
        // The Home shelf scrolls sideways itself.
        if self.state.read(cx).page() == crate::nav::Page::Home
            && self.pages.home_shelf.bounds().contains(&ev.position)
        {
            self.swipe = None;
            return;
        }
        match ev.touch_phase {
            TouchPhase::Started => self.swipe = Some(Swipe::default()),
            TouchPhase::Moved => {
                let swipe = self.swipe.get_or_insert_with(Swipe::default);
                swipe.moved(f32::from(p.x), f32::from(p.y));
                // A plain scroll redraws nothing here.
                if swipe.travel().is_none() {
                    return;
                }
            }
            // The system took the touch: unwind without navigating.
            TouchPhase::Cancelled => self.swipe = None,
            TouchPhase::Ended => {
                if let Some(swipe) = self.swipe.take() {
                    let can_back = self.state.read(cx).can_go_back();
                    let can_forward = self.state.read(cx).can_go_forward();
                    match swipe.end() {
                        SwipeEnd::Back if can_back => {
                            self.state.update(cx, |s, cx| s.go_back(cx));
                        }
                        SwipeEnd::Forward if can_forward => {
                            self.state.update(cx, |s, cx| s.go_forward(cx));
                        }
                        _ => {}
                    }
                }
            }
        }
        cx.notify();
    }

    /// The chevron at the window edge while a swipe is under way.
    pub(crate) fn render_swipe(&self, theme: &Theme, cx: &Context<Self>) -> Option<Div> {
        let dx = self.swipe?.travel()?;
        let back = dx > 0.0;
        let state = self.state.read(cx);
        if (back && !state.can_go_back()) || (!back && !state.can_go_forward()) {
            return None;
        }
        // Rubber-banded: half the finger travel, up to the commit point.
        let reach = (dx.abs() * 0.5).min(COMMIT * 0.6);
        let armed = dx.abs() >= COMMIT;
        let progress = (dx.abs() / COMMIT).min(1.0);
        let x = reach - CHEVRON;
        let el = div()
            .absolute()
            .top_1_2()
            .mt(px(-CHEVRON / 2.0))
            .size(px(CHEVRON))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.4 + 0.6 * progress)
            .bg(if armed {
                theme.accent
            } else {
                theme.float_bg()
            })
            .border_1()
            .border_color(theme.border_strong)
            .child(
                icon(if back {
                    Icon::ArrowLeft
                } else {
                    Icon::ArrowRight
                })
                .size(px(18.0))
                .text_color(if armed { theme.on_accent } else { theme.text }),
            );
        Some(if back {
            el.left(px(x))
        } else {
            el.right(px(x))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vertical_start_never_becomes_a_swipe() {
        let mut s = Swipe::default();
        s.moved(1.0, 10.0);
        s.moved(200.0, 0.0);
        assert_eq!(s.travel(), None);
        assert_eq!(s.end(), SwipeEnd::Cancel);
    }

    #[test]
    fn far_enough_commits_in_the_finger_direction() {
        let mut s = Swipe::default();
        s.moved(10.0, 1.0);
        assert_eq!(s.end(), SwipeEnd::Cancel);
        s.moved(95.0, 3.0);
        assert_eq!(s.end(), SwipeEnd::Back);
        let mut s = Swipe::default();
        s.moved(-120.0, 0.0);
        assert_eq!(s.end(), SwipeEnd::Forward);
    }
}
