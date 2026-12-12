//! Settings > Appearance > Backdrop. Each tile and variation chip uses the page's actual glow
//! renderer.
use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Pixels, Point, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use seiton_store::settings::{AppearanceSettings, BackgroundStyle, GlowStrength};
use seiton_ui::button::btn_ghost;
use seiton_ui::focus::control;
use seiton_ui::glow::AURORA_VARIANTS;
use seiton_ui::theme::{Theme, ThemePreset, hairline, layout, wash};
use seiton_ui::typography::ui_size;

use super::SettingsView;
use super::slider::{Slot, drag_tracker, fraction};
use crate::glow::GlowCache;

const MODES: [(BackgroundStyle, &str); 6] = [
    (BackgroundStyle::None, "None"),
    (BackgroundStyle::LightLeak, "Light leak"),
    (BackgroundStyle::Aurora, "Aurora"),
    (BackgroundStyle::Lamp, "Lamp"),
    (BackgroundStyle::DotGrid, "Dot grid"),
    (BackgroundStyle::Stars, "Stars"),
];

/// Most variations any backdrop family currently defines.
const MAX_VARIANTS: usize = 5;

/// Curated backdrop pairing for each built-in [`ThemePreset`]. Picking a preset applies its
/// colours and paired backdrop together; either can still be changed freely afterwards.
pub(super) fn preset_backdrop(name: &str) -> (BackgroundStyle, Option<u8>, GlowStrength) {
    match name {
        "Midnight" => (BackgroundStyle::Stars, None, GlowStrength::Bright),
        "Graphite" => (BackgroundStyle::Lamp, None, GlowStrength::Soft),
        "Crimson" => (BackgroundStyle::Aurora, Some(2), GlowStrength::Bright),
        "Forest" => (BackgroundStyle::Aurora, Some(1), GlowStrength::Bright),
        "Ember" => (BackgroundStyle::LightLeak, None, GlowStrength::Bright),
        "Paper" => (BackgroundStyle::LightLeak, None, GlowStrength::Soft),
        "Sky" => (BackgroundStyle::Aurora, Some(4), GlowStrength::Soft),
        "Rose" => (BackgroundStyle::Aurora, Some(0), GlowStrength::Soft),
        _ => (BackgroundStyle::LightLeak, None, GlowStrength::Soft),
    }
}

pub(super) fn adjustment(mode: BackgroundStyle) -> &'static str {
    match mode {
        BackgroundStyle::None => "",
        BackgroundStyle::LightLeak => "Beam width",
        BackgroundStyle::Lamp => "Lamp width",
        BackgroundStyle::Aurora => "Fold depth",
        BackgroundStyle::DotGrid => "Dot density",
        BackgroundStyle::Stars => "Star density",
    }
}

/// Named variations for `mode` (empty for single-style modes; variations can be added to other
/// families here later).
pub(super) fn variants(mode: BackgroundStyle) -> &'static [&'static str] {
    match mode {
        BackgroundStyle::Aurora => &AURORA_VARIANTS,
        _ => &[],
    }
}

pub(super) fn family_label(mode: BackgroundStyle) -> &'static str {
    MODES
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or("", |(_, l)| *l)
}

#[derive(Default)]
pub(super) struct BackdropPicker {
    pub(super) presets: [GlowCache; ThemePreset::ALL.len()],
    tiles: [GlowCache; MODES.len()],
    variants: [GlowCache; MAX_VARIANTS],
    slider: Slot,
    dragging: bool,
}

const THUMB: f32 = 14.0;
const WIDTH: f32 = 180.0;

fn flush_row() -> Div {
    div()
        .w_full()
        .px(px(20.0))
        .py(px(16.0))
        .border_b_1()
        .border_color(hairline(0.06))
        .mb(px(-1.0))
}

impl SettingsView {
    pub(super) fn backdrop_tiles(
        &mut self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        cx: &mut Context<Self>,
    ) -> Div {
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
                .max_w(ui_size(94.0))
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
                .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                .hover(move |el| el.text_color(accent))
                .child(
                    div()
                        .relative()
                        .h(px(46.0))
                        .w_full()
                        .rounded(px(layout::CONTROL_RADIUS))
                        .overflow_hidden()
                        .bg(theme.bg)
                        .when(selected, |el| el.border_2().border_color(accent))
                        .when(!selected, |el| {
                            el.border_1().border_color(theme.border_strong)
                        })
                        .children(image),
                )
                .child(div().text_center().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_appearance(cx, |a| a.background_style = mode);
                }))
        });
        flush_row()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(layout::SPACE_SM))
            .children(tiles)
    }

    /// Contextual style strip shown flush beneath the family row when the active backdrop has
    /// multiple variations.
    pub(super) fn backdrop_variant_row(
        &mut self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let mode = prefs.background_style;
        let names = variants(mode);
        if names.is_empty() {
            return None;
        }
        let active = usize::from(prefs.variant(mode)).min(names.len() - 1);
        let accent = theme.accent;
        let chips = names.iter().enumerate().map(|(i, &label)| {
            let selected = i == active;
            let image = self.backdrop.variants[i].preview_variant(
                theme,
                prefs,
                mode,
                i as u8,
                move |view: &mut Self| &mut view.backdrop.variants[i],
                cx,
            );
            control(div(), theme)
                .id(("backdrop-variant", i))
                .flex_1()
                .min_w(ui_size(88.0))
                .p(px(4.0))
                .rounded(px(layout::PANEL_RADIUS))
                .bg(if selected {
                    theme.accent_wash
                } else {
                    wash(0.02)
                })
                .border_1()
                .border_color(if selected {
                    accent
                } else {
                    theme.border_strong
                })
                .hover(move |el| el.border_color(accent))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .cursor_pointer()
                .child(
                    div()
                        .relative()
                        .h(px(42.0))
                        .w_full()
                        .rounded(px(layout::CONTROL_RADIUS))
                        .overflow_hidden()
                        .bg(theme.bg)
                        .children(image),
                )
                .child(
                    div()
                        .px(px(3.0))
                        .pb(px(1.0))
                        .text_size(ui_size(layout::TEXT_SMALL))
                        .text_color(if selected {
                            theme.text
                        } else {
                            theme.text_muted
                        })
                        .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_appearance(cx, |a| {
                        a.backdrop_variant.insert(mode, i as u8);
                    });
                }))
        });

        let heading = format!("{} style", family_label(mode));
        Some(
            flush_row()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_BODY))
                                .text_color(theme.text)
                                .child(heading),
                        )
                        .child(
                            div()
                                .text_size(ui_size(layout::TEXT_SMALL))
                                .text_color(theme.text_faint)
                                .child(names[active]),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(layout::SPACE_SM))
                        .children(chips),
                ),
        )
    }

    /// Flush tuning bar combining strength (`Soft` / `Bright`) and the active backdrop's
    /// adjustment slider on one compact row.
    pub(super) fn backdrop_tuning_row(
        &self,
        theme: &Theme,
        prefs: &AppearanceSettings,
        strength: AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = adjustment(prefs.background_style);
        flush_row()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(strength)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(layout::SPACE_MD))
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(theme.text_muted)
                            .child(label),
                    )
                    .child(self.backdrop_slider(theme, prefs, cx)),
            )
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
