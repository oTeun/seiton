//! Settings > Appearance colour controls (UI-17, #161): the Background and Accent rows. Each
//! shows its colour and hex and opens a picker: hue, saturation and brightness sliders, a hex
//! field and a preview. Every colour is stored exactly as shown.
//!
//! The sliders' positions are saved with the colour, so dragging brightness down to black or
//! saturation down to grey keeps the hue for when it comes back. Saturation and brightness
//! run on a gentle curve that gives the low end more travel, where dark backgrounds and
//! muted tints live.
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
use seiton_store::settings::{AppearanceSettings, Hsb};
use seiton_ui::menu::{colour_trigger, float, popover_card};
use seiton_ui::theme::{
    Surface, Theme, format_hex, hairline, hsb_to_rgb, layout, max_chroma, oklch, parse_hex,
    rgb_to_hsb, rgb24,
};
use seiton_ui::typography::ui_size;

use crate::shell::Shell;

/// Which colour a picker edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickTarget {
    Background,
    Accent,
}

impl PickTarget {
    fn rgb(self, a: &AppearanceSettings) -> u32 {
        let (background, accent) = crate::appearance::colours(a);
        match self {
            Self::Background => background,
            Self::Accent => accent,
        }
    }

    fn saved(self, a: &AppearanceSettings) -> Option<Hsb> {
        match self {
            Self::Background => a.background_hsb,
            Self::Accent => a.accent_hsb,
        }
    }

    /// The sliders for this colour: the saved ones while they still give it, otherwise
    /// read from the colour.
    fn sliders(self, a: &AppearanceSettings) -> Hsb {
        let rgb = self.rgb(a);
        match self.saved(a) {
            Some(saved) if near(to_rgb(saved), rgb) => saved,
            saved => from_rgb(rgb, saved),
        }
    }

    fn store(self, a: &mut AppearanceSettings, rgb: u32, hsb: Hsb) {
        let hex = format_hex(rgb);
        match self {
            Self::Background => (a.background_color, a.background_hsb) = (hex, Some(hsb)),
            Self::Accent => (a.accent_color, a.accent_hsb) = (hex, Some(hsb)),
        }
    }

    /// Set the colour to exactly `rgb` (typed, or a preset), keeping the saved hue and
    /// saturation where `rgb` has none.
    pub fn set_rgb(self, a: &mut AppearanceSettings, rgb: u32) {
        let hsb = from_rgb(rgb, self.saved(a));
        self.store(a, rgb, hsb);
    }

    fn title(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Accent => "Accent",
        }
    }
}

/// One of the picker's sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Hue,
    Saturation,
    Brightness,
}

impl Channel {
    const ALL: [Self; 3] = [Self::Hue, Self::Saturation, Self::Brightness];

    fn max(self) -> f32 {
        match self {
            Self::Hue => 360.0,
            Self::Saturation | Self::Brightness => 100.0,
        }
    }

    /// The slider's curve: its value is `max · position^curve`, so a curve above 1 gives the
    /// low end more travel. Brightness at a quarter of the way is 12% (#060606).
    fn curve(self) -> f32 {
        match self {
            Self::Hue => 1.0,
            Self::Saturation => 1.3,
            Self::Brightness => 1.5,
        }
    }

    /// The value at slider position `p` (0..1), to a tenth.
    fn value_at(self, p: f32) -> f32 {
        (self.max() * p.clamp(0.0, 1.0).powf(self.curve()) * 10.0).round() / 10.0
    }

    /// The slider position (0..1) of `value`.
    fn position(self, value: f32) -> f32 {
        (value / self.max())
            .clamp(0.0, 1.0)
            .powf(1.0 / self.curve())
    }

    fn get(self, hsb: Hsb) -> f32 {
        match self {
            Self::Hue => hsb.hue,
            Self::Saturation => hsb.saturation,
            Self::Brightness => hsb.brightness,
        }
    }

    fn set(self, hsb: Hsb, value: f32) -> Hsb {
        match self {
            Self::Hue => Hsb { hue: value, ..hsb },
            Self::Saturation => Hsb {
                saturation: value,
                ..hsb
            },
            Self::Brightness => Hsb {
                brightness: value,
                ..hsb
            },
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Brightness => "Brightness",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Hue => "hue-slider",
            Self::Saturation => "saturation-slider",
            Self::Brightness => "brightness-slider",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Gradient stops along the track.
    fn segments(self) -> usize {
        match self {
            Self::Hue => 12,
            Self::Saturation => 6,
            Self::Brightness => 10,
        }
    }

    /// The track's colour at position `p` for `hsb`. Brightness shows the real colours from
    /// black to white; hue is a vivid rainbow and saturation is drawn light enough to tell
    /// apart even while the colour itself is near black.
    fn track(self, hsb: Hsb, p: f32) -> Hsla {
        let l = hsb.brightness / 100.0;
        let s = hsb.saturation / 100.0;
        let tone = |l: f32, s: f32, h: f32| oklch(l, s * max_chroma(l, h), h);
        match self {
            Self::Hue => tone(0.72, 1.0, p * 360.0),
            Self::Saturation => tone(l.clamp(0.3, 0.85), self.value_at(p) / 100.0, hsb.hue),
            Self::Brightness => tone(self.value_at(p) / 100.0, s, hsb.hue),
        }
    }

    fn format(self, value: f32) -> String {
        match self {
            Self::Hue => format!("{value:.0}°"),
            Self::Saturation | Self::Brightness => format!("{value:.0}%"),
        }
    }
}

fn to_rgb(hsb: Hsb) -> u32 {
    hsb_to_rgb(hsb.hue, hsb.saturation, hsb.brightness)
}

/// The sliders for `rgb`, to a tenth. Black and white keep `saved`'s hue and saturation, a
/// grey its hue.
fn from_rgb(rgb: u32, saved: Option<Hsb>) -> Hsb {
    let (hue, saturation, brightness) = rgb_to_hsb(rgb);
    let saved = saved.unwrap_or_default();
    let tenth = |v: f32| (v * 10.0).round() / 10.0;
    let extreme = !(0.5..=99.5).contains(&brightness);
    Hsb {
        hue: tenth(if saturation == 0.0 { saved.hue } else { hue }),
        saturation: tenth(if extreme {
            saved.saturation
        } else {
            saturation
        }),
        brightness: tenth(brightness),
    }
}

/// Whether two colours are within rounding of each other.
fn near(a: u32, b: u32) -> bool {
    [16, 8, 0]
        .iter()
        .all(|sh| ((a >> sh & 0xff) as i32 - (b >> sh & 0xff) as i32).abs() <= 2)
}

type Slot = Rc<Cell<Option<Bounds<Pixels>>>>;

/// The open picker, if any, and the slider being dragged.
#[derive(Default)]
pub struct ColorPicker {
    open: Option<PickTarget>,
    hex: Option<Entity<InputState>>,
    _hex_changes: Option<Subscription>,
    /// Where each slider was laid out on the last frame.
    sliders: [Slot; 3],
    drag: Option<Channel>,
}

impl ColorPicker {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

const SLIDER_W: f32 = 248.0;
const THUMB: f32 = 18.0;
const TRACK_H: f32 = 10.0;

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
    /// A colour row's control: its swatch and hex, opening the picker.
    pub(super) fn colour_control(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let appearance = &self.state.read(cx).settings.appearance;
        let rgb = target.rgb(appearance);
        let hsb = target.sliders(appearance);
        let open = self.pages.colors.open == Some(target);
        let id = match target {
            PickTarget::Background => "background-colour",
            PickTarget::Accent => "accent-colour",
        };
        let trigger = colour_trigger(theme, rgb24(rgb), format_hex(rgb).to_uppercase(), open)
            .id(id)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_color_picker(target, window, cx);
            }));
        let mut el = div().relative().w(px(130.0)).child(trigger);
        if open {
            el = el.child(float(
                (id, 1usize),
                self.color_picker_card(theme, target, rgb, hsb, cx),
                34.0,
                cx.listener(|this, _, _, cx| this.close_color_picker(cx)),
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
        let hex = format_hex(target.rgb(&self.state.read(cx).settings.appearance));
        input.update(cx, |i, cx| i.set_value(hex, window, cx));
        self.select_open = None;
        cx.notify();
    }

    pub(super) fn close_color_picker(&mut self, cx: &mut Context<Self>) {
        let picker = &mut self.pages.colors;
        picker.open = None;
        if picker.drag.take().is_some() {
            crate::appearance::update(&self.state, cx, |_| {});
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
            crate::appearance::update(&self.state, cx, |a| target.set_rgb(a, rgb));
            cx.notify();
        }
    }

    /// The pointer on the dragged slider at window position `at`: live while moving, saved
    /// when the button comes up.
    fn slider_moved(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(target), Some(channel)) = (self.pages.colors.open, self.pages.colors.drag) else {
            return;
        };
        let Some(b) = self.pages.colors.sliders[channel.index()].get() else {
            return;
        };
        if done {
            self.pages.colors.drag = None;
        }
        let hsb = target.sliders(&self.state.read(cx).settings.appearance);
        let hsb = channel.set(hsb, channel.value_at(fraction(at.x, b, THUMB / 2.0)));
        let set = |a: &mut AppearanceSettings| target.store(a, to_rgb(hsb), hsb);
        if done {
            crate::appearance::update(&self.state, cx, set);
        } else {
            crate::appearance::preview(&self.state, cx, set);
        }
        cx.notify();
        self.sync_hex(window, cx);
    }

    /// One labelled slider: its name and value above a gradient track.
    fn colour_slider(
        &mut self,
        theme: &Theme,
        channel: Channel,
        hsb: Hsb,
        rgb: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = channel.get(hsb);
        let n = channel.segments();
        let track = div()
            .flex_1()
            .h(px(TRACK_H))
            .mx(px(THUMB / 2.0))
            .rounded_full()
            .overflow_hidden()
            .border_1()
            .border_color(hairline(0.12))
            .flex()
            .flex_row()
            .children((0..n).map(|i| {
                let at = |i: usize| channel.track(hsb, i as f32 / n as f32);
                div().flex_1().h_full().bg(linear_gradient(
                    90.0,
                    linear_color_stop(at(i), 0.0),
                    linear_color_stop(at(i + 1), 1.0),
                ))
            }));
        let tracker = drag_tracker(
            self.pages.colors.sliders[channel.index()].clone(),
            self.pages.colors.drag == Some(channel),
            cx.entity().downgrade(),
            Shell::slider_moved,
        );
        let x = channel.position(value) * (SLIDER_W - THUMB);
        let slider = div()
            .id(channel.id())
            .relative()
            .w(px(SLIDER_W))
            .h(px(THUMB + 4.0))
            .flex()
            .flex_row()
            .items_center()
            .cursor_pointer()
            .child(track)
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
                    this.pages.colors.drag = Some(channel);
                    this.slider_moved(ev.position, false, window, cx);
                }),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px(px(2.0))
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .child(div().text_color(theme.text_muted).child(channel.label()))
                    .child(div().text_color(theme.text).child(channel.format(value))),
            )
            .child(slider)
            .into_any_element()
    }

    fn color_picker_card(
        &mut self,
        theme: &Theme,
        target: PickTarget,
        rgb: u32,
        hsb: Hsb,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let sliders = Channel::ALL.map(|c| self.colour_slider(theme, c, hsb, rgb, cx));
        let hex = self.pages.colors.hex.clone();
        popover_card(theme)
            .w(px(SLIDER_W + 2.0 * layout::CARD_INSET))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(target.title()),
                    )
                    .child(preview_chip(theme)),
            )
            .children(sliders)
            .children(hex.map(|hex| hex_field(theme, &hex)))
    }
}

/// The hex field: [`seiton_ui::input::search_field`]'s frame without the magnifier.
fn hex_field(theme: &Theme, state: &Entity<InputState>) -> AnyElement {
    div()
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(layout::CONTROL_RADIUS))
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
        .rounded(px(layout::CONTROL_RADIUS))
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
    fn curves_round_trip_and_favour_the_low_end() {
        for c in Channel::ALL {
            for p in [0.0, 0.1, 0.25, 0.5, 0.9, 1.0] {
                assert!((c.position(c.value_at(p)) - p).abs() < 0.01, "{c:?} {p}");
            }
        }
        assert_eq!(Channel::Hue.value_at(0.5), 180.0);
        assert!(Channel::Brightness.value_at(0.25) < 15.0);
        assert!(Channel::Saturation.value_at(0.5) < 45.0);
    }

    #[test]
    fn black_and_grey_keep_the_slider_hue() {
        let saved = Hsb {
            hue: 264.0,
            saturation: 70.0,
            brightness: 15.0,
        };
        let black = from_rgb(0x000000, Some(saved));
        assert_eq!(
            (black.hue, black.saturation, black.brightness),
            (264.0, 70.0, 0.0)
        );
        let grey = from_rgb(0x808080, Some(saved));
        assert_eq!((grey.hue, grey.saturation), (264.0, 0.0));
        // Back up from black lands on the same colour as before.
        let back = Channel::Brightness.set(black, 15.0);
        assert_eq!(to_rgb(back), to_rgb(saved));
    }

    #[test]
    fn saved_sliders_win_while_they_give_the_colour() {
        let mut a = AppearanceSettings::default();
        let dark = Hsb {
            hue: 120.0,
            saturation: 40.0,
            brightness: 0.0,
        };
        PickTarget::Background.store(&mut a, to_rgb(dark), dark);
        assert_eq!(PickTarget::Background.sliders(&a), dark);
        // Edited by hand: read from the colour, keeping the hue it has none of.
        a.background_color = "#333333".to_owned();
        let s = PickTarget::Background.sliders(&a);
        assert_eq!((s.hue, s.saturation), (120.0, 0.0));
        // Presets set the exact colour.
        PickTarget::Accent.set_rgb(&mut a, 0x8557ff);
        assert_eq!(a.accent_color, "#8557ff");
        assert!(near(to_rgb(PickTarget::Accent.sliders(&a)), 0x8557ff));
    }
}
