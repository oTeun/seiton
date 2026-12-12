//! Settings > Appearance > Backdrop. Each tile uses the page's actual glow renderer.
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled as _, Window, div,
    px, relative,
};
use seiton_store::settings::{AppearanceSettings, BackgroundStyle};
use seiton_ui::button::btn_ghost;
use seiton_ui::focus::control;
use seiton_ui::theme::{Theme, layout};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::slider::{Slot, drag_tracker, fraction};
use crate::glow::GlowCache;

const MODES: [(BackgroundStyle, &str); 7] = [
    (BackgroundStyle::None, "None"),
    (BackgroundStyle::LightLeak, "Light leak"),
    (BackgroundStyle::Aurora, "Aurora"),
    (BackgroundStyle::Lamp, "Lamp"),
    (BackgroundStyle::DotGrid, "Dot grid"),
    (BackgroundStyle::Stars, "Stars"),
    (BackgroundStyle::Eclipse, "Eclipse"),
];

pub(super) fn adjustment(mode: BackgroundStyle) -> &'static str {
    match mode {
        BackgroundStyle::None => "",
        BackgroundStyle::LightLeak => "Beam width",
        BackgroundStyle::Lamp => "Lamp width",
        BackgroundStyle::Aurora => "Fold depth",
        BackgroundStyle::DotGrid => "Dot density",
        BackgroundStyle::Stars => "Star density",
        BackgroundStyle::Eclipse => "Flare position",
    }
}

#[derive(Default)]
pub(super) struct BackdropPicker {
    tiles: [GlowCache; MODES.len()],
    slider: Slot,
    dragging: bool,
}

const THUMB: f32 = 14.0;
const WIDTH: f32 = 180.0;

impl SettingsView {
    pub(super) fn backdrop_tiles(
        &mut self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tiles = MODES.into_iter().enumerate().map(|(i, (mode, label))| {
            let selected = prefs.background_style == mode;
            let image = self.backdrop.tiles[i].preview(
                theme,
                prefs,
                mode,
                move |view: &mut Self| &mut view.backdrop.tiles[i],
                cx,
            );
            let accent = theme.accent;
            control(div(), theme)
                .id(("backdrop", i))
                .flex_1()
                .min_w(ui_size(64.0))
                .max_w(ui_size(90.0))
                .flex()
                .flex_col()
                .gap(px(layout::SPACE_XS))
                .cursor_pointer()
                .text_size(ui_size(layout::TEXT_SMALL))
                .text_color(if selected {
                    theme.text
                } else {
                    theme.text_muted
                })
                .hover(move |el| el.text_color(accent))
                .child(
                    div()
                        .relative()
                        .h(px(46.0))
                        .w_full()
                        .rounded(px(layout::CONTROL_RADIUS))
                        .overflow_hidden()
                        .bg(theme.bg)
                        .border_1()
                        .border_color(if selected {
                            accent
                        } else {
                            theme.border_strong
                        })
                        .children(image),
                )
                .child(div().text_center().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_appearance(cx, |a| a.background_style = mode);
                }))
        });
        div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(layout::SPACE_SM))
            .children(tiles)
            .into_any_element()
    }

    fn tune_backdrop(
        &mut self,
        at: Point<Pixels>,
        done: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.backdrop.slider.get() else {
            return;
        };
        let value = (fraction(at.x, bounds, THUMB / 2.0) * 100.0).round() as u8;
        let set = |a: &mut AppearanceSettings| {
            a.backdrop_tuning.insert(a.background_style, value);
        };
        self.backdrop.dragging = !done;
        if done {
            self.set_appearance(cx, set);
        } else {
            crate::appearance::preview(&self.state, cx, set);
        }
        cx.notify();
    }

    pub(super) fn backdrop_slider(
        &self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = prefs.tuning(prefs.background_style);
        let pos = f32::from(value) / 100.0;
        let track = div()
            .flex_1()
            .mx(px(THUMB / 2.0))
            .h(px(4.0))
            .rounded_full()
            .bg(theme.border_strong)
            .child(
                div()
                    .h_full()
                    .w(relative(pos))
                    .rounded_full()
                    .bg(theme.accent),
            );
        let slider = div()
            .id("backdrop-slider")
            .relative()
            .w(px(WIDTH))
            .h(px(26.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(track)
            .child(drag_tracker(
                self.backdrop.slider.clone(),
                self.backdrop.dragging,
                cx.entity().downgrade(),
                Self::tune_backdrop,
            ))
            .child(
                div()
                    .absolute()
                    .left(px(pos * (WIDTH - THUMB)))
                    .top(px(6.0))
                    .size(px(THUMB))
                    .rounded_full()
                    .bg(theme.accent)
                    .shadow_sm(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.tune_backdrop(ev.position, false, window, cx);
                }),
            );
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_MD))
            .child(slider)
            .child(
                div()
                    .w(ui_size(36.0))
                    .text_right()
                    .text_size(ui_size(layout::TEXT_SMALL))
                    .text_color(theme.text_muted)
                    .child(format!("{value}%")),
            )
            .child(
                btn_ghost(theme, "Reset")
                    .id("reset-backdrop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_appearance(cx, |a| {
                            a.backdrop_tuning.remove(&a.background_style);
                        });
                    })),
            )
            .into_any_element()
    }
}
