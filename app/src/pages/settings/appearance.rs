//! Settings > Appearance (SET-APP-02, UI-16..19): colour scheme, accent, background tint, surface, UI
//! font and size, reduced motion. Every change applies live through
//! `crate::appearance::update`.

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::InputState;
use seiton_store::settings::{
    AccentPreset, AppearanceSettings, BackgroundTint, ColorScheme, ReducedMotion, SurfaceStyle,
};
use seiton_ui::icons::{Icon, icon};
use seiton_ui::input::search_field;
use seiton_ui::menu::{float, menu_list, popover_card, select_row, select_trigger};
use seiton_ui::theme::{Appearance, Theme, hairline, layout};
use seiton_ui::toggle::toggle_switch;
use seiton_ui::typography::{family_label, font_choices, ui_size};

use super::color_picker::PickTarget;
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

/// The five colours, in the same order in both rows.
const ACCENTS: [AccentPreset; 5] = [
    AccentPreset::Zeron,
    AccentPreset::Red,
    AccentPreset::Blue,
    AccentPreset::Amber,
    AccentPreset::Green,
];

const TINTS: [BackgroundTint; 5] = [
    BackgroundTint::Indigo,
    BackgroundTint::Red,
    BackgroundTint::Blue,
    BackgroundTint::Amber,
    BackgroundTint::Green,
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

    fn accent_swatches(
        &mut self,
        theme: &Theme,
        current: AccentPreset,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .children(ACCENTS.into_iter().map(|preset| {
                let color = crate::appearance::accent(preset, "");
                // Full strength, so the five stay recognisable at any saturation.
                let (_, primary) = color.pair(theme.appearance, 100);
                let selected = preset == current;
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "accent-{}",
                        color.label()
                    ))))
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
                    .tooltip(seiton_ui::dialog::text_tooltip(color.label()))
                    .child(div().size(px(14.0)).rounded_full().bg(primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_appearance(cx, |a| a.accent = preset);
                    }))
            }))
            .child(self.custom_swatch(theme, PickTarget::Accent, cx))
            .into_any_element()
    }

    /// Background tones (#138), one swatch each, drawn in the current appearance's version.
    fn tint_swatches(
        &mut self,
        theme: &Theme,
        current: BackgroundTint,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .children(TINTS.into_iter().map(|preset| {
                let tint = crate::appearance::tint(preset, "");
                let selected = preset == current;
                div()
                    .id(ElementId::from(SharedString::from(format!(
                        "tint-{}",
                        tint.label()
                    ))))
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
                    .tooltip(seiton_ui::dialog::text_tooltip(tint.label()))
                    .child(
                        div()
                            .size(px(14.0))
                            .rounded_full()
                            .bg(tint.swatch(theme.appearance))
                            .border_1()
                            .border_color(hairline(0.12)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_appearance(cx, |a| a.background_tint = preset);
                    }))
            }))
            .child(self.custom_swatch(theme, PickTarget::Tint, cx))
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
        let accents = self.accent_swatches(theme, a.accent, cx);
        let tints = self.tint_swatches(theme, a.background_tint, cx);
        let accent_saturation = self.saturation_slider(theme, PickTarget::Accent, cx);
        let tint_saturation = self.saturation_slider(theme, PickTarget::Tint, cx);
        let font = self.font_picker(theme, &a.font_family, cx);
        let colours = Section::new("Colours")
            .keywords(
                "dark light mode tint paper background colour color picker custom red purple \
                 blue yellow green saturation vivid grey",
            )
            .row_el(
                format!("Theme light dark system follow (currently {os})"),
                self.theme_tiles(theme, a.color_scheme, os, cx),
            )
            .row(
                theme,
                "Accent colour",
                "Highlights, selection and toggles. Custom uses the exact colour you pick.",
                accents,
            )
            .row(
                theme,
                "Accent saturation",
                "From grey to as vivid as your screen shows.",
                accent_saturation,
            )
            .row(
                theme,
                "Background tint",
                "Colour of the backgrounds: a pale version in light mode, a deep one in dark.",
                tints,
            )
            .row(
                theme,
                "Background saturation",
                "How much colour the backgrounds carry; 0 is plain grey.",
                tint_saturation,
            )
            .row(
                theme,
                "Surfaces",
                "Frosted glass, or solid opaque panels.",
                surface,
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
        vec![colours.footer(preview), text, motion, episodes]
    }
}

/// A tiny picture of the app window in light or dark, for the theme tiles. Light shows
/// the chosen tint (#138).
fn mini_window(theme: &Theme, dark: bool) -> Div {
    // The palette the tile pictures, so both tiles show the tint and accent in their own
    // appearance.
    let shown = Theme::new(
        if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        },
        (theme.accent_color, theme.accent_saturation),
        theme.surface_style,
        (theme.tint, theme.tint_saturation),
    );
    let (sidebar, main, line, title) = if dark {
        (
            shown.surface_overlay,
            shown.bg,
            shown.surface_raised,
            shown.text,
        )
    } else {
        (shown.surface, shown.bg, shown.surface_raised, shown.text)
    };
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
                .child(bar(0.3, shown.accent))
                .child(bar(0.65, line)),
        )
}
