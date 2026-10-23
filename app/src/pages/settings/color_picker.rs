//! Settings > Appearance colour picker (UI-17): the Custom swatch of the accent and the
//! background tint rows. A hue × saturation plane to drag on, a hex field and a preview of
//! the colour in both appearances. The theme keeps only the pick's hue and chroma and
//! chooses every lightness itself, so a pick can't make text unreadable.
//!
//! Dragging applies the colour live without saving; letting go saves it once.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, ElementId, Entity, Hsla,
    InteractiveElement as _, IntoElement as _, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, canvas, div, linear_color_stop, linear_gradient, px,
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

/// Which setting the picker edits.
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
}

/// The open picker, if any.
#[derive(Default)]
pub struct ColorPicker {
    open: Option<PickTarget>,
    hex: Option<Entity<InputState>>,
    _hex_changes: Option<Subscription>,
    /// Where the plane was laid out on the last frame.
    plane: Rc<Cell<Option<Bounds<Pixels>>>>,
    dragging: bool,
}

const PLANE_W: f32 = 240.0;
const PLANE_H: f32 = 132.0;
/// Hue stops across the plane (gpui gradients take two stops each).
const SEGMENTS: usize = 12;

/// The most vivid tone of hue `h` (oklch L and C at the gamut cusp), which the plane's top
/// edge shows so every hue reads at full strength.
fn cusp(h: f32) -> (f32, f32) {
    (30..=95)
        .map(|i| i as f32 / 100.0)
        .map(|l| (l, max_chroma(l, h)))
        .fold(
            (0.6, 0.0),
            |best, (l, c)| if c > best.1 { (l, c) } else { best },
        )
}

/// The colour at plane position (`x`, `y`), both 0..1: hue left to right, saturation from
/// full at the top to grey at the bottom.
fn plane_color(x: f32, y: f32) -> u32 {
    let h = x.clamp(0.0, 1.0) * 360.0;
    let (l, c) = cusp(h);
    hsla_to_rgb24(oklch(l, c * (1.0 - y.clamp(0.0, 1.0)), h))
}

/// Where `rgb` sits on the plane (inverse of [`plane_color`]).
fn plane_position(rgb: u32) -> (f32, f32) {
    let (_, c, h) = rgb_to_oklch(rgb);
    let (_, top) = cusp(h);
    let sat = if top > 0.0 { (c / top).min(1.0) } else { 0.0 };
    (h / 360.0, 1.0 - sat)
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
            PickTarget::Accent => AccentColor::Custom(rgb).pair(theme.appearance).0,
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
        let hex = target
            .hex(&self.state.read(cx).settings.appearance)
            .to_string();
        let input = match self.pages.colors.hex.clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
                self.pages.colors._hex_changes = Some(cx.subscribe_in(
                    &input,
                    window,
                    |this, input, ev: &InputEvent, window, cx| {
                        if matches!(ev, InputEvent::Change) {
                            let text = input.read(cx).value().to_string();
                            if let Some(rgb) = parse_hex(&text) {
                                this.pick_color(rgb, true, window, cx);
                            }
                        }
                    },
                ));
                self.pages.colors.hex = Some(input.clone());
                input
            }
        };
        // Opening selects the custom colour, so the swatch shows what the picker edits.
        self.pages.colors.open = Some(target);
        input.update(cx, |i, cx| i.set_value(hex.clone(), window, cx));
        if let Some(rgb) = parse_hex(&hex) {
            self.pick_color(rgb, true, window, cx);
        }
        self.select_open = None;
        cx.notify();
    }

    fn close_color_picker(&mut self, cx: &mut Context<Self>) {
        let picker = &mut self.pages.colors;
        picker.open = None;
        if std::mem::take(&mut picker.dragging) {
            crate::appearance::update(&self.state, cx, |_| {});
        }
        cx.notify();
    }

    /// Make `rgb` the open target's colour: live while dragging (`save` false), saved
    /// otherwise. Keeps the hex field in step.
    fn pick_color(&mut self, rgb: u32, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.pages.colors.open else {
            return;
        };
        let hex = format_hex(rgb);
        let a = &self.state.read(cx).settings.appearance;
        if target.selected(a) && parse_hex(target.hex(a)) == Some(rgb) {
            return;
        }
        let set = |a: &mut AppearanceSettings| target.store(a, hex.clone());
        if save {
            crate::appearance::update(&self.state, cx, set);
        } else {
            crate::appearance::preview(&self.state, cx, set);
        }
        if let Some(input) = self.pages.colors.hex.clone()
            && parse_hex(&input.read(cx).value()) != Some(rgb)
        {
            input.update(cx, |i, cx| i.set_value(hex.clone(), window, cx));
        }
        cx.notify();
    }

    /// Pick from the plane at window position `at`.
    fn pick_at(
        &mut self,
        at: Point<Pixels>,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(b) = self.pages.colors.plane.get() else {
            return;
        };
        let x = f32::from(at.x - b.left()) / f32::from(b.size.width);
        let y = f32::from(at.y - b.top()) / f32::from(b.size.height);
        self.pick_color(plane_color(x, y), save, window, cx);
    }

    fn color_picker_card(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        rgb: u32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (mx, my) = plane_position(rgb);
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
        let grey = oklch(0.62, 0.0, 0.0);
        let shell = cx.entity().downgrade();
        let dragging = self.pages.colors.dragging;
        let record = self.pages.colors.plane.clone();
        // Records the plane's bounds, and while dragging follows the pointer anywhere in the
        // window until the button comes up.
        let tracker = canvas(
            move |bounds, _, _| record.set(Some(bounds)),
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let moved = shell.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.pressed_button == Some(MouseButton::Left)
                    {
                        let _ = moved
                            .update(cx, |this, cx| this.pick_at(ev.position, false, window, cx));
                    }
                });
                let released = shell.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            this.pick_at(ev.position, false, window, cx);
                            this.pages.colors.dragging = false;
                            crate::appearance::update(&this.state, cx, |_| {});
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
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
        let plane = div()
            .id("color-plane")
            .relative()
            .w(px(PLANE_W))
            .h(px(PLANE_H))
            .rounded(px(8.0))
            .overflow_hidden()
            .cursor_crosshair()
            .child(hues)
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.0,
                linear_color_stop(grey.opacity(0.0), 0.0),
                linear_color_stop(grey, 1.0),
            )))
            .child(tracker)
            .child(marker)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.pages.colors.dragging = true;
                    this.pick_at(ev.position, false, window, cx);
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
                            "Seiton adjusts the brightness so text stays readable in light and dark."
                        }
                        PickTarget::Tint => {
                            "Light mode gets a pale version, dark mode a deep one, of the same hue."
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
    let sample = match target {
        PickTarget::Accent => Theme::new(
            appearance,
            AccentColor::Custom(rgb),
            Surface::Opaque,
            theme.tint,
        ),
        PickTarget::Tint => Theme::new(
            appearance,
            theme.accent_color,
            Surface::Opaque,
            Tint::Custom(rgb),
        ),
    };
    let label: SharedString = match appearance {
        Appearance::Dark => "Dark".into(),
        Appearance::Light => "Light".into(),
    };
    let accent_mark: Hsla = sample.accent;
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
        .child(div().size(px(8.0)).rounded_full().bg(accent_mark))
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_round_trips_its_colours() {
        for (x, y) in [(0.0, 0.0), (0.25, 0.1), (0.5, 0.5), (0.8, 0.3), (0.66, 0.0)] {
            let (px_, py) = plane_position(plane_color(x, y));
            assert!(
                (px_ - x).abs() < 0.02 || (x == 0.0 && px_ > 0.98),
                "x {x} -> {px_}"
            );
            assert!((py - y).abs() < 0.04, "y {y} -> {py}");
        }
    }

    #[test]
    fn bottom_edge_is_grey() {
        let (_, c, _) = rgb_to_oklch(plane_color(0.3, 1.0));
        assert!(c < 0.01);
    }
}
