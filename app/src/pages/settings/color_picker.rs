//! Settings > Appearance colour controls (UI-17, #161): the Background and Accent rows. Each
//! is a saturation slider and a swatch that opens a picker: a hue × lightness plane at the
//! row's saturation, a hex field and a preview. Every colour is stored exactly as shown.
//!
//! Dragging applies live without saving; letting go saves once.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, Entity, Hsla,
    InteractiveElement as _, IntoElement as _, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, canvas, div, linear_color_stop, linear_gradient, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use seiton_store::settings::AppearanceSettings;
use seiton_ui::menu::{float, popover_card};
use seiton_ui::theme::{
    Surface, Theme, format_hex, hairline, hsla_to_rgb24, layout, max_chroma, oklch, parse_hex,
    rgb_to_oklch, rgb24, saturation_of, with_saturation,
};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Which colour a picker or slider edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickTarget {
    Background,
    Accent,
}

impl PickTarget {
    fn hex(self, a: &AppearanceSettings) -> &str {
        match self {
            Self::Background => &a.background_color,
            Self::Accent => &a.accent_color,
        }
    }

    fn rgb(self, a: &AppearanceSettings) -> u32 {
        let (background, accent) = crate::appearance::colours(a);
        match self {
            Self::Background => background,
            Self::Accent => accent,
        }
    }

    fn store(self, a: &mut AppearanceSettings, rgb: u32) {
        let hex = format_hex(rgb);
        match self {
            Self::Background => a.background_color = hex,
            Self::Accent => a.accent_color = hex,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Accent => 1,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Accent => "accent",
        }
    }
}

/// What the pointer is dragging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drag {
    Plane,
    Slider(PickTarget),
}

type Slot = Rc<Cell<Option<Bounds<Pixels>>>>;

/// The open picker, if any, the drag in progress, and the hue each colour had when it last
/// had one (a grey keeps no hue, but turning its saturation back up should).
#[derive(Default)]
pub struct ColorPicker {
    open: Option<PickTarget>,
    hex: Option<Entity<InputState>>,
    _hex_changes: Option<Subscription>,
    /// Where the plane and the two sliders were laid out on the last frame.
    plane: Slot,
    sliders: [Slot; 2],
    drag: Option<Drag>,
    hues: [Option<f32>; 2],
}

const PLANE_W: f32 = 240.0;
const PLANE_H: f32 = 132.0;
/// Hue stops across the plane (gpui gradients take two stops each).
const SEGMENTS: usize = 12;
const SLIDER_W: f32 = 150.0;
const THUMB: f32 = 16.0;
/// The plane's top and bottom rows stop short of white and black, which have no hue.
const EDGE: f32 = 0.02;

/// The most vivid tone of hue `h` (oklch L and C at the gamut cusp), which the middle of
/// the plane shows.
fn cusp(h: f32) -> (f32, f32) {
    (30..=95)
        .map(|i| i as f32 / 100.0)
        .map(|l| (l, max_chroma(l, h)))
        .fold(
            (0.6, 0.0),
            |best, (l, c)| if c > best.1 { (l, c) } else { best },
        )
}

/// The oklch lightness at plane row `y` (0..1) for hue `h`: near white at the top, the full
/// colour in the middle, near black at the bottom.
fn plane_lightness(y: f32, h: f32) -> f32 {
    let (lc, _) = cusp(h);
    let y = y.clamp(EDGE, 1.0 - EDGE);
    if y < 0.5 {
        1.0 - (1.0 - lc) * y / 0.5
    } else {
        lc * (1.0 - (y - 0.5) / 0.5)
    }
}

/// The full-strength colour at plane position (`x`, `y`), both 0..1.
fn plane_color(x: f32, y: f32) -> u32 {
    let h = x.clamp(0.0, 1.0) * 360.0;
    let l = plane_lightness(y, h);
    hsla_to_rgb24(oklch(l, max_chroma(l, h), h))
}

/// The plane row of lightness `l` at hue `h` (inverse of [`plane_lightness`]).
fn plane_row(l: f32, h: f32) -> f32 {
    let (lc, _) = cusp(h);
    let y = if l >= lc {
        (1.0 - l) / (1.0 - lc) * 0.5
    } else {
        0.5 + (1.0 - l / lc) * 0.5
    };
    y.clamp(0.0, 1.0)
}

/// Where `p` falls across `b`, 0..1, leaving `inset` px at each end.
fn fraction(p: Pixels, b: Bounds<Pixels>, inset: f32) -> f32 {
    let w = (f32::from(b.size.width) - 2.0 * inset).max(1.0);
    ((f32::from(p - b.left()) - inset) / w).clamp(0.0, 1.0)
}

/// Records where its parent was laid out into `slot`, and while `dragging`, follows the
/// pointer anywhere in the window (calling `on` with `done` false) until the button comes
/// up (`done` true).
fn drag_tracker(
    slot: Slot,
    dragging: bool,
    shell: WeakEntity<Shell>,
    on: fn(&mut Shell, Point<Pixels>, bool, &mut Window, &mut Context<Shell>),
) -> impl gpui::IntoElement {
    canvas(
        move |bounds, _, _| slot.set(Some(bounds)),
        move |_, _, window, _| {
            if !dragging {
                return;
            }
            let moved = shell.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.pressed_button == Some(MouseButton::Left) {
                    let _ = moved.update(cx, |this, cx| on(this, ev.position, false, window, cx));
                }
            });
            let released = shell.clone();
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    let _ = released.update(cx, |this, cx| on(this, ev.position, true, window, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Shell {
    /// The hue `target` has, or had the last time it was not grey.
    fn pick_hue(&mut self, target: PickTarget, rgb: u32) -> f32 {
        let slot = &mut self.pages.colors.hues[target.index()];
        if saturation_of(rgb) > 0 {
            let h = rgb_to_oklch(rgb).2;
            *slot = Some(h);
            h
        } else {
            slot.unwrap_or(rgb_to_oklch(rgb).2)
        }
    }

    /// A colour row's control: its saturation slider, the value, and the swatch that opens
    /// the picker.
    pub(super) fn colour_control(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rgb = target.rgb(&self.state.read(cx).settings.appearance);
        let hue = self.pick_hue(target, rgb);
        let value = saturation_of(rgb);
        let sample = |s: u8| rgb24(with_saturation(rgb, hue, s));
        let dragging = self.pages.colors.drag == Some(Drag::Slider(target));
        let tracker = drag_tracker(
            self.pages.colors.sliders[target.index()].clone(),
            dragging,
            cx.entity().downgrade(),
            Shell::slider_moved,
        );
        let x = f32::from(value) / 100.0 * (SLIDER_W - THUMB);
        let slider = div()
            .id(format!("{}-saturation", target.id()))
            .relative()
            .w(px(SLIDER_W))
            .h(px(THUMB + 4.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .tooltip(seiton_ui::dialog::text_tooltip("Saturation"))
            .child(
                div()
                    .w_full()
                    .h(px(8.0))
                    .rounded_full()
                    .border_1()
                    .border_color(hairline(0.12))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(sample(0), 0.0),
                        linear_color_stop(sample(100), 1.0),
                    )),
            )
            .child(tracker)
            .child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(2.0))
                    .size(px(THUMB))
                    .rounded_full()
                    .border_2()
                    .border_color(gpui::white())
                    .shadow_sm()
                    .bg(rgb24(rgb)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.pages.colors.drag = Some(Drag::Slider(target));
                    this.slider_moved(ev.position, false, window, cx);
                }),
            );
        let open = self.pages.colors.open == Some(target);
        let id = match target {
            PickTarget::Background => "background-swatch",
            PickTarget::Accent => "accent-swatch",
        };
        let swatch = div()
            .id(id)
            .size(px(26.0))
            .rounded_full()
            .cursor_pointer()
            .border_2()
            .border_color(if open {
                theme.text
            } else {
                theme.border_strong
            })
            .bg(rgb24(rgb))
            .tooltip(seiton_ui::dialog::text_tooltip("Pick a colour…"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_color_picker(target, window, cx);
            }));
        let mut picker = div().relative().child(swatch);
        if open {
            picker = picker.child(float(
                (id, 1usize),
                self.color_picker_card(theme, target, rgb, hue, cx),
                30.0,
                cx.listener(|this, _, _, cx| this.close_color_picker(cx)),
            ));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(slider)
            .child(
                div()
                    .w(px(34.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(format!("{value}%")),
            )
            .child(picker)
            .into_any_element()
    }

    fn toggle_color_picker(
        &mut self,
        target: PickTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pages.colors.open == Some(target) {
            self.close_color_picker(cx);
            return;
        }
        let input = match self.pages.colors.hex.clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
                self.pages.colors._hex_changes =
                    Some(
                        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
                            if matches!(ev, InputEvent::Change) {
                                let text = input.read(cx).value().to_string();
                                if let Some(rgb) = parse_hex(&text) {
                                    this.typed_color(rgb, cx);
                                }
                            }
                        }),
                    );
                self.pages.colors.hex = Some(input.clone());
                input
            }
        };
        self.pages.colors.open = Some(target);
        let hex = target
            .hex(&self.state.read(cx).settings.appearance)
            .to_string();
        input.update(cx, |i, cx| i.set_value(hex, window, cx));
        self.select_open = None;
        cx.notify();
    }

    fn close_color_picker(&mut self, cx: &mut Context<Self>) {
        let picker = &mut self.pages.colors;
        picker.open = None;
        if picker.drag.take().is_some() {
            crate::appearance::update(&self.state, cx, |_| {});
        }
        cx.notify();
    }

    /// Set `target` to `rgb`: live while dragging (`save` false), saved otherwise.
    fn set_colour(&self, target: PickTarget, rgb: u32, save: bool, cx: &mut Context<Self>) {
        let set = |a: &mut AppearanceSettings| target.store(a, rgb);
        if save {
            crate::appearance::update(&self.state, cx, set);
        } else {
            crate::appearance::preview(&self.state, cx, set);
        }
        cx.notify();
    }

    /// Point the hex field at the open picker's colour, unless it already says that.
    fn sync_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(target), Some(input)) = (self.pages.colors.open, self.pages.colors.hex.clone())
        else {
            return;
        };
        let rgb = target.rgb(&self.state.read(cx).settings.appearance);
        if parse_hex(&input.read(cx).value()) != Some(rgb) {
            input.update(cx, |i, cx| i.set_value(format_hex(rgb), window, cx));
        }
    }

    /// A colour typed into the hex field, used as typed.
    fn typed_color(&mut self, rgb: u32, cx: &mut Context<Self>) {
        let Some(target) = self.pages.colors.open else {
            return;
        };
        if target.rgb(&self.state.read(cx).settings.appearance) != rgb {
            self.set_colour(target, rgb, true, cx);
        }
    }

    /// The pointer on the open picker's plane at window position `at`: its hue and
    /// lightness, at the colour's current saturation.
    fn plane_moved(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(target), Some(b)) = (self.pages.colors.open, self.pages.colors.plane.get())
        else {
            return;
        };
        let x = fraction(at.x, b, 0.0);
        let y = f32::from(at.y - b.top()) / f32::from(b.size.height);
        let h = x * 360.0;
        self.pages.colors.hues[target.index()] = Some(h);
        let current = target.rgb(&self.state.read(cx).settings.appearance);
        let rgb = with_saturation(plane_color(x, y), h, saturation_of(current));
        if done {
            self.pages.colors.drag = None;
        }
        self.set_colour(target, rgb, done, cx);
        self.sync_hex(window, cx);
    }

    /// The pointer on a saturation slider at window position `at`.
    fn slider_moved(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Drag::Slider(target)) = self.pages.colors.drag else {
            return;
        };
        let Some(b) = self.pages.colors.sliders[target.index()].get() else {
            return;
        };
        if done {
            self.pages.colors.drag = None;
        }
        let current = target.rgb(&self.state.read(cx).settings.appearance);
        let hue = self.pick_hue(target, current);
        let value = (fraction(at.x, b, THUMB / 2.0) * 100.0).round() as u8;
        self.set_colour(target, with_saturation(current, hue, value), done, cx);
        self.sync_hex(window, cx);
    }

    fn color_picker_card(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        rgb: u32,
        hue: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (l, _, _) = rgb_to_oklch(rgb);
        let (mx, my) = (hue / 360.0, plane_row(l, hue));
        let stop = |i: usize| {
            let h = i as f32 * 360.0 / SEGMENTS as f32;
            let (l, c) = cusp(h);
            oklch(l, c, h)
        };
        let hues = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .children((0..SEGMENTS).map(|i| {
                div().flex_1().h_full().bg(linear_gradient(
                    90.0,
                    linear_color_stop(stop(i), 0.0),
                    linear_color_stop(stop(i + 1), 1.0),
                ))
            }));
        let tracker = drag_tracker(
            self.pages.colors.plane.clone(),
            self.pages.colors.drag == Some(Drag::Plane),
            cx.entity().downgrade(),
            Shell::plane_moved,
        );
        let marker = div()
            .absolute()
            .left(px(mx * PLANE_W - 7.0))
            .top(px(my * PLANE_H - 7.0))
            .size(px(14.0))
            .rounded_full()
            .border_2()
            .border_color(gpui::white())
            .shadow_sm()
            .bg(rgb24(rgb));
        // Lighter towards the top, darker towards the bottom.
        let (white, black) = (gpui::white(), gpui::black());
        let plane = div()
            .id("color-plane")
            .relative()
            .w(px(PLANE_W))
            .h(px(PLANE_H))
            .rounded(px(8.0))
            .overflow_hidden()
            .cursor_crosshair()
            .child(hues)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h_1_2()
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(white, 0.0),
                        linear_color_stop(white.opacity(0.0), 1.0),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h_1_2()
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(black.opacity(0.0), 0.0),
                        linear_color_stop(black, 1.0),
                    )),
            )
            .child(tracker)
            .child(marker)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.pages.colors.drag = Some(Drag::Plane);
                    this.plane_moved(ev.position, false, window, cx);
                }),
            );
        let hex = self.pages.colors.hex.clone();
        let title = match target {
            PickTarget::Background => "Background",
            PickTarget::Accent => "Accent",
        };
        popover_card(theme)
            .w(px(PLANE_W + 2.0 * layout::CARD_INSET))
            .gap(px(10.0))
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(plane)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .children(hex.map(|hex| hex_field(theme, &hex)))
                    .child(div().flex_1())
                    .child(preview_chip(theme)),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.text_faint)
                    .child("Saturation is the slider beside the swatch."),
            )
    }
}

/// The hex field: [`seiton_ui::input::search_field`]'s frame without the magnifier.
fn hex_field(theme: &Theme, state: &Entity<InputState>) -> AnyElement {
    div()
        .w(px(100.0))
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(8.0))
        .border_1()
        .border_color(hairline(0.08))
        .bg(seiton_ui::theme::ink(0.04))
        .text_size(ui_size(layout::TEXT_BODY))
        .text_color(theme.text)
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}

/// A small sample of the current theme: its text and accent on its page.
fn preview_chip(theme: &Theme) -> AnyElement {
    let sample = Theme::new(theme.background, theme.accent_pick, Surface::Opaque);
    let dot = |c: Hsla| div().size(px(8.0)).rounded_full().bg(c);
    div()
        .h(px(26.0))
        .px(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(hairline(0.12))
        .bg(sample.bg)
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(sample.text)
        .child(dot(sample.accent_strong))
        .child("Aa")
        .child(div().text_color(sample.accent).child("Aa"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_round_trips_its_lightness() {
        for (x, y) in [(0.0, 0.5), (0.25, 0.1), (0.5, 0.5), (0.8, 0.3), (0.66, 0.8)] {
            let h = x * 360.0;
            let (l, _, _) = rgb_to_oklch(plane_color(x, y));
            assert!((plane_row(l, h) - y).abs() < 0.04, "y {y}");
        }
    }

    #[test]
    fn plane_runs_light_to_dark_at_full_strength() {
        let (top, _, _) = rgb_to_oklch(plane_color(0.3, 0.0));
        let (bottom, _, _) = rgb_to_oklch(plane_color(0.3, 1.0));
        assert!(top > 0.95 && bottom < 0.05, "{top} {bottom}");
        assert_eq!(saturation_of(plane_color(29.0 / 360.0, 0.5)), 100);
    }
}
