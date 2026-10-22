//! Slider (UI-17 theme knobs): gpui-base's headless slider in Zeron's look. The caller
//! owns the [`SliderState`] entity and subscribes to its [`SliderEvent`]s: `Change`
//! while dragging (apply live), `Release` once at the end (persist). Arrow keys step it
//! (Shift: ten steps) and emit `Release` per press.

use gpui::{
    App, Div, ElementId, Entity, Hsla, InteractiveElement as _, KeyDownEvent, ParentElement as _,
    Stateful, Styled as _, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px, relative,
};
pub use gpui_base::slider::{SliderEvent, SliderState, SliderValue};
use gpui_base::{Slider, SliderIndicator, SliderThumb, SliderTrack};

use crate::theme::{Theme, hairline, ink};

const TRACK_H: f32 = 6.0;
/// Gradient tracks are taller so their colours read.
const STRIP_H: f32 = 10.0;
const THUMB: f32 = 16.0;

/// What the track shows.
#[derive(Clone, Debug)]
pub enum SliderFill {
    /// A muted track filled with the accent up to the thumb.
    Accent,
    /// A strip through these colours, evenly spaced (hue wheels, strength ramps).
    Strip(Vec<Hsla>),
}

/// A horizontal slider `width` px wide over `state`. `id` must be unique per slider.
pub fn slider(
    theme: &Theme,
    id: impl Into<ElementId>,
    state: &Entity<SliderState>,
    fill: SliderFill,
    width: f32,
    cx: &App,
) -> Stateful<Div> {
    let percentage = state.read(cx).percentage().end;
    let strip = matches!(fill, SliderFill::Strip(_));
    let track_h = if strip { STRIP_H } else { TRACK_H };
    let bar = match fill {
        SliderFill::Accent => div()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(relative(percentage))
            .rounded_full()
            .bg(theme.accent_strong),
        SliderFill::Strip(colors) => strip_el(&colors),
    };
    let thumb = SliderThumb::new(state)
        .absolute()
        .top(px((track_h - THUMB) / 2.0))
        .left(relative(percentage))
        .ml(px(-THUMB / 2.0))
        .size(px(THUMB))
        .rounded_full()
        .bg(theme.thumb)
        .border_1()
        .border_color(hairline(0.18))
        .shadow_sm()
        .cursor_grab();
    let keys = state.clone();
    crate::focus::control(div(), theme)
        .id(id)
        .flex_none()
        .w(px(width))
        .rounded(px(4.0))
        .on_key_down(move |ev: &KeyDownEvent, window, cx| step(&keys, ev, window, cx))
        .child(
            Slider::new(state).w_full().child(
                SliderTrack::new(state)
                    .flex()
                    .items_center()
                    .h(px(THUMB + 4.0))
                    .w_full()
                    .cursor_pointer()
                    .child(
                        SliderIndicator::new(state)
                            .relative()
                            .w_full()
                            .h(px(track_h))
                            .rounded_full()
                            .when(!strip, |el| el.bg(ink(0.16)))
                            .child(bar)
                            .child(thumb),
                    ),
            ),
        )
}

/// A rounded strip through `colors`: one two-stop gradient per neighbouring pair.
fn strip_el(colors: &[Hsla]) -> Div {
    let segments = colors.len().saturating_sub(1).max(1);
    div()
        .absolute()
        .inset_0()
        .rounded_full()
        .overflow_hidden()
        .flex()
        .flex_row()
        .border_1()
        .border_color(hairline(0.10))
        .children((0..segments).map(|i| {
            let from = colors.get(i).copied().unwrap_or_default();
            let to = colors.get(i + 1).copied().unwrap_or(from);
            div().flex_1().h_full().bg(linear_gradient(
                90.0,
                linear_color_stop(from, 0.0),
                linear_color_stop(to, 1.0),
            ))
        }))
}

/// Arrow keys move the slider a step (Shift: ten); Home and End jump to the ends.
fn step(state: &Entity<SliderState>, ev: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let s = state.read(cx);
    let (value, step, min, max) = (
        s.value().end(),
        s.step_value(),
        s.min_value(),
        s.max_value(),
    );
    let by = if ev.keystroke.modifiers.shift {
        step * 10.0
    } else {
        step
    };
    let next = match ev.keystroke.key.as_str() {
        "left" | "down" => value - by,
        "right" | "up" => value + by,
        "home" => min,
        "end" => max,
        _ => return,
    }
    .clamp(min, max);
    cx.stop_propagation();
    if next == value {
        return;
    }
    state.update(cx, |s, cx| {
        s.set_value(next, window, cx);
        cx.emit(SliderEvent::Release(SliderValue::Single(next)));
    });
}
