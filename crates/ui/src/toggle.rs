//! Toggle switch.

use gpui::{AnimationExt as _, Div, ElementId, ParentElement as _, Styled as _, div, px};

use crate::motion::{TOGGLE, lerp};
use crate::theme::{Theme, ink};

const WIDTH: f32 = 36.0;
const HEIGHT: f32 = 20.0;
const THUMB: f32 = 16.0;
const INSET: f32 = 2.0;

/// A pill switch whose thumb glides over 180 ms when `on` flips. The caller owns
/// the click handler and the state; `id` must be unique per switch. Given an
/// `.id(..)` too it is a keyboard control: Space or Enter flips it.
pub fn toggle_switch(theme: &Theme, id: impl Into<ElementId>, on: bool) -> Div {
    let id: ElementId = id.into();
    let travel = WIDTH - THUMB - 2.0 * INSET;
    let off = if theme.appearance.is_dark() {
        0.24
    } else {
        0.32
    };
    let track = if on { theme.accent_strong } else { ink(off) };
    let thumb = div()
        .absolute()
        .top(px(INSET))
        .size(px(THUMB))
        .rounded_full()
        .bg(theme.thumb)
        // Keyed on `on` so each flip replays the travel from the old side.
        .with_animation(
            (id, if on { "on" } else { "off" }),
            TOGGLE.animation(),
            move |el, t| {
                let t = if on { t } else { 1.0 - t };
                el.left(px(INSET + lerp(0.0, travel, t)))
            },
        );
    crate::focus::control(div(), theme)
        .relative()
        .flex_none()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .rounded_full()
        .bg(track)
        .cursor_pointer()
        .child(thumb)
}
