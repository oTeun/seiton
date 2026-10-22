//! Settings > Appearance (SET-APP-02, UI-16..19): colour scheme, accent (preset or any
//! colour), light and dark backgrounds, dark depth, surfaces with their transparency and
//! blur, the wallpaper, UI font and size, reduced motion. Every change applies live
//! through `crate::appearance::update`; sliders preview while dragged and save on release.

use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, PathPromptOptions, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::{
    AccentPreset, AppearanceSettings, BackgroundTint, ColorScheme, CustomColor, ReducedMotion,
    SurfaceStyle,
};
use seiton_ui::button::btn_ghost;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_list, popover_card, select_row, select_trigger};
use seiton_ui::slider::{SliderEvent, SliderFill, SliderState, slider};
use seiton_ui::theme::{Appearance, Theme, TintColor, hairline, layout, vivid};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{family_label, font_choices, ui_size};

use super::kit::Section;
use crate::shell::Shell;

/// The font picker popover: a filter field over the installed families.
#[derive(Default)]
pub struct FontPicker {
    pub open: bool,
    pub filter: Option<Entity<InputState>>,
    /// Loaded from the text system the first time the picker opens.
    pub families: Vec<String>,
}

/// The appearance sliders' states, made the first time each is shown.
#[derive(Default)]
pub struct ThemeSliders {
    states: HashMap<&'static str, Entity<SliderState>>,
    subscriptions: Vec<Subscription>,
}

/// One slider-driven appearance number: its range and how it maps onto the settings.
#[derive(Clone, Copy)]
struct Knob {
    key: &'static str,
    max: f32,
    get: fn(&AppearanceSettings) -> f32,
    set: fn(&mut AppearanceSettings, f32),
}

/// Slider values are whole numbers from 0 to `max`.
fn whole(v: f32, max: f32) -> f32 {
    v.round().clamp(0.0, max)
}

const ACCENT_HUE: Knob = Knob {
    key: "accent-hue",
    max: 359.0,
    get: |a| f32::from(a.custom_accent.hue()),
    set: |a, v| a.custom_accent.hue = whole(v, 359.0) as u16,
};
const ACCENT_VIVIDNESS: Knob = Knob {
    key: "accent-vividness",
    max: 100.0,
    get: |a| f32::from(a.custom_accent.strength.min(100)),
    set: |a, v| a.custom_accent.strength = whole(v, 100.0) as u8,
};
const LIGHT_HUE: Knob = Knob {
    key: "light-tint-hue",
    max: 359.0,
    get: |a| f32::from(a.custom_light_tint.hue()),
    set: |a, v| a.custom_light_tint.hue = whole(v, 359.0) as u16,
};
const LIGHT_STRENGTH: Knob = Knob {
    key: "light-tint-strength",
    max: 100.0,
    get: |a| f32::from(a.custom_light_tint.strength.min(100)),
    set: |a, v| a.custom_light_tint.strength = whole(v, 100.0) as u8,
};
const DARK_HUE: Knob = Knob {
    key: "dark-tint-hue",
    max: 359.0,
    get: |a| f32::from(a.custom_dark_tint.hue()),
    set: |a, v| a.custom_dark_tint.hue = whole(v, 359.0) as u16,
};
const DARK_STRENGTH: Knob = Knob {
    key: "dark-tint-strength",
    max: 100.0,
    get: |a| f32::from(a.custom_dark_tint.strength.min(100)),
    set: |a, v| a.custom_dark_tint.strength = whole(v, 100.0) as u8,
};
const DARK_DEPTH: Knob = Knob {
    key: "dark-depth",
    max: 100.0,
    get: |a| f32::from(a.dark_depth.min(100)),
    set: |a, v| a.dark_depth = whole(v, 100.0) as u8,
};
const TRANSPARENCY: Knob = Knob {
    key: "transparency",
    max: 100.0,
    get: |a| f32::from(a.transparency.min(100)),
    set: |a, v| a.transparency = whole(v, 100.0) as u8,
};
const FROST_BLUR: Knob = Knob {
    key: "frost-blur",
    max: AppearanceSettings::MAX_FROST_BLUR as f32,
    get: |a| a.frost_blur(),
    set: |a, v| a.frost_blur = whole(v, f32::from(AppearanceSettings::MAX_FROST_BLUR)) as u8,
};
const WALLPAPER_BLUR: Knob = Knob {
    key: "wallpaper-blur",
    max: 100.0,
    get: |a| f32::from(a.wallpaper.blur.min(100)),
    set: |a, v| a.wallpaper.blur = whole(v, 100.0) as u8,
};
const WALLPAPER_DIM: Knob = Knob {
    key: "wallpaper-dim",
    max: 100.0,
    get: |a| f32::from(a.wallpaper.dim.min(100)),
    set: |a, v| a.wallpaper.dim = whole(v, 100.0) as u8,
};

/// Colours around the hue wheel at `vividness`, for hue slider strips.
fn hue_strip(l: f32, vividness: f32) -> Vec<Hsla> {
    (0..=12)
        .map(|i| vivid(l, vividness, i as f32 * 30.0))
        .collect()
}

const ACCENTS: [AccentPreset; 7] = [
    AccentPreset::Zeron,
    AccentPreset::Orange,
    AccentPreset::Amber,
    AccentPreset::Green,
    AccentPreset::Cyan,
    AccentPreset::Blue,
    AccentPreset::Pink,
];

const TINTS: [BackgroundTint; 10] = [
    BackgroundTint::Paper,
    BackgroundTint::Grey,
    BackgroundTint::Indigo,
    BackgroundTint::Orange,
    BackgroundTint::Amber,
    BackgroundTint::Green,
    BackgroundTint::Cyan,
    BackgroundTint::Blue,
    BackgroundTint::Pink,
    BackgroundTint::Custom,
];

impl Shell {
    fn set_appearance(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AppearanceSettings)) {
        crate::appearance::update(&self.state, cx, f);
    }

    /// The theme as three picture tiles (System, Light, Dark).
    fn theme_tiles(
        &mut self,
        theme: &Theme,
        current: ColorScheme,
        os: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let system = format!("System ({os})");
        let options: [(ColorScheme, SharedString); 3] = [
            (ColorScheme::System, system.into()),
            (ColorScheme::Light, "Light".into()),
            (ColorScheme::Dark, "Dark".into()),
        ];
        div()
            .flex()
            .flex_row()
            .gap(px(16.0))
            .px(px(20.0))
            .py(px(20.0))
            .border_b_1()
            .border_color(hairline(0.06))
            .mb(px(-1.0))
            .children(options.into_iter().map(|(scheme, label)| {
                let selected = scheme == current;
                let shot = match scheme {
                    ColorScheme::Light => mini_window(theme, false),
                    ColorScheme::Dark => mini_window(theme, true),
                    ColorScheme::System => div()
                        .flex()
                        .flex_row()
                        .size_full()
                        .child(mini_window(theme, false).w_1_2())
                        .child(mini_window(theme, true).w_1_2()),
                };
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "theme-tile-{scheme:?}"
                    ))))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .child(
                        div()
                            .h(px(76.0))
                            .w_full()
                            .rounded(px(9.0))
                            .overflow_hidden()
                            .when(selected, |el| el.border_2().border_color(theme.accent))
                            .when(!selected, |el| {
                                el.border_1().border_color(theme.border_strong)
                            })
                            .child(shot),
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
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_appearance(cx, |a| a.color_scheme = scheme)
                    }))
            }))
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
                el.child(float((key, 1usize), card, 34.0, Shell::dismiss_select(cx)))
            })
            .into_any_element()
    }

    /// One round swatch; `selected` rings it in the text colour.
    fn swatch(
        theme: &Theme,
        id: String,
        label: &'static str,
        color: Hsla,
        selected: bool,
    ) -> gpui::Stateful<Div> {
        div()
            .id(ElementId::from(SharedString::from(id)))
            .size(px(22.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .border_2()
            .border_color(if selected {
                theme.text
            } else {
                gpui::transparent_black()
            })
            .tooltip(seiton_ui::dialog::text_tooltip(label))
            .child(
                div()
                    .size(px(14.0))
                    .rounded_full()
                    .bg(color)
                    .border_1()
                    .border_color(hairline(0.12)),
            )
    }

    /// The accent presets plus Custom (any colour, tuned with the sliders below them).
    fn accent_swatches(
        &mut self,
        theme: &Theme,
        current: AccentPreset,
        custom: CustomColor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presets = ACCENTS.into_iter().filter_map(|preset| {
            let color = crate::appearance::accent_color(preset)?;
            let (primary, _) = color.pair(theme.appearance);
            Some(
                Self::swatch(
                    theme,
                    format!("accent-{}", color.label()),
                    color.label(),
                    primary,
                    preset == current,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_appearance(cx, |a| a.accent = preset);
                })),
            )
        });
        let custom_color = vivid(0.65, custom.fraction(), f32::from(custom.hue()));
        let custom = Self::swatch(
            theme,
            "accent-custom".into(),
            "Custom",
            custom_color,
            current == AccentPreset::Custom,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_appearance(cx, |a| a.accent = AccentPreset::Custom);
        }));
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .children(presets)
            .child(custom)
            .into_any_element()
    }

    /// Background tones for one appearance (#138), one swatch each plus Custom.
    fn tint_swatches(
        &mut self,
        theme: &Theme,
        dark: bool,
        current: BackgroundTint,
        custom: CustomColor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let paint = move |t: TintColor| if dark { t.dark_swatch() } else { t.swatch() };
        let prefix = if dark { "dark-tint" } else { "tint" };
        let set = move |a: &mut AppearanceSettings, v: BackgroundTint| {
            if dark {
                a.dark_tint = v;
            } else {
                a.background_tint = v;
            }
        };
        let swatches = TINTS.into_iter().map(|preset| {
            let (color, label) = match crate::appearance::tint_preset(preset) {
                Some(tint) => (paint(tint.color()), tint.label()),
                None => (paint(crate::appearance::tint(preset, custom)), "Custom"),
            };
            Self::swatch(
                theme,
                format!("{prefix}-{label}"),
                label,
                color,
                preset == current,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_appearance(cx, |a| set(a, preset));
            }))
        });
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .children(swatches)
            .into_any_element()
    }

    /// A slider bound to `knob`: previews while dragged, saves when let go, and follows
    /// the settings when they change elsewhere (reset, another window).
    fn knob_slider(
        &mut self,
        theme: &Theme,
        knob: Knob,
        fill: SliderFill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let value = (knob.get)(&self.state.read(cx).settings.appearance);
        let state = match self.pages.theme_sliders.states.get(knob.key) {
            Some(state) => state.clone(),
            None => {
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(0.0)
                        .max(knob.max)
                        .step(1.0)
                        .default_value(value)
                });
                let set = knob.set;
                let sub = cx.subscribe(&state, move |this, _, ev: &SliderEvent, cx| {
                    let app = this.state.clone();
                    match ev {
                        SliderEvent::Change(v) => {
                            let v = v.end();
                            crate::appearance::preview(&app, cx, |a| set(a, v));
                        }
                        SliderEvent::Release(v) => {
                            let v = v.end();
                            crate::appearance::update(&app, cx, |a| set(a, v));
                        }
                    }
                });
                let sliders = &mut self.pages.theme_sliders;
                sliders.states.insert(knob.key, state.clone());
                sliders.subscriptions.push(sub);
                state
            }
        };
        if state.read(cx).value().end() != value {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        slider(theme, knob.key, &state, fill, 220.0, cx).into_any_element()
    }

    /// Pick an image, copy it into the data folder and show it under the glass.
    fn choose_wallpaper(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::appearance::wallpaper_dir(cx) else {
            return;
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Wallpaper".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(source) = paths.into_iter().next() else {
                return;
            };
            let imported = cx
                .background_spawn(async move { crate::wallpaper::import(&source, &dir) })
                .await;
            let _ = this.update(cx, |this, cx| match imported {
                Ok(file) => this.set_appearance(cx, |a| a.wallpaper.file = file),
                Err(e) => {
                    tracing::warn!("wallpaper import failed: {e}");
                    this.state.update(cx, |s, cx| {
                        s.flash(format!("Could not use that wallpaper: {e}"), true);
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }

    fn remove_wallpaper(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = crate::appearance::wallpaper_dir(cx) {
            crate::wallpaper::clear(&dir);
        }
        self.set_appearance(cx, |a| a.wallpaper.file.clear());
    }

    /// The wallpaper row's control: Choose, and Remove while one is set.
    fn wallpaper_control(
        &mut self,
        theme: &Theme,
        set: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .when(set, |el| {
                el.child(
                    btn_ghost(theme, "Remove")
                        .id("wallpaper-remove")
                        .on_click(cx.listener(|this, _, _, cx| this.remove_wallpaper(cx))),
                )
            })
            .child(
                btn_ghost(theme, if set { "Change..." } else { "Choose..." })
                    .id("wallpaper-choose")
                    .on_click(cx.listener(|this, _, _, cx| this.choose_wallpaper(cx))),
            )
            .into_any_element()
    }

    fn open_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = &mut self.pages.fonts;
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
        self.pages.fonts.open = true;
        self.select_open = None;
        cx.notify();
    }

    fn font_picker(&mut self, theme: &Theme, current: &str, cx: &mut Context<Self>) -> AnyElement {
        let open = self.pages.fonts.open;
        let mut el = div().relative().w(px(220.0)).child(
            select_trigger(theme, family_label(current).to_string(), open)
                .id("font-select")
                .on_click(cx.listener(|this, _, window, cx| this.open_font_picker(window, cx))),
        );
        if open && let Some(filter) = self.pages.fonts.filter.clone() {
            let query = filter.read(cx).value().to_lowercase();
            let current = current.to_string();
            let rows = self
                .pages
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
                            this.pages.fonts.open = false;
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
                34.0,
                cx.listener(|this, _, _, cx| {
                    this.pages.fonts.open = false;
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let a = self.state.read(cx).settings.appearance.clone();
        let frosted = a.surface == SurfaceStyle::Frosted;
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
        let os = if crate::appearance::system_appearance(cx).is_dark() {
            "dark"
        } else {
            "light"
        };
        let os_motion = if crate::appearance::system_reduces_motion(cx) {
            "Windows animations are off, so System reduces motion."
        } else {
            "System follows Windows' animation effects setting."
        };
        let accents = self.accent_swatches(theme, a.accent, a.custom_accent, cx);
        let light_tints =
            self.tint_swatches(theme, false, a.background_tint, a.custom_light_tint, cx);
        let dark_tints = self.tint_swatches(theme, true, a.dark_tint, a.custom_dark_tint, cx);
        let font = self.font_picker(theme, &a.font_family, cx);

        // UI-17: the custom colours and the depth/glass knobs.
        let accent_v = a.custom_accent.fraction();
        let accent_hue = f32::from(a.custom_accent.hue());
        let accent_hue_slider = self.knob_slider(
            theme,
            ACCENT_HUE,
            SliderFill::Strip(hue_strip(0.65, accent_v.max(0.6))),
            window,
            cx,
        );
        let accent_vivid_slider = self.knob_slider(
            theme,
            ACCENT_VIVIDNESS,
            SliderFill::Strip(vec![
                vivid(0.65, 0.0, accent_hue),
                vivid(0.65, 1.0, accent_hue),
            ]),
            window,
            cx,
        );
        let tint_sliders = |this: &mut Self,
                            dark: bool,
                            custom: CustomColor,
                            window: &mut Window,
                            cx: &mut Context<Self>| {
            let (hue_knob, strength_knob) = if dark {
                (DARK_HUE, DARK_STRENGTH)
            } else {
                (LIGHT_HUE, LIGHT_STRENGTH)
            };
            let swatch = move |strength: f32, hue: f32| {
                let t = TintColor { hue, strength };
                if dark { t.dark_swatch() } else { t.swatch() }
            };
            let hue = f32::from(custom.hue());
            let hues = (0..=12).map(|i| swatch(1.0, i as f32 * 30.0)).collect();
            let hue_slider = this.knob_slider(theme, hue_knob, SliderFill::Strip(hues), window, cx);
            let strength_slider = this.knob_slider(
                theme,
                strength_knob,
                SliderFill::Strip(vec![swatch(0.0, hue), swatch(1.0, hue)]),
                window,
                cx,
            );
            (hue_slider, strength_slider)
        };
        let (light_hue, light_strength) =
            tint_sliders(self, false, a.custom_light_tint, window, cx);
        let (dark_hue, dark_strength) = tint_sliders(self, true, a.custom_dark_tint, window, cx);
        let depth = self.knob_slider(
            theme,
            DARK_DEPTH,
            SliderFill::Strip(vec![
                seiton_ui::theme::grey(0),
                seiton_ui::theme::neutral(0.37),
            ]),
            window,
            cx,
        );
        let transparency = self.knob_slider(theme, TRANSPARENCY, SliderFill::Accent, window, cx);
        let frost_blur = self.knob_slider(theme, FROST_BLUR, SliderFill::Accent, window, cx);

        let custom_accent = a.accent == AccentPreset::Custom;
        let custom_light = a.background_tint == BackgroundTint::Custom;
        let custom_dark = a.dark_tint == BackgroundTint::Custom;
        let colours = Section::new("Colours")
            .keywords(
                "dark light mode tint paper background custom colour color hue oled black depth",
            )
            .row_el(
                format!("Theme light dark system follow (currently {os})"),
                self.theme_tiles(theme, a.color_scheme, os, cx),
            )
            .row(
                theme,
                "Accent colour",
                "Highlights, selection and toggles. Custom takes any colour.",
                accents,
            )
            .when(custom_accent, |s| {
                s.sub(
                    theme,
                    "Hue",
                    "Where on the colour wheel.",
                    accent_hue_slider,
                    true,
                )
                .sub(
                    theme,
                    "Vividness",
                    "From grey to as saturated as your screen shows. Seiton keeps it readable.",
                    accent_vivid_slider,
                    true,
                )
            })
            .row(
                theme,
                "Light background",
                "Paper tone of the light theme.",
                light_tints,
            )
            .when(custom_light, |s| {
                s.sub(theme, "Hue", "Tone of the light paper.", light_hue, true)
                    .sub(
                        theme,
                        "Strength",
                        "How strongly it is tinted.",
                        light_strength,
                        true,
                    )
            })
            .row(
                theme,
                "Dark background",
                "Tone of the dark theme's greys.",
                dark_tints,
            )
            .when(custom_dark, |s| {
                s.sub(theme, "Hue", "Tone of the dark greys.", dark_hue, true)
                    .sub(
                        theme,
                        "Strength",
                        "How strongly they are tinted.",
                        dark_strength,
                        true,
                    )
            })
            .row(
                theme,
                "Dark depth",
                "From OLED black to soft charcoal.",
                depth,
            )
            .row(
                theme,
                "Surfaces",
                "Frosted glass, or solid opaque panels.",
                surface,
            )
            .sub(
                theme,
                "Transparency",
                "How much of the desktop or wallpaper shows through the glass.",
                transparency,
                frosted,
            )
            .sub(
                theme,
                "Blur",
                "Blur behind menus, dialogs and tooltips.",
                frost_blur,
                frosted,
            );

        let has_wallpaper = !a.wallpaper.file.is_empty();
        let wallpaper_control = self.wallpaper_control(theme, has_wallpaper, cx);
        let wallpaper_blur =
            self.knob_slider(theme, WALLPAPER_BLUR, SliderFill::Accent, window, cx);
        let wallpaper_dim = self.knob_slider(theme, WALLPAPER_DIM, SliderFill::Accent, window, cx);
        let wallpaper_hint = if frosted {
            "Your own image behind Seiton, seen through the glass."
        } else {
            "Your own image behind Seiton. Shows with Frosted surfaces."
        };
        let wallpaper = Section::new("Wallpaper")
            .keywords("background image picture photo wallpaper")
            .row(theme, "Wallpaper", wallpaper_hint, wallpaper_control)
            .sub(
                theme,
                "Blur",
                "From sharp to soft colour.",
                wallpaper_blur,
                has_wallpaper,
            )
            .sub(
                theme,
                "Dim",
                "Veils the picture in the background tone so text stays calm.",
                wallpaper_dim,
                has_wallpaper,
            );
        let text = Section::new("Text").keywords("font size").row(
            theme,
            "Font",
            "Geist and Libron ship with Seiton; System UI uses the Windows font.",
            font,
        );
        let text = text.row(
            theme,
            "UI size",
            "Base text size in px; scales every label.",
            size,
        );
        let motion = Section::new("Motion")
            .keywords("animation")
            .row(theme, "Reduce motion", os_motion, motion)
            .row(
                theme,
                "Pause animations in the background",
                "Stop spinners and transitions while Seiton is not focused.",
                pause,
            );
        let preview = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(ui_size(layout::TEXT_SMALL))
            .text_color(theme.text_muted)
            .child(icon(Icon::Info).size(px(13.0)).text_color(theme.text_faint))
            .child(
                match crate::keymap::Keymap::of(cx)
                    .keys_for("seiton::ToggleAppearance")
                    .first()
                {
                    Some(k) => format!(
                        "{} switches between light and dark.",
                        crate::keymap::display(k)
                    ),
                    None => "The command palette can switch between light and dark.".into(),
                },
            );
        // #145, #147
        let episodes = Section::new("Episodes")
            .keywords("stills pictures images thumbnails spoilers blur mpv")
            .row(
                theme,
                "Episode stills",
                "Pictures on the episode cards, from AniZip. Each is downloaded once.",
                stills,
            )
            .row(
                theme,
                "Blur until watched",
                "Hide what happens in episodes you have not seen yet.",
                blur,
            )
            .row(
                theme,
                "Make thumbnails from my files with mpv",
                "For episodes without a still. mpv saves one frame per file; needs mpv.",
                thumbs,
            );
        vec![colours.footer(preview), wallpaper, text, motion, episodes]
    }
}

/// A tiny picture of the app window in light or dark, for the theme tiles, in the
/// current recipe's colours (#138).
fn mini_window(theme: &Theme, dark: bool) -> Div {
    let appearance = if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let t = Theme::from_spec(theme.spec.with_appearance(appearance));
    let (sidebar, main, line, title) = (t.surface, t.bg, t.surface_raised, t.text);
    let bar = |w: f32, c: gpui::Hsla| div().h(px(4.0)).w(gpui::relative(w)).rounded(px(2.0)).bg(c);
    div()
        .size_full()
        .flex()
        .flex_row()
        .child(div().w(px(18.0)).h_full().bg(sidebar))
        .child(
            div()
                .flex_1()
                .h_full()
                .bg(main)
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(bar(0.5, title))
                .child(bar(0.8, line))
                .child(bar(0.3, t.accent))
                .child(bar(0.65, line)),
        )
}
