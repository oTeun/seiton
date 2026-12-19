//! Settings > Appearance (SET-APP-02, UI-16..19): theme presets, background and accent
//! colours, surface, UI font and size, reduced motion. Every change applies live through
//! `crate::appearance::update`.

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::{
    AppearanceSettings, BackgroundStyle, GlowStrength, ReducedMotion, SurfaceStyle,
};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_list, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Theme, ThemePreset, hairline, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{family_label, font_choices, ui_size};

use super::SettingsView;
use super::color_picker::PickTarget;
use super::kit::Section;

/// The font picker popover: a filter field over the installed families.
#[derive(Default)]
pub struct FontPicker {
    pub open: bool,
    pub filter: Option<Entity<InputState>>,
    /// Loaded from the text system the first time the picker opens.
    pub families: Vec<String>,
}

impl SettingsView {
    pub(super) fn set_appearance(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut AppearanceSettings),
    ) {
        crate::appearance::update(&self.state, cx, f);
    }

    /// The built-in themes as picture tiles, four to a row. Each tile previews and applies its
    /// curated colours and paired backdrop; one is selected while both colours match.
    fn theme_tiles(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let tiles: Vec<_> = ThemePreset::ALL
            .into_iter()
            .enumerate()
            .map(|(i, preset)| {
                let selected =
                    theme.background == preset.background && theme.accent_pick == preset.accent;
                let (style, variant, strength) = super::backdrop::preset_backdrop(preset.name);
                let shown = preset.theme(theme.surface_style);
                let mut preview_prefs = AppearanceSettings {
                    background_style: style,
                    glow_strength: strength,
                    ..AppearanceSettings::default()
                };
                if let Some(v) = variant {
                    preview_prefs.backdrop_variant.insert(style, v);
                }
                // The picture's corners, inside the tile's border (2 px when selected).
                let inner = seiton_ui::clip::inner_radius(
                    layout::PANEL_RADIUS,
                    if selected { 2.0 } else { 1.0 },
                );
                let glow = self.backdrop.presets[i].preview(
                    &shown,
                    &preview_prefs,
                    style,
                    move |view: &mut Self| &mut view.backdrop.presets[i],
                    gpui::Corners {
                        top_right: px(inner),
                        bottom_right: px(inner),
                        ..Default::default()
                    },
                    cx,
                );
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "theme-tile-{}",
                        preset.name
                    ))))
                    .w(gpui::relative(0.25))
                    .px(px(6.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .h(px(64.0))
                            .w_full()
                            .rounded(px(layout::PANEL_RADIUS))
                            .overflow_hidden()
                            .when(selected, |el| el.border_2().border_color(theme.accent))
                            .when(!selected, |el| {
                                el.border_1().border_color(theme.border_strong)
                            })
                            .child(mini_window(&shown, glow, inner)),
                    )
                    .child(
                        div()
                            .text_size(ui_size(layout::TEXT_SMALL))
                            .text_color(if selected {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .when(selected, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                            .child(preset.name),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_appearance(cx, |a| {
                            PickTarget::Background.set_rgb(a, preset.background);
                            PickTarget::Accent.set_rgb(a, preset.accent);
                            a.background_style = style;
                            a.glow_strength = strength;
                            a.backdrop_tuning.remove(&style);
                            if let Some(v) = variant {
                                a.backdrop_variant.insert(style, v);
                            }
                        })
                    }))
            })
            .collect();
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .px(px(14.0))
            .pt(px(20.0))
            .pb(px(8.0))
            .border_b_1()
            .border_color(hairline(0.06))
            .mb(px(-1.0))
            .children(tiles)
    }

    /// A segmented control bound to one appearance field (two or three choices).
    fn appearance_segmented<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut AppearanceSettings, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.segmented(
            theme,
            key,
            options,
            current,
            move |this, v, cx| this.set_appearance(cx, |a| set(a, v)),
            cx,
        )
    }

    /// A select bound to one appearance field.
    fn appearance_select<T: Copy + PartialEq + 'static>(
        &mut self,
        theme: &Theme,
        key: &'static str,
        options: &[(T, &'static str)],
        current: T,
        set: fn(&mut AppearanceSettings, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.select_open == Some(key);
        let label = options
            .iter()
            .find(|(v, _)| *v == current)
            .map_or("", |(_, l)| l);
        let options = options.to_vec();
        div()
            .relative()
            .w(px(170.0))
            .child(
                select_trigger(theme, label, open)
                    .id(ElementId::from(SharedString::from(format!("{key}-select"))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_open = if this.select_open == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let card =
                    popover_card(theme)
                        .w(px(170.0))
                        .child(menu_list((key, 0usize)).children(options.into_iter().map(
                            |(v, l)| {
                                select_row(theme, l, v == current)
                                    .id(ElementId::from(SharedString::from(format!("{key}-{l}"))))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_open = None;
                                        this.set_appearance(cx, |a| set(a, v));
                                    }))
                            },
                        )));
                el.child(float(
                    (key, 1usize),
                    card,
                    layout::CONTROL_H + 4.0,
                    SettingsView::dismiss_select(cx),
                ))
            })
            .into_any_element()
    }

    fn open_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.fonts;
        if picker.open {
            picker.open = false;
            cx.notify();
            return;
        }
        if picker.families.is_empty() {
            picker.families = font_choices(cx.text_system().all_font_names());
        }
        let filter = picker
            .filter
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("Filter fonts"))
            })
            .clone();
        filter.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        self.fonts.open = true;
        self.select_open = None;
        cx.notify();
    }

    fn font_picker(&mut self, theme: &Theme, current: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.fonts.open;
        let mut el = div().relative().w(px(220.0)).child(
            select_trigger(theme, family_label(current).to_string(), open)
                .id("font-select")
                .on_click(cx.listener(|this, _, window, cx| this.open_font_picker(window, cx))),
        );
        if open && let Some(filter) = self.fonts.filter.clone() {
            let query = filter.read(cx).value().to_lowercase();
            let current = current.to_string();
            let rows = self
                .fonts
                .families
                .iter()
                .filter(|f| query.is_empty() || family_label(f).to_lowercase().contains(&query))
                .take(200)
                .cloned()
                .enumerate()
                .map(|(ix, family)| {
                    let label = family_label(&family).to_string();
                    let selected = family == current;
                    select_row(theme, label, selected)
                        .id(ElementId::NamedInteger("font-row".into(), ix as u64))
                        .when(!family.is_empty() && !family.starts_with('.'), |el| {
                            el.font_family(SharedString::from(family.clone()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.fonts.open = false;
                            let family = family.clone();
                            this.set_appearance(cx, |a| a.font_family = family);
                        }))
                });
            let card = popover_card(theme)
                .w(px(260.0))
                .child(div().p(px(2.0)).child(search_field(theme, &filter)))
                .child(
                    div()
                        .id("font-list")
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(rows),
                );
            el = el.child(float(
                "font-menu-float",
                card,
                layout::CONTROL_H + 4.0,
                cx.listener(|this, _, _, cx| {
                    this.fonts.open = false;
                    cx.notify();
                }),
            ));
        }
        el.into_any_element()
    }

    /// Settings > Appearance.
    pub(super) fn settings_appearance(
        &mut self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let a = self.state.read(cx).settings.appearance.clone();
        let surface = self.appearance_segmented(
            theme,
            "surface",
            &[
                (SurfaceStyle::Frosted, "Frosted"),
                (SurfaceStyle::Opaque, "Opaque"),
            ],
            a.surface,
            |a, v| a.surface = v,
            cx,
        );
        // UI-27
        let backdrop = self.backdrop_tiles(theme, &a, cx);
        let strength = self.appearance_segmented(
            theme,
            "glow-strength",
            &[
                (GlowStrength::Soft, "Soft"),
                (GlowStrength::Bright, "Bright"),
            ],
            a.glow_strength,
            |a, v| a.glow_strength = v,
            cx,
        );
        const SIZES: [(u8, &str); 9] = [
            (12, "12"),
            (13, "13"),
            (14, "14"),
            (15, "15"),
            (16, "16 (default)"),
            (17, "17"),
            (18, "18"),
            (19, "19"),
            (20, "20"),
        ];
        let size = self.appearance_select(
            theme,
            "ui-size",
            &SIZES,
            a.font_size(),
            |a, v| a.font_size = v,
            cx,
        );
        let motion = self.appearance_segmented(
            theme,
            "reduced-motion",
            &[
                (ReducedMotion::System, "System"),
                (ReducedMotion::On, "On"),
                (ReducedMotion::Off, "Off"),
            ],
            a.reduced_motion,
            |a, v| a.reduced_motion = v,
            cx,
        );
        let pause = toggle_switch(theme, "pause-bg", a.pause_in_background)
            .id("pause-bg-switch")
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_appearance(cx, |a| a.pause_in_background = !a.pause_in_background);
            }))
            .into_any_element();
        let stills = self.setting_toggle(
            theme,
            "episode-stills",
            a.episode_stills,
            |s, v| s.appearance.episode_stills = v,
            cx,
        );
        let blur = self.setting_toggle(
            theme,
            "blur-stills",
            a.blur_unwatched_stills,
            |s, v| s.appearance.blur_unwatched_stills = v,
            cx,
        );
        let thumbs = self.setting_toggle(
            theme,
            "mpv-thumbnails",
            a.mpv_thumbnails,
            |s, v| s.appearance.mpv_thumbnails = v,
            cx,
        );
        let os_motion = if crate::appearance::system_reduces_motion(cx) {
            "Reduced by your OS setting."
        } else {
            ""
        };
        let background = self.colour_control(theme, PickTarget::Background, cx);
        let accent = self.colour_control(theme, PickTarget::Accent, cx);
        let font = self.font_picker(theme, &a.font_family, cx);
        let colours = Section::new("Colors")
            .keywords(
                "theme dark light mode tint background colour color picker custom saturation \
                 vivid grey hue brightness hex surface frosted opaque midnight graphite crimson forest ember paper sky rose",
            )
            .row_el(
                "Theme presets midnight graphite crimson forest ember paper sky rose",
                self.theme_tiles(theme, cx),
            )
            .row(
                theme,
                "Background",
                "Light or dark theme adapts automatically.",
                background,
            )
            .row(theme, "Accent", "", accent)
            .row(theme, "Surfaces", "", surface);
        let mut backdrop_section = Section::new("Backdrop")
            .keywords(
                "glow light leak aurora lamp dot grid stars silk polar glass afterglow \
                 iris frost noctilucent density width fold depth backdrop background style variant strength",
            )
            .row_el(
                "Backdrop none light leak aurora lamp dot grid stars",
                backdrop,
            );
        if let Some(variant_row) = self.backdrop_variant_row(theme, &a, cx) {
            backdrop_section = backdrop_section.row_el(
                "Style variation silk polar glass afterglow iris frost",
                variant_row,
            );
        }
        if a.background_style != BackgroundStyle::None {
            let adj = super::backdrop::adjustment(a.background_style);
            backdrop_section = backdrop_section.row_el(
                format!("Strength soft bright {adj}"),
                self.backdrop_tuning_row(theme, &a, strength, cx),
            );
        }
        let text = Section::new("Text")
            .keywords("font size")
            .row(theme, "Font", "", font);
        let text = text.row(theme, "UI size", "", size);
        let motion = Section::new("Motion")
            .keywords("animation")
            .row(theme, "Reduce motion", os_motion, motion)
            .row(theme, "Pause animations when unfocused", "", pause);
        // #145, #147
        let episodes = Section::new("Episodes")
            .keywords("stills pictures images thumbnails spoilers blur mpv")
            .row(theme, "Episode stills", "", stills)
            .row(theme, "Blur until watched", "", blur)
            .row(
                theme,
                "Generate local thumbnails",
                "Fallback for episodes without stills; requires mpv.",
                thumbs,
            );
        vec![colours, backdrop_section, text, motion, episodes]
    }
}

/// A tiny picture of the app window in `shown`'s colours and paired backdrop, for the theme
/// tiles. `radius` is the tile's inner corner: the tile clips square, so each half carries
/// its own outer corners.
fn mini_window(shown: &Theme, glow: Option<AnyElement>, radius: f32) -> Div {
    let bar = |w: f32, c: gpui::Hsla| div().h(px(4.0)).w(gpui::relative(w)).rounded(px(2.0)).bg(c);
    div()
        .size_full()
        .flex()
        .flex_row()
        .child(
            div()
                .w(px(18.0))
                .h_full()
                .rounded_l(px(radius))
                .bg(shown.surface),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .h_full()
                .rounded_r(px(radius))
                .overflow_hidden()
                .bg(shown.bg)
                .children(glow)
                .child(
                    div()
                        .relative()
                        .size_full()
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(bar(0.5, shown.text))
                        .child(bar(0.8, shown.surface_raised))
                        .child(bar(0.3, shown.accent_strong))
                        .child(bar(0.65, shown.surface_raised)),
                ),
        )
}
