//! Settings > Appearance colour controls (UI-17): the Custom swatch of the accent and the
//! background tint rows, and the two saturation sliders.
//!
//! The accent picker is a hue × lightness plane at full strength, plus a hex field; how
//! vivid the colour ends up is the Accent saturation slider, so a pick is used exactly as
//! the plane, the slider and the hex field show it. The tint picker only chooses a hue
//! (light and dark mode set the brightness of the backgrounds), and its strength is the
//! Background saturation slider.
//!
//! Dragging applies live without saving; letting go saves once.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement as _, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, canvas, div, linear_color_stop, linear_gradient, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use seiton_store::settings::{AccentPreset, AppearanceSettings, BackgroundTint};
use seiton_ui::menu::{float, popover_card};
use seiton_ui::theme::{
    AccentColor, Appearance, Surface, Theme, Tint, format_hex, hairline, hsla_to_rgb24, layout,
    max_chroma, oklch, parse_hex, rgb_to_oklch, rgb24,
};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Which setting a picker or slider edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickTarget {
    Accent,
    Tint,
}

impl PickTarget {
    fn hex(self, a: &AppearanceSettings) -> &str {
        match self {
            Self::Accent => &a.accent_custom,
            Self::Tint => &a.tint_custom,
        }
    }

    /// Select the custom colour and store `hex` as it.
    fn store(self, a: &mut AppearanceSettings, hex: String) {
        match self {
            Self::Accent => {
                a.accent = AccentPreset::Custom;
                a.accent_custom = hex;
            }
            Self::Tint => {
                a.background_tint = BackgroundTint::Custom;
                a.tint_custom = hex;
            }
        }
    }

    fn selected(self, a: &AppearanceSettings) -> bool {
        match self {
            Self::Accent => a.accent == AccentPreset::Custom,
            Self::Tint => a.background_tint == BackgroundTint::Custom,
        }
    }

    fn saturation(self, a: &AppearanceSettings) -> u8 {
        match self {
            Self::Accent => a.accent_saturation,
            Self::Tint => a.tint_saturation,
        }
    }

    fn set_saturation(self, a: &mut AppearanceSettings, value: u8) {
        match self {
            Self::Accent => a.accent_saturation = value,
            Self::Tint => a.tint_saturation = value,
        }
    }

    /// The colour the hex field shows: the accent as it is used (the pick at the slider's
    /// saturation), or the picked tint.
    fn shown_hex(self, a: &AppearanceSettings) -> String {
        let rgb = parse_hex(self.hex(a)).unwrap_or(0x808080);
        match self {
            Self::Accent => format_hex(at_saturation(rgb, a.accent_saturation)),
            Self::Tint => format_hex(rgb),
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Accent => 0,
            Self::Tint => 1,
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

/// The open picker, if any, and the drag in progress.
#[derive(Default)]
pub struct ColorPicker {
    open: Option<PickTarget>,
    hex: Option<Entity<InputState>>,
    _hex_changes: Option<Subscription>,
    /// Where the plane and the two sliders were laid out on the last frame.
    plane: Slot,
    sliders: [Slot; 2],
    drag: Option<Drag>,
}

const PLANE_W: f32 = 240.0;
const PLANE_H: f32 = 132.0;
/// Height of the tint's hue strip.
const STRIP_H: f32 = 28.0;
/// Hue stops across the plane (gpui gradients take two stops each).
const SEGMENTS: usize = 12;
const SLIDER_W: f32 = 180.0;
const THUMB: f32 = 16.0;
/// The plane's top and bottom rows stop short of white and black, which have no hue.
const EDGE: f32 = 0.04;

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

/// `rgb`'s lightness and hue at the most chroma the screen shows for them.
fn full_strength(rgb: u32) -> u32 {
    let (l, _, h) = rgb_to_oklch(rgb);
    hsla_to_rgb24(oklch(l, max_chroma(l, h), h))
}

/// A full-strength `rgb` at `saturation` (0-100), as [`AccentColor::tones`] uses it.
fn at_saturation(rgb: u32, saturation: u8) -> u32 {
    let (l, _, h) = rgb_to_oklch(rgb);
    let s = f32::from(saturation.min(100)) / 100.0;
    hsla_to_rgb24(oklch(l, s * max_chroma(l, h), h))
}

/// The colour at plane position (`x`, `y`), both 0..1: hue left to right; from near white
/// at the top through the full colour in the middle to near black at the bottom, each at
/// the most chroma its lightness holds.
fn plane_color(x: f32, y: f32) -> u32 {
    let h = x.clamp(0.0, 1.0) * 360.0;
    let (lc, _) = cusp(h);
    let y = y.clamp(EDGE, 1.0 - EDGE);
    let l = if y < 0.5 {
        1.0 - (1.0 - lc) * y / 0.5
    } else {
        lc * (1.0 - (y - 0.5) / 0.5)
    };
    hsla_to_rgb24(oklch(l, max_chroma(l, h), h))
}

/// Where `rgb` sits on the plane (inverse of [`plane_color`]).
fn plane_position(rgb: u32) -> (f32, f32) {
    let (l, _, h) = rgb_to_oklch(rgb);
    let (lc, _) = cusp(h);
    let y = if l >= lc {
        (1.0 - l) / (1.0 - lc) * 0.5
    } else {
        0.5 + (1.0 - l / lc) * 0.5
    };
    (h / 360.0, y.clamp(0.0, 1.0))
}

/// The full-strength colour of hue strip position `x`.
fn strip_color(x: f32) -> u32 {
    let h = x.clamp(0.0, 1.0) * 360.0;
    let (l, c) = cusp(h);
    hsla_to_rgb24(oklch(l, c, h))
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
    /// The Custom swatch closing a swatch row, with the picker under it while open.
    pub(super) fn custom_swatch(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = self.state.read(cx).settings.appearance.clone();
        let rgb = parse_hex(target.hex(&a)).unwrap_or(0x808080);
        let shown = match target {
            PickTarget::Accent => rgb24(rgb),
            PickTarget::Tint => Tint::Custom(rgb).swatch(theme.appearance),
        };
        let selected = target.selected(&a);
        let open = self.pages.colors.open == Some(target);
        let id = match target {
            PickTarget::Accent => "accent-custom",
            PickTarget::Tint => "tint-custom",
        };
        let swatch = div()
            .id(id)
            .size(px(22.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .border_2()
            .border_color(if selected || open {
                theme.text
            } else {
                gpui::transparent_black()
            })
            .tooltip(seiton_ui::dialog::text_tooltip("Custom colour…"))
            // A rainbow ring around the picked colour marks the swatch that opens a picker.
            .child(
                div()
                    .size(px(16.0))
                    .rounded_full()
                    .bg(linear_gradient(
                        135.0,
                        linear_color_stop(rgb24(0xff4d6d), 0.0),
                        linear_color_stop(rgb24(0x4d7cff), 1.0),
                    ))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(10.0)).rounded_full().bg(shown)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_color_picker(target, window, cx);
            }));
        let mut el = div().relative().child(swatch);
        if open {
            el = el.child(float(
                (id, 1usize),
                self.color_picker_card(theme, target, rgb, cx),
                30.0,
                cx.listener(|this, _, _, cx| {
                    this.close_color_picker(cx);
                }),
            ));
        }
        el.into_any_element()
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
        // Opening selects the custom colour, so the swatch shows what the picker edits.
        let hex = target
            .hex(&self.state.read(cx).settings.appearance)
            .to_string();
        crate::appearance::update(&self.state, cx, |a| target.store(a, hex));
        let shown = target.shown_hex(&self.state.read(cx).settings.appearance);
        input.update(cx, |i, cx| i.set_value(shown, window, cx));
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

    /// Change the appearance: live while dragging (`save` false), saved otherwise.
    fn set_colors(
        &self,
        save: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut AppearanceSettings),
    ) {
        if save {
            crate::appearance::update(&self.state, cx, f);
        } else {
            crate::appearance::preview(&self.state, cx, f);
        }
        cx.notify();
    }

    /// Point the hex field at what the open picker now shows, unless it already says that.
    fn sync_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(target), Some(input)) = (self.pages.colors.open, self.pages.colors.hex.clone())
        else {
            return;
        };
        let shown = target.shown_hex(&self.state.read(cx).settings.appearance);
        if parse_hex(&input.read(cx).value()) != parse_hex(&shown) {
            input.update(cx, |i, cx| i.set_value(shown, window, cx));
        }
    }

    /// A colour typed into the hex field. An accent becomes exactly that colour: its
    /// lightness and hue as the pick, its saturation on the slider.
    fn typed_color(&mut self, rgb: u32, cx: &mut Context<Self>) {
        let Some(target) = self.pages.colors.open else {
            return;
        };
        let a = &self.state.read(cx).settings.appearance;
        if parse_hex(&target.shown_hex(a)) == Some(rgb) {
            return;
        }
        self.set_colors(true, cx, |a| match target {
            PickTarget::Accent => {
                a.accent_saturation = AccentColor::saturation_of(rgb);
                target.store(a, format_hex(full_strength(rgb)));
            }
            PickTarget::Tint => target.store(a, format_hex(rgb)),
        });
    }

    /// The pointer on the open picker's plane (or hue strip) at window position `at`.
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
        let rgb = match target {
            PickTarget::Accent => {
                let y = f32::from(at.y - b.top()) / f32::from(b.size.height);
                plane_color(x, y)
            }
            PickTarget::Tint => strip_color(x),
        };
        if done {
            self.pages.colors.drag = None;
        }
        self.set_colors(done, cx, |a| target.store(a, format_hex(rgb)));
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
        let colors = &mut self.pages.colors;
        let Some(Drag::Slider(target)) = colors.drag else {
            return;
        };
        let Some(b) = colors.sliders[target.index()].get() else {
            return;
        };
        if done {
            colors.drag = None;
        }
        let value = (fraction(at.x, b, THUMB / 2.0) * 100.0).round() as u8;
        self.set_colors(done, cx, |a| target.set_saturation(a, value));
        self.sync_hex(window, cx);
    }

    /// A saturation slider (0-100) for the accent or the background tint: a track from grey
    /// to the colour at full strength, with the current value beside it.
    pub(super) fn saturation_slider(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = &self.state.read(cx).settings.appearance;
        let value = target.saturation(a);
        let appearance = theme.appearance;
        let sample: Box<dyn Fn(u8) -> Hsla> = match target {
            PickTarget::Accent => {
                let accent = crate::appearance::accent(a.accent, &a.accent_custom);
                Box::new(move |s| accent.tones(appearance, s).fill)
            }
            PickTarget::Tint => {
                let tint = crate::appearance::tint(a.background_tint, &a.tint_custom);
                Box::new(move |s| tint.swatch_at(appearance, s))
            }
        };
        let id = match target {
            PickTarget::Accent => "accent-saturation",
            PickTarget::Tint => "tint-saturation",
        };
        let dragging = self.pages.colors.drag == Some(Drag::Slider(target));
        let tracker = drag_tracker(
            self.pages.colors.sliders[target.index()].clone(),
            dragging,
            cx.entity().downgrade(),
            Shell::slider_moved,
        );
        let x = f32::from(value) / 100.0 * (SLIDER_W - THUMB);
        let track = div()
            .id(id)
            .relative()
            .w(px(SLIDER_W))
            .h(px(THUMB + 4.0))
            .flex()
            .items_center()
            .cursor_pointer()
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
                    .bg(sample(value)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.pages.colors.drag = Some(Drag::Slider(target));
                    this.slider_moved(ev.position, false, window, cx);
                }),
            );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(track)
            .child(
                div()
                    .w(px(36.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(format!("{value}%")),
            )
            .into_any_element()
    }

    fn color_picker_card(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        rgb: u32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (mx, my) = match target {
            PickTarget::Accent => plane_position(rgb),
            PickTarget::Tint => (rgb_to_oklch(rgb).2 / 360.0, 0.5),
        };
        let h = match target {
            PickTarget::Accent => PLANE_H,
            PickTarget::Tint => STRIP_H,
        };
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
        let marker_rgb = match target {
            PickTarget::Accent => rgb,
            PickTarget::Tint => strip_color(mx),
        };
        let marker = div()
            .absolute()
            .left(px(mx * PLANE_W - 7.0))
            .top(px(my * h - 7.0))
            .size(px(14.0))
            .rounded_full()
            .border_2()
            .border_color(gpui::white())
            .shadow_sm()
            .bg(rgb24(marker_rgb));
        let mut plane = div()
            .id("color-plane")
            .relative()
            .w(px(PLANE_W))
            .h(px(h))
            .rounded(px(8.0))
            .overflow_hidden()
            .cursor_crosshair()
            .child(hues);
        if target == PickTarget::Accent {
            // Lighter towards the top, darker towards the bottom.
            let (white, black) = (gpui::white(), gpui::black());
            plane =
                plane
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
                    .child(div().absolute().bottom_0().left_0().w_full().h_1_2().bg(
                        linear_gradient(
                            180.0,
                            linear_color_stop(black.opacity(0.0), 0.0),
                            linear_color_stop(black, 1.0),
                        ),
                    ));
        }
        let plane = plane.child(tracker).child(marker).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                this.pages.colors.drag = Some(Drag::Plane);
                this.plane_moved(ev.position, false, window, cx);
            }),
        );
        let hex = self.pages.colors.hex.clone();
        let title = match target {
            PickTarget::Accent => "Custom accent",
            PickTarget::Tint => "Custom background tint",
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
                    .child(preview_chip(theme, target, rgb, Appearance::Dark))
                    .child(preview_chip(theme, target, rgb, Appearance::Light)),
            )
            .child(
                div()
                    .text_size(ui_size(layout::TEXT_TINY))
                    .text_color(theme.text_faint)
                    .child(match target {
                        PickTarget::Accent => {
                            "Used exactly as picked. Accent saturation sets how vivid it is."
                        }
                        PickTarget::Tint => {
                            "Pick a hue: light mode gets a pale version, dark mode a deep one. \
                             Background saturation sets how strong it is."
                        }
                    }),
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

/// A small sample of the pick in `appearance`: the page tone with the accent (or the
/// tint's planes) on it, labelled Dark or Light.
fn preview_chip(theme: &Theme, target: PickTarget, rgb: u32, appearance: Appearance) -> AnyElement {
    let accent = (theme.accent_color, theme.accent_saturation);
    let tint = (theme.tint, theme.tint_saturation);
    let sample = match target {
        PickTarget::Accent => Theme::new(
            appearance,
            (AccentColor::Custom(rgb), theme.accent_saturation),
            Surface::Opaque,
            tint,
        ),
        PickTarget::Tint => Theme::new(
            appearance,
            accent,
            Surface::Opaque,
            (Tint::Custom(rgb), theme.tint_saturation),
        ),
    };
    let label: SharedString = match appearance {
        Appearance::Dark => "Dark".into(),
        Appearance::Light => "Light".into(),
    };
    div()
        .id(ElementId::from(SharedString::from(format!(
            "color-preview-{label}"
        ))))
        .h(px(26.0))
        .px(px(8.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(hairline(0.12))
        .bg(sample.surface)
        .text_size(ui_size(layout::TEXT_TINY))
        .text_color(sample.text)
        .child(div().size(px(8.0)).rounded_full().bg(sample.accent_strong))
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_round_trips_its_colours() {
        for (x, y) in [(0.0, 0.5), (0.25, 0.1), (0.5, 0.5), (0.8, 0.3), (0.66, 0.8)] {
            let (px_, py) = plane_position(plane_color(x, y));
            assert!(
                (px_ - x).abs() < 0.02 || (x == 0.0 && px_ > 0.98),
                "x {x} -> {px_}"
            );
            assert!((py - y).abs() < 0.04, "y {y} -> {py}");
        }
    }

    #[test]
    fn plane_runs_light_to_dark_at_full_strength() {
        let (top, _, _) = rgb_to_oklch(plane_color(0.3, 0.0));
        let (bottom, _, _) = rgb_to_oklch(plane_color(0.3, 1.0));
        assert!(top > 0.9 && bottom < 0.15, "{top} {bottom}");
        let red = plane_color(29.0 / 360.0, 0.5);
        assert_eq!(full_strength(red), red);
    }

    #[test]
    fn saturation_reproduces_a_typed_colour() {
        for rgb in [0xff0000, 0xd01020, 0x806070, 0x3a0a10, 0x2f6f8f] {
            let s = AccentColor::saturation_of(rgb);
            let back = at_saturation(full_strength(rgb), s);
            let near = [16, 8, 0]
                .iter()
                .all(|sh| ((rgb >> sh & 0xff) as i32 - (back >> sh & 0xff) as i32).abs() <= 3);
            assert!(near, "{rgb:06x} -> {s} -> {back:06x}");
        }
    }
}
