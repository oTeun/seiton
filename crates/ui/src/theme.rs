//! Zeron design tokens (dark and light) as a gpui [`Global`] (UI-03).
//!
//! Numbers drive layout, colours are paint: sizes live in [`layout`], colours on
//! [`Theme`]. Alphas quoted at call sites (`ink(0.06)`, `hairline(0.08)`) are the
//! dark-mode values from Zeron; light derives from them like Zeron does: fills keep
//! their alpha with the tone flipped to black ([`INK_FILL_SCALE`]), hairlines scale up
//! so a 1 px edge survives a bright surround ([`INK_HAIRLINE_SCALE`]). The free paint
//! helpers ([`ink`], [`hairline`], [`wash`], [`scrim`], [`band`]) have no `cx`, so the
//! installed appearance is mirrored in an atomic that [`Theme::install`] writes.
//! See `docs/recon/zeron_design.md` sections 2.1-2.4.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{App, Global, Hsla, WindowAppearance, WindowBackgroundAppearance, hsla};

/// Fixed layout constants (px), lifted from Zeron's `theme.rs`.
pub mod layout {
    /// Unified custom titlebar height.
    pub const TITLEBAR_HEIGHT: f32 = 38.0;
    /// Extra top padding so content centres against the inset card below.
    pub const TITLEBAR_TOP_PAD: f32 = 4.0;
    /// Reserved status strip under the content card.
    pub const STATUS_STRIP_HEIGHT: f32 = 24.0;
    /// In-card page header height.
    pub const HEADER_HEIGHT: f32 = 44.0;
    /// Height of scroll edge-fade bands.
    pub const FADE_BAND: f32 = 24.0;
    /// Content card / panel corner radius.
    pub const PANEL_RADIUS: f32 = 10.0;
    /// Widest a column of settings-style cards grows; narrower windows use their full width
    /// (#3).
    pub const CONTENT_MAX_W: f32 = 1100.0;
    /// Buttons, chips.
    pub const CONTROL_RADIUS: f32 = 6.0;
    /// Popover/menu card radius.
    pub const CARD_RADIUS: f32 = 12.0;
    /// Padding inside a popover card.
    pub const CARD_INSET: f32 = 4.0;
    /// Menu row radius, concentric with the card (12 - 1 border - 4 inset).
    pub const MENU_ITEM_RADIUS: f32 = CARD_RADIUS - 1.0 - CARD_INSET;
    /// Dialog card radius.
    pub const DIALOG_RADIUS: f32 = 16.0;
    /// Command palette card radius.
    pub const PALETTE_RADIUS: f32 = 14.0;
    /// Corner radius of a floating (untiled) Linux client-side-decorated window.
    pub const LINUX_WINDOW_RADIUS: f32 = 10.0;
    /// Spacing scale (UX.md 4.1): padding, margins and gaps come from these steps.
    pub const SPACE_2XS: f32 = 2.0;
    pub const SPACE_XS: f32 = 4.0;
    pub const SPACE_SM: f32 = 8.0;
    pub const SPACE_MD: f32 = 12.0;
    pub const SPACE_LG: f32 = 16.0;
    pub const SPACE_XL: f32 = 24.0;
    pub const SPACE_2XL: f32 = 32.0;
    pub const SPACE_3XL: f32 = 48.0;
    /// Corner radii: badges and chips, art, everything larger uses the card radii above.
    pub const RADIUS_SM: f32 = 4.0;
    pub const RADIUS_LG: f32 = 8.0;
    /// Left and right gutter of every page body, and the top of its header.
    pub const PAGE_GUTTER: f32 = 36.0;
    pub const PAGE_TOP: f32 = 28.0;
    /// Sidebar width when expanded, and the range a drag can resize it to (G4).
    pub const SIDEBAR_WIDTH: f32 = 236.0;
    pub const SIDEBAR_MIN_WIDTH: f32 = 188.0;
    pub const SIDEBAR_MAX_WIDTH: f32 = 340.0;
    /// Dragging the sidebar narrower than this snaps it closed (G4).
    pub const SIDEBAR_SNAP_CLOSED: f32 = 140.0;
    /// The icon rail the sidebar becomes in narrow windows (UX.md 4.3).
    pub const RAIL_WIDTH: f32 = 52.0;
    /// Below this window width the expanded sidebar shows as the rail.
    pub const RAIL_BELOW_WIDTH: f32 = 1100.0;
    /// The compact bar a scrolled page header leaves behind.
    pub const COMPACT_BAR_HEIGHT: f32 = 44.0;
    /// Default and minimum window size.
    pub const WINDOW_SIZE: (f32, f32) = (1320.0, 880.0);
    pub const WINDOW_MIN_SIZE: (f32, f32) = (900.0, 600.0);
    /// Backdrop-blur sigma shared by floating cards.
    pub const MENU_BLUR: f32 = 16.0;
    /// Text sizes at the default base size of 16 (see `typography::ui_size`).
    pub const TEXT_BODY: f32 = 13.0;
    pub const TEXT_SMALL: f32 = 12.0;
    /// The floor: nothing in the app is smaller (UX.md A3).
    pub const TEXT_TINY: f32 = 12.0;
    pub const TEXT_FIELD: f32 = 14.0;
    pub const TEXT_TITLE: f32 = 15.0;
    pub const TEXT_SECTION: f32 = 17.0;
    pub const TEXT_PAGE_TITLE: f32 = 22.0;
}

/// Named strengths of the interactive wash (UX.md 4.1), the dark-mode alphas [`wash`] takes.
pub mod wash_level {
    /// A barely-there plate (striped rows, resting chips).
    pub const SUBTLE: f32 = 0.03;
    /// Pointer over a control.
    pub const HOVER: f32 = 0.06;
    /// A button held down.
    pub const PRESSED: f32 = 0.11;
}

/// Light or dark palette (UI-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    /// The palette matching what the OS reports for a window.
    pub fn from_window(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
        }
    }

    pub fn is_dark(self) -> bool {
        self == Self::Dark
    }
}

/// Accent presets (UI-17). One hue identity across both appearances; the same five colours
/// as the background tints ([`Tint`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AccentColor {
    /// Zeron's indigo, shown as Purple.
    #[default]
    Zeron,
    Red,
    Blue,
    /// Shown as Yellow.
    Amber,
    Green,
    /// A colour from the picker (`0xRRGGBB`), used as it is: only its chroma follows the
    /// saturation slider, and accent text moves off it just far enough to stay visible.
    Custom(u32),
}

impl AccentColor {
    pub const ALL: [Self; 5] = [Self::Zeron, Self::Red, Self::Blue, Self::Amber, Self::Green];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zeron => "Purple",
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Amber => "Yellow",
            Self::Green => "Green",
            Self::Custom(_) => "Custom",
        }
    }

    /// (primary, strong) accent pair for an appearance; see [`AccentColor::tones`].
    pub fn pair(self, appearance: Appearance, saturation: u8) -> (Hsla, Hsla) {
        let tones = self.tones(appearance, saturation);
        (tones.text, tones.fill)
    }

    /// The accent's tones, authored in oklch (#138). `saturation` (0-100) is each tone's
    /// share of the most chroma its hue holds at its lightness inside the sRGB gamut, so 100
    /// is as vivid as the screen can show and 0 is grey. Presets keep these contrasts:
    ///
    /// - `text` (links, icons, focus ring) keeps 4.5:1 on the shell and panel.
    /// - `fill` (selected chips, checks, bars) keeps 4.5:1 with `on_fill`. Hues whose
    ///   gamut cusp is light (yellow, green) are only vivid as light tones, so in dark mode
    ///   they get a bright fill with dark text, like Radix Colors' step 9. Light mode needs
    ///   fills that stand off a pale page, so there `fill` is the deep `text` tone with
    ///   white text.
    ///
    /// A custom colour keeps its own lightness (see [`custom_accent_tones`]).
    pub fn tones(self, appearance: Appearance, saturation: u8) -> AccentTones {
        let s = f32::from(saturation.min(100)) / 100.0;
        if let Self::Custom(rgb) = self {
            return custom_accent_tones(rgb, appearance, s);
        }
        let (h, dark, strong, dark_ink, light) = self.authored();
        let tone = |l: f32| oklch(l, s * max_chroma(l, h), h);
        // Chroma darkens a tone a little, so a desaturated one can fall short of the
        // contrast its authored lightness was chosen for; those move until they meet it.
        let reads = |a: Hsla, b: Hsla| contrast(a, b) >= 4.6;
        match appearance {
            Appearance::Dark => {
                let plane = neutral(0.22);
                let ink = if dark_ink {
                    neutral(0.18)
                } else {
                    neutral(0.985)
                };
                let step = if dark_ink { 0.01 } else { -0.01 };
                AccentTones {
                    text: settle(&tone, dark, 0.01, |c| reads(c, plane)),
                    fill: settle(&tone, strong, step, |c| reads(c, ink)),
                    on_fill: ink,
                }
            }
            Appearance::Light => {
                let (plane, white) = (neutral(0.885), neutral(0.985));
                let tone = settle(&tone, light, -0.01, |c| reads(c, plane) && reads(c, white));
                AccentTones {
                    text: tone,
                    fill: tone,
                    on_fill: white,
                }
            }
        }
    }

    /// The saturation (0-100) that gives `rgb` its own chroma, for a typed hex colour.
    pub fn saturation_of(rgb: u32) -> u8 {
        let (l, c, h) = rgb_to_oklch(rgb);
        let max = max_chroma(l, h);
        if max <= 0.0 {
            return 0;
        }
        (c / max * 100.0).round().clamp(0.0, 100.0) as u8
    }

    /// The authored hue and lightnesses: (hue, dark text, dark fill, whether the dark fill
    /// takes dark text, light text and fill).
    fn authored(self) -> (f32, f32, f32, bool, f32) {
        match self {
            Self::Zeron => (277.0, 0.673, 0.565, false, 0.511),
            Self::Red => (27.0, 0.69, 0.575, false, 0.52),
            Self::Blue => (258.0, 0.70, 0.56, false, 0.49),
            Self::Amber => (78.0, 0.78, 0.78, true, 0.49),
            Self::Green => (152.0, 0.74, 0.74, true, 0.47),
            // Derived in `custom_accent_tones`; never reached.
            Self::Custom(_) => Self::Zeron.authored(),
        }
    }
}

/// An oklch triple (L 0..1, C, H degrees).
type Lch = (f32, f32, f32);

/// Contrast a custom accent's text tone keeps: WCAG's 3:1 for UI parts with a little room,
/// against reference planes a touch harder than the real ones.
const CUSTOM_CONTRAST: f32 = 3.2;

/// `tone` at lightness `from`, or the first one `step`ping away from it (0.01 at a time)
/// where `ok` holds.
fn settle(tone: &dyn Fn(f32) -> Hsla, from: f32, step: f32, ok: impl Fn(Hsla) -> bool) -> Hsla {
    (0..=100)
        .map(|i| tone((from + step * i as f32).clamp(0.0, 1.0)))
        .find(|&c| ok(c))
        .unwrap_or_else(|| tone(from))
}

/// Tones of a picked accent (`s` its saturation, 0..1). The pick is the fill, exactly as
/// picked, with white or dark text on it, whichever reads better. Accent text uses the pick
/// too, unless it would vanish into the page (navy in dark mode, pale yellow in light):
/// then it moves lighter or darker just far enough to keep 3:1.
fn custom_accent_tones(rgb: u32, appearance: Appearance, s: f32) -> AccentTones {
    let (l, _, h) = rgb_to_oklch(rgb);
    let tone = |l: f32| oklch(l, s * max_chroma(l, h), h);
    let picked = tone(l);
    let (white, ink) = (neutral(0.985), neutral(0.18));
    let on_fill = if contrast(white, picked) >= contrast(ink, picked) {
        white
    } else {
        ink
    };
    let (plane, step) = match appearance {
        Appearance::Dark => (neutral(0.30), 0.01),
        Appearance::Light => (neutral(0.82), -0.01),
    };
    let text = settle(&tone, l, step, |c| contrast(c, plane) >= CUSTOM_CONTRAST);
    AccentTones {
        text,
        fill: picked,
        on_fill,
    }
}

/// An accent's tones for one appearance (see [`AccentColor::tones`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentTones {
    pub text: Hsla,
    pub fill: Hsla,
    pub on_fill: Hsla,
}

/// Frosted glass or opaque surfaces (UI-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Surface {
    #[default]
    Frosted,
    Opaque,
}

/// Background tint (#138): the hue the planes take, the same five colours as the accents
/// ([`AccentColor`]). How much colour they carry is a separate saturation (see
/// [`Backdrop`]); each tint has a light version (a paper tone) and a dark version (a deep
/// tone of the same hue).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Tint {
    /// Shown as Purple.
    Indigo,
    Red,
    Blue,
    /// Shown as Yellow; at the default saturation the warm paper of the light theme.
    #[default]
    Amber,
    Green,
    /// A colour from the picker (`0xRRGGBB`); only its hue is used.
    Custom(u32),
}

impl Tint {
    /// The presets (everything but [`Tint::Custom`]).
    pub const ALL: [Self; 5] = [
        Self::Indigo,
        Self::Red,
        Self::Blue,
        Self::Amber,
        Self::Green,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Indigo => "Purple",
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Amber => "Yellow",
            Self::Green => "Green",
            Self::Custom(_) => "Custom",
        }
    }

    /// Hue in degrees.
    pub fn hue(self) -> f32 {
        match self {
            Self::Indigo => 277.0,
            Self::Red => 20.0,
            Self::Blue => 255.0,
            Self::Amber => 85.0,
            Self::Green => 150.0,
            Self::Custom(rgb) => rgb_to_oklch(rgb).2,
        }
    }

    /// The tint at swatch strength in `appearance`, for the settings picker: strong enough
    /// to tell the hues apart whatever the saturation slider says.
    pub fn swatch(self, appearance: Appearance) -> Hsla {
        self.swatch_at(appearance, 70)
    }

    /// A sample of the tint's planes at `saturation`, for the saturation slider.
    pub fn swatch_at(self, appearance: Appearance, saturation: u8) -> Hsla {
        let b = Backdrop::new(self, saturation);
        match appearance {
            Appearance::Light => b.tone(0.86, 1.0),
            Appearance::Dark => b.dark_tone(0.38, 1.0),
        }
    }
}

/// A tint at a saturation: the chroma the light and dark planes carry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backdrop {
    h: f32,
    light: f32,
    dark: f32,
}

impl Backdrop {
    /// Chroma of the light planes at saturation 100 (pale tones hold a lot of it).
    const LIGHT_MAX: f32 = 0.12;
    /// Chroma of the dark planes at saturation 100, where deep tones hold less.
    const DARK_MAX: f32 = 0.09;

    /// `saturation` 0-100 runs on a square curve: the subtle paper tones the defaults use sit
    /// in the first third, the rest of the slider goes up to strongly coloured planes.
    pub fn new(tint: Tint, saturation: u8) -> Self {
        let s = f32::from(saturation.min(100)) / 100.0;
        let s2 = s * s;
        Self {
            h: tint.hue(),
            light: s2 * Self::LIGHT_MAX,
            dark: s2 * Self::DARK_MAX,
        }
    }

    /// A light-theme plane at oklch lightness `l`, carrying `chroma_scale` times the tint's
    /// chroma (the shell takes a little more), kept inside the gamut.
    pub fn tone(self, l: f32, chroma_scale: f32) -> Hsla {
        oklch(
            l,
            (self.light * chroma_scale).min(max_chroma(l, self.h)),
            self.h,
        )
    }

    /// Light-theme ink at lightness `l`: the tint's hue, but never more than a hint of it.
    fn ink(self, l: f32) -> Hsla {
        oklch(l, (self.light * 0.8).min(0.025), self.h)
    }

    /// A dark-theme plane at oklch lightness `l` in the tint's hue, its chroma kept inside
    /// the sRGB gamut (deep tones hold little).
    pub fn dark_tone(self, l: f32, chroma_scale: f32) -> Hsla {
        oklch(
            l,
            (self.dark * chroma_scale).min(max_chroma(l, self.h) * 0.9),
            self.h,
        )
    }

    /// The dark plane that replaces the neutral `grey(value)`; saturation 0 keeps the grey
    /// exactly.
    fn dark_grey(self, value: u8) -> Hsla {
        if self.dark <= 0.0 {
            grey(value)
        } else {
            let v = u32::from(value);
            self.dark_tone(rgb_to_oklch(v << 16 | v << 8 | v).0, 1.0)
        }
    }
}

/// The colour tokens. Installed with [`Theme::install`], read anywhere with
/// [`Theme::of`].
#[derive(Clone, Debug)]
pub struct Theme {
    pub appearance: Appearance,
    pub accent_color: AccentColor,
    /// 0-100, see [`AccentColor::tones`].
    pub accent_saturation: u8,
    pub surface_style: Surface,
    /// Hue of the backgrounds.
    pub tint: Tint,
    /// 0-100, see [`Backdrop::new`].
    pub tint_saturation: u8,
    /// Main panel (the content card), opaque; paint panels with [`Theme::panel`].
    pub bg: Hsla,
    /// Shell / sidebar tone.
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_raised_hover: Hsla,
    pub surface_card: Hsla,
    pub surface_dialog: Hsla,
    /// Popover / palette body.
    pub surface_overlay: Hsla,
    pub element_hover: Hsla,
    pub element_active: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub input_bg: Hsla,
    /// Recessed header/footer strip.
    pub band: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub text_dim: Hsla,
    /// Primary button plate and the text on it.
    pub solid: Hsla,
    pub on_solid: Hsla,
    /// Toggle-switch thumb.
    pub thumb: Hsla,
    /// Accent text, icons and rings.
    pub accent: Hsla,
    /// Accent fill; put text on it in `on_accent`.
    pub accent_strong: Hsla,
    pub accent_wash: Hsla,
    pub selection: Hsla,
    /// Text on `accent_strong` (not on `accent`, which can be lighter in dark mode).
    pub on_accent: Hsla,
    /// Text caret in inputs.
    pub caret: Hsla,
    pub danger: Hsla,
    pub danger_muted: Hsla,
    pub danger_strong: Hsla,
    pub warning: Hsla,
    pub warning_muted: Hsla,
    pub success: Hsla,
    pub success_muted: Hsla,
}

impl Global for Theme {}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

/// Process-wide mirror of the installed appearance for the context-free helpers.
static CURRENT_APPEARANCE: AtomicU8 = AtomicU8::new(0);

/// The appearance the free paint helpers paint for.
pub fn current_appearance() -> Appearance {
    match CURRENT_APPEARANCE.load(Ordering::Relaxed) {
        1 => Appearance::Light,
        _ => Appearance::Dark,
    }
}

/// Point the free paint helpers at an appearance ([`Theme::install`] does this).
pub fn set_current_appearance(appearance: Appearance) {
    let v = match appearance {
        Appearance::Dark => 0,
        Appearance::Light => 1,
    };
    CURRENT_APPEARANCE.store(v, Ordering::Relaxed);
}

/// Light-mode alpha multiplier for fills: the same number, only the tone flips.
pub const INK_FILL_SCALE: f32 = 1.0;
/// Light-mode alpha multiplier for hairlines (capped at 0.5).
pub const INK_HAIRLINE_SCALE: f32 = 1.35;

impl Theme {
    /// Base coverage of the window glass over the blurred desktop, before
    /// [`Theme::see_through`].
    const BASE_GLASS_ALPHA: f32 = 0.80;

    /// Default accent saturation: presets at full strength.
    pub const ACCENT_SATURATION: u8 = 100;
    /// Default tint saturation: the subtle paper tone.
    pub const TINT_SATURATION: u8 = 35;

    /// Zeron Dark with the default indigo accent and frost.
    pub fn dark() -> Self {
        Self::with_defaults(Appearance::Dark)
    }

    /// Light with the default indigo accent, frost and paper tint.
    pub fn light() -> Self {
        Self::with_defaults(Appearance::Light)
    }

    fn with_defaults(appearance: Appearance) -> Self {
        Self::new(
            appearance,
            (AccentColor::Zeron, Self::ACCENT_SATURATION),
            Surface::Frosted,
            (Tint::Amber, Self::TINT_SATURATION),
        )
    }

    /// Build the palette for an appearance, accent and its saturation, surface preference,
    /// and background tint and its saturation.
    pub fn new(
        appearance: Appearance,
        (accent_color, accent_saturation): (AccentColor, u8),
        surface_style: Surface,
        (tint, tint_saturation): (Tint, u8),
    ) -> Self {
        let AccentTones {
            text: accent,
            fill: accent_strong,
            on_fill: on_accent,
        } = accent_color.tones(appearance, accent_saturation);
        let backdrop = Backdrop::new(tint, tint_saturation);
        match appearance {
            Appearance::Dark => Self {
                appearance,
                accent_color,
                accent_saturation,
                surface_style,
                tint,
                tint_saturation,
                // The planes take the tint's dark tone; saturation 0 keeps the exact neutrals.
                bg: backdrop.dark_grey(6),
                surface: backdrop.dark_grey(13),
                surface_raised: backdrop.dark_tone(0.235, 1.0),
                surface_raised_hover: backdrop.dark_tone(0.29, 1.0),
                surface_card: backdrop.dark_grey(14),
                surface_dialog: backdrop.dark_grey(16),
                surface_overlay: backdrop.dark_grey(22),
                element_hover: hsla(0.0, 0.0, 0.92, 0.11),
                element_active: hsla(0.0, 0.0, 0.92, 0.16),
                border: hsla(0.0, 0.0, 1.0, 0.08),
                border_strong: hsla(0.0, 0.0, 1.0, 0.14),
                input_bg: hsla(0.0, 0.0, 1.0, 0.03),
                band: band_for(appearance),
                text: neutral(0.922),
                text_muted: neutral(0.708),
                text_faint: neutral(0.556),
                text_dim: grey(0x98),
                solid: neutral(0.922),
                on_solid: grey(14),
                thumb: neutral(0.922),
                accent,
                accent_strong,
                accent_wash: accent_strong.opacity(0.45),
                selection: accent.opacity(0.35),
                on_accent,
                caret: accent,
                danger: oklch(0.704, 0.191, 22.216),
                danger_muted: oklch(0.808, 0.114, 19.571),
                danger_strong: oklch(0.58, 0.16, 25.0),
                warning: oklch(0.828, 0.189, 84.429),
                warning_muted: oklch(0.924, 0.12, 95.746),
                success: oklch(0.765, 0.177, 163.223),
                success_muted: oklch(0.845, 0.143, 164.978),
            },
            Appearance::Light => {
                // Light is designed, not inverted: the content card is the lightest
                // plane and the shell recedes by getting darker. Nothing is pure white
                // (#138): the card sits at L 0.925 in the tint's paper tone, floating
                // cards and fields lift slightly above it, and ink takes the same hue.
                let paper = |l: f32| backdrop.tone(l, 1.0);
                let ink = |l: f32| backdrop.ink(l);
                Self {
                    appearance,
                    accent_color,
                    accent_saturation,
                    surface_style,
                    tint,
                    tint_saturation,
                    bg: paper(0.925),
                    surface: backdrop.tone(0.89, 1.25),
                    surface_raised: backdrop.tone(0.865, 1.25),
                    surface_raised_hover: backdrop.tone(0.835, 1.25),
                    surface_card: paper(0.925),
                    surface_dialog: paper(0.945),
                    surface_overlay: paper(0.945),
                    element_hover: hsla(0.0, 0.0, 0.10, 0.06),
                    element_active: hsla(0.0, 0.0, 0.10, 0.10),
                    border: hsla(0.0, 0.0, 0.0, 0.10),
                    border_strong: hsla(0.0, 0.0, 0.0, 0.17),
                    input_bg: paper(0.945),
                    band: band_for(appearance),
                    text: ink(0.25),
                    // Dark enough to hold 4.5:1 on the frosted card over a black desktop.
                    text_muted: ink(0.41),
                    text_faint: ink(0.50),
                    text_dim: ink(0.48),
                    solid: ink(0.25),
                    on_solid: paper(0.97),
                    thumb: paper(0.985),
                    accent,
                    accent_strong,
                    accent_wash: accent.opacity(0.10),
                    selection: accent.opacity(0.24),
                    on_accent,
                    caret: accent,
                    danger: oklch(0.577, 0.245, 27.325),
                    danger_muted: oklch(0.505, 0.213, 27.518),
                    danger_strong: oklch(0.51, 0.20, 25.0),
                    warning: oklch(0.555, 0.163, 48.998),
                    warning_muted: oklch(0.473, 0.137, 46.201),
                    success: oklch(0.596, 0.145, 163.225),
                    success_muted: oklch(0.508, 0.118, 165.612),
                }
            }
        }
    }

    pub fn is_dark(&self) -> bool {
        self.appearance.is_dark()
    }

    /// Install (or replace) the theme global, point the free paint helpers at its
    /// appearance and sync gpui-base's scrollbar colours to it. Callers changing the
    /// theme at runtime also call `cx.refresh_windows()`.
    pub fn install(self, cx: &mut App) {
        set_current_appearance(self.appearance);
        let (normal, hover, active) = (
            self.text.opacity(0.30),
            self.text.opacity(0.42),
            self.text.opacity(0.55),
        );
        gpui_base::Theme::global_mut(cx).scrollbar.styles = gpui_base::ScrollbarStyles::default()
            .thumb(|style| style.bg(normal))
            .thumb_hover(|style| style.bg(hover))
            .thumb_active(|style| style.bg(active));
        cx.set_global(self);
        crate::input::restyle_all(cx);
    }

    /// Read the theme global.
    pub fn of(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// The shell tint painted over the (blurred) window background; fully opaque
    /// with the Opaque surface preference.
    pub fn glass(&self) -> Hsla {
        match self.surface_style {
            Surface::Opaque => self.surface,
            Surface::Frosted => self.surface.opacity(self.glass_alpha()),
        }
    }

    /// Fill of the content card and the panels beside it (Now Playing bar), so the
    /// frost shows through the main frame too, darker than the sidebar (light: whiter).
    pub fn panel(&self) -> Hsla {
        match self.surface_style {
            Surface::Opaque => self.bg,
            Surface::Frosted => self.bg.opacity(self.panel_alpha()),
        }
    }

    /// Window translucency over the blurred backdrop: glass on Windows/macOS, opaque on
    /// Linux because compositor blur is not guaranteed.
    fn glass_alpha(&self) -> f32 {
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            self.blurred_glass_alpha()
        } else {
            1.0
        }
    }

    fn blurred_glass_alpha(&self) -> f32 {
        self.frost_alpha(Self::BASE_GLASS_ALPHA)
    }

    /// How much more of the backdrop every frosted layer lets through than its base
    /// alpha says. Light would want more (a wash over near-white reads fainter than over
    /// near-black), but past ~1.55 the shell over a white desktop gets whiter than the
    /// content card.
    fn see_through(&self) -> f32 {
        match self.appearance {
            Appearance::Dark => 1.5,
            Appearance::Light => 1.5,
        }
    }

    /// Coverage of a frosted layer lying directly on a backdrop (desktop or blurred
    /// page): its transparency `1 - base` scaled by [`Theme::see_through`]. Layers
    /// stacked on another frosted layer (the content panel) keep their own alpha and
    /// inherit the extra see-through from the layer below.
    fn frost_alpha(&self, base: f32) -> f32 {
        (1.0 - (1.0 - base) * self.see_through()).clamp(0.0, 1.0)
    }

    /// Content-panel translucency over the shell glass where the window is blurred
    /// (Windows/macOS); opaque on Linux like the shell itself.
    fn panel_alpha(&self) -> f32 {
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            self.blurred_panel_alpha()
        } else {
            1.0
        }
    }

    /// Light keeps a little more coverage so muted text holds 4.5:1 over a dark desktop.
    fn blurred_panel_alpha(&self) -> f32 {
        match self.appearance {
            Appearance::Dark => 0.40,
            Appearance::Light => 0.45,
        }
    }

    /// Whether [`Theme::panel`] lets the backdrop through, so anything fading into
    /// the panel must fade to transparent rather than to an opaque fill.
    pub fn is_panel_translucent(&self) -> bool {
        self.panel().a < 1.0
    }

    /// Whether floating cards paint a backdrop blur (scene level, so it works
    /// on every platform including opaque-window Linux).
    pub fn is_frost(&self) -> bool {
        self.surface_style == Surface::Frosted
    }

    /// The window background gpui should request from the platform.
    pub fn window_background(&self) -> WindowBackgroundAppearance {
        if cfg!(target_os = "linux") {
            // Transparent so the client-side rounded corners show through.
            WindowBackgroundAppearance::Transparent
        } else if self.surface_style == Surface::Opaque {
            WindowBackgroundAppearance::Opaque
        } else {
            WindowBackgroundAppearance::Blurred
        }
    }

    /// Fill of a floating card (popover, menu, dialog, tooltip).
    pub fn float_bg(&self) -> Hsla {
        match (self.is_frost(), self.appearance) {
            (true, Appearance::Dark) => self.bg.opacity(self.frost_alpha(0.55)),
            // Light frost keeps more coverage so menu text stays legible over posters.
            (true, Appearance::Light) => self.surface_overlay.opacity(self.frost_alpha(0.72)),
            (false, _) => self.surface_overlay,
        }
    }

    /// Background of the selected/active row.
    pub fn selected_bg(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => wash_for(self.appearance, 0.11),
            Appearance::Light => wash_for(self.appearance, 0.06),
        }
    }

    /// The wash over banner art that text sits on (UX.md R1): strong enough that body text
    /// keeps 4.5:1 over a pure white or pure black banner (see `banner_text_is_legible`).
    pub fn banner_scrim(&self) -> Hsla {
        self.bg.opacity(BANNER_SCRIM)
    }

    /// Keyboard focus ring (issue #14): the accent, which keeps 3:1 against the
    /// panel in every appearance (see the `accent` contrast test).
    pub fn focus_ring(&self) -> Hsla {
        self.accent
    }

    /// Soft translucent fill; see [`ink`].
    pub fn ink(&self, alpha: f32) -> Hsla {
        ink_for(self.appearance, alpha)
    }

    /// Hairline for borders and dividers; see [`hairline`].
    pub fn hairline(&self, alpha: f32) -> Hsla {
        hairline_for(self.appearance, alpha)
    }

    /// Interactive-state wash; see [`wash`].
    pub fn wash(&self, alpha: f32) -> Hsla {
        wash_for(self.appearance, alpha)
    }

    /// Modal backdrop; see [`scrim`].
    pub fn scrim(&self, alpha_dark: f32) -> Hsla {
        scrim_for(self.appearance, alpha_dark)
    }
}

/// Translucent fill ink (white on dark, black on light) for chip plates and
/// control fills. `alpha` is the dark-mode value.
pub fn ink(alpha: f32) -> Hsla {
    ink_for(current_appearance(), alpha)
}

fn ink_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 1.0, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.0, alpha * INK_FILL_SCALE),
    }
}

/// Translucent ink for 1px borders, dividers and rings.
pub fn hairline(alpha: f32) -> Hsla {
    hairline_for(current_appearance(), alpha)
}

fn hairline_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 1.0, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.0, (alpha * INK_HAIRLINE_SCALE).min(0.5)),
    }
}

/// Softened ink for hover/selection plates: stops short of pure white (or black)
/// so they read as tinted glass. Hover fades rest on `wash(0.0)`.
pub fn wash(alpha: f32) -> Hsla {
    wash_for(current_appearance(), alpha)
}

fn wash_for(appearance: Appearance, alpha: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.92, alpha),
        Appearance::Light => hsla(0.0, 0.0, 0.10, alpha * INK_FILL_SCALE),
    }
}

/// Recessed strip tone (translucent black).
pub fn band() -> Hsla {
    band_for(current_appearance())
}

fn band_for(appearance: Appearance) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.0, 0.16),
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.045),
    }
}

/// Modal backdrop; `alpha_dark` is the dark value (light scales it down so the
/// page does not bruise).
pub fn scrim(alpha_dark: f32) -> Hsla {
    scrim_for(current_appearance(), alpha_dark)
}

fn scrim_for(appearance: Appearance, alpha_dark: f32) -> Hsla {
    match appearance {
        Appearance::Dark => hsla(0.0, 0.0, 0.0, alpha_dark),
        Appearance::Light => hsla(0.0, 0.0, 0.0, 0.32 * (alpha_dark / 0.60)),
    }
}

/// Exact achromatic tone from an 8-bit channel (`grey(13)` is `#0d0d0d`).
pub fn grey(value: u8) -> Hsla {
    hsla(0.0, 0.0, f32::from(value) / 255.0, 1.0)
}

/// Achromatic oklch tone (chroma 0) as [`Hsla`].
pub fn neutral(lightness: f32) -> Hsla {
    let [v, _, _] = oklch_to_srgb(lightness, 0.0, 0.0);
    hsla(0.0, 0.0, v, 1.0)
}

/// CSS-notation oklch (L 0..1, C, H degrees) as [`Hsla`].
pub fn oklch(l: f32, c: f32, h_deg: f32) -> Hsla {
    let [r, g, b] = oklch_to_srgb(l, c, h_deg);
    let (h, s, l) = rgb_to_hsl(r, g, b);
    hsla(h, s, l, 1.0)
}

/// Linear interpolation between two colours in HSL space (hue-shortest-path is
/// unnecessary for the achromatic ramps this is used on).
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let l = |a: f32, b: f32| a + (b - a) * t;
    hsla(
        l(from.h, to.h),
        l(from.s, to.s),
        l(from.l, to.l),
        l(from.a, to.a),
    )
}

/// Opacity of [`Theme::banner_scrim`]: enough for 4.5:1 text over a white banner pixel with
/// the lightest tinted background.
pub const BANNER_SCRIM: f32 = 0.65;

/// WCAG contrast ratio between two opaque colours (alpha ignored).
pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let lum = |c: Hsla| {
        let [r, g, b] = hsl_to_rgb(c.h, c.s, c.l);
        let lin = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    };
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// HSL (all 0..1) to sRGB (0..1).
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= f32::EPSILON {
        return [l, l, l];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

/// `0xRRGGBB` as oklch (L 0..1, C, H degrees); the inverse of [`oklch`].
pub fn rgb_to_oklch(rgb: u32) -> Lch {
    let channel = |shift: u32| {
        let v = ((rgb >> shift) & 0xff) as f32 / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (channel(16), channel(8), channel(0));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let ok_l = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let c = a.hypot(bb);
    let h = if c < 1e-4 {
        0.0
    } else {
        bb.atan2(a).to_degrees().rem_euclid(360.0)
    };
    (ok_l, c, h)
}

/// `0xRRGGBB` of a colour (alpha ignored).
pub fn hsla_to_rgb24(c: Hsla) -> u32 {
    let [r, g, b] = hsl_to_rgb(c.h, c.s, c.l);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    byte(r) << 16 | byte(g) << 8 | byte(b)
}

/// `0xRRGGBB` as an opaque colour.
pub fn rgb24(rgb: u32) -> Hsla {
    gpui::Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

/// `#rrggbb` (or `rrggbb`, or the `#rgb` short form) as `0xRRGGBB`.
pub fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    let full = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_string(),
        _ => return None,
    };
    u32::from_str_radix(&full, 16).ok()
}

/// `0xRRGGBB` as `#rrggbb`.
pub fn format_hex(rgb: u32) -> String {
    format!("#{:06x}", rgb & 0xff_ffff)
}

/// The most chroma hue `h` holds at lightness `l` inside the sRGB gamut.
pub fn max_chroma(l: f32, h: f32) -> f32 {
    let inside = |c: f32| {
        oklch_to_linear(l, c, h)
            .iter()
            .all(|v| (-1e-4..=1.0 + 1e-4).contains(v))
    };
    let (mut lo, mut hi) = (0.0_f32, 0.4_f32);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if inside(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Björn Ottosson's OKLab to sRGB (the matrices CSS Color 4 uses), gamut-clamped.
fn oklch_to_srgb(l: f32, c: f32, h_deg: f32) -> [f32; 3] {
    oklch_to_linear(l, c, h_deg).map(gamma_encode)
}

/// OKLCh to linear-light sRGB, unclamped (out-of-gamut channels leave 0..1).
fn oklch_to_linear(l: f32, c: f32, h_deg: f32) -> [f32; 3] {
    let h = h_deg.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    [r, g, b]
}

fn gamma_encode(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB (0..1) to HSL (gpui convention, all components 0..1).
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let delta = max - min;
    if delta < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        delta / (2.0 - max - min)
    } else {
        delta / (max + min)
    };
    let h = if (max - r).abs() < f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } / 6.0;
    (h, s, l)
}

/// Serialises tests that flip the process-wide appearance mirror.
#[cfg(test)]
pub(crate) fn lock_appearance() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_matches_hex() {
        let g = grey(13);
        assert!((g.l - 13.0 / 255.0).abs() < 1e-6 && g.s == 0.0);
    }

    #[test]
    fn neutral_scale_is_monotonic_and_achromatic() {
        let (a, b) = (neutral(0.235), neutral(0.922));
        assert!(a.l < b.l);
        assert_eq!((a.s, b.s), (0.0, 0.0));
        // Tailwind neutral-200 (#e5e5e5).
        assert!((b.l - 229.0 / 255.0).abs() < 0.01);
    }

    #[test]
    fn indigo_accent_is_blue_violet() {
        let c = oklch(0.673, 0.182, 276.935);
        assert!(c.h > 0.6 && c.h < 0.7, "hue {}", c.h);
        assert!(c.s > 0.7);
    }

    /// Picker colours the palette must survive: the hue wheel at full strength, the
    /// extremes, greys and a few deep and pale picks.
    const PICKS: [u32; 16] = [
        0xff0000, 0xff8000, 0xffff00, 0x80ff00, 0x00ff00, 0x00ffff, 0x0080ff, 0x0000ff, 0x8000ff,
        0xff00ff, 0xffffff, 0x000000, 0x808080, 0x3a0a10, 0xf5d000, 0xd8e8ff,
    ];

    const SATURATIONS: [u8; 3] = [0, 50, 100];

    /// Presets and picks, each at a few saturations.
    fn accents() -> impl Iterator<Item = (AccentColor, u8)> + Clone {
        AccentColor::ALL
            .into_iter()
            .chain(PICKS.into_iter().map(AccentColor::Custom))
            .flat_map(|a| SATURATIONS.into_iter().map(move |s| (a, s)))
    }

    fn tints() -> impl Iterator<Item = (Tint, u8)> + Clone {
        Tint::ALL
            .into_iter()
            .chain(PICKS.into_iter().map(Tint::Custom))
            .flat_map(|t| {
                [0, Theme::TINT_SATURATION, 100]
                    .into_iter()
                    .map(move |s| (t, s))
            })
    }

    /// Every appearance, accent and tint combination, custom picks included.
    fn all_themes(surface: Surface) -> impl Iterator<Item = Theme> {
        [Appearance::Dark, Appearance::Light]
            .into_iter()
            .flat_map(|a| accents().map(move |c| (a, c)))
            .flat_map(move |(a, c)| tints().map(move |t| Theme::new(a, c, surface, t)))
    }

    fn id(t: &Theme) -> String {
        format!(
            "{:?} {:?}@{} {:?}@{}",
            t.appearance, t.accent_color, t.accent_saturation, t.tint, t.tint_saturation
        )
    }

    #[test]
    fn text_is_legible_in_every_palette() {
        for t in all_themes(Surface::Frosted) {
            let id = id(&t);
            assert!(contrast(t.text, t.bg) >= 12.0, "{id} text");
            assert!(contrast(t.text_muted, t.bg) >= 4.5, "{id} muted");
            assert!(contrast(t.text, t.surface) >= 7.0, "{id} shell");
            assert!(contrast(t.on_solid, t.solid) >= 7.0, "{id} solid");
            // Accent text (links, checks, the active sidebar row) reads on page and shell.
            // A picked colour is used as picked, so it only promises the 3:1 of UI parts.
            let custom = matches!(t.accent_color, AccentColor::Custom(_));
            let (text_min, fill_min) = if custom { (3.0, 4.2) } else { (4.5, 4.5) };
            for (plane, bg) in [("panel", t.bg), ("shell", t.surface)] {
                let c = contrast(t.accent, bg);
                assert!(c >= text_min, "{id} accent on {plane} {c}");
            }
            // Text and icons on accent fills (#138).
            let c = contrast(t.on_accent, t.accent_strong);
            assert!(c >= fill_min, "{id} on accent {c}");
        }
    }

    #[test]
    fn banner_text_is_legible() {
        // The scrim is composited in sRGB over the worst banner pixels: white and black.
        let over = |top: Hsla, alpha: f32, under: [f32; 3]| -> Hsla {
            let [r, g, b] = hsl_to_rgb(top.h, top.s, top.l);
            gpui::Rgba {
                r: r * alpha + under[0] * (1.0 - alpha),
                g: g * alpha + under[1] * (1.0 - alpha),
                b: b * alpha + under[2] * (1.0 - alpha),
                a: 1.0,
            }
            .into()
        };
        for t in all_themes(Surface::Opaque) {
            for pixel in [[1.0, 1.0, 1.0], [0.0, 0.0, 0.0]] {
                let plate = over(t.bg, BANNER_SCRIM, pixel);
                let c = contrast(t.text, plate);
                assert!(c >= 4.5, "{} {pixel:?} {c}", id(&t));
            }
        }
    }

    #[test]
    fn focus_ring_meets_non_text_contrast() {
        // WCAG 1.4.11: a focus indicator needs 3:1 against what it sits on.
        for t in all_themes(Surface::Opaque) {
            assert!(contrast(t.focus_ring(), t.bg) >= 3.0, "{}", id(&t));
        }
    }

    #[test]
    fn light_is_designed_not_inverted() {
        let (d, l) = (Theme::dark(), Theme::light());
        assert!(d.bg.l < d.surface.l, "dark: content darker than shell");
        assert!(l.bg.l > l.surface.l, "light: content lighter than shell");
        // Light accents move down the scale.
        assert!(l.accent.l < d.accent.l);
    }

    #[test]
    fn light_has_no_pure_white_surface() {
        // #138: the light theme was too bright.
        for tint in tints() {
            let t = Theme::new(
                Appearance::Light,
                (AccentColor::Zeron, 100),
                Surface::Opaque,
                tint,
            );
            for (name, c) in [
                ("bg", t.bg),
                ("surface", t.surface),
                ("card", t.surface_card),
                ("dialog", t.surface_dialog),
                ("overlay", t.surface_overlay),
                ("input", t.input_bg),
            ] {
                assert!(c.l < 0.96, "{tint:?} {name} {}", c.l);
            }
            // Floating cards and fields lift above the page; the shell recedes.
            assert!(t.surface_overlay.l > t.bg.l && t.surface.l < t.bg.l);
        }
    }

    fn themed(appearance: Appearance, accent: (AccentColor, u8), tint: (Tint, u8)) -> Theme {
        Theme::new(appearance, accent, Surface::Frosted, tint)
    }

    #[test]
    fn tints_are_distinct_in_both_appearances() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let bgs: Vec<Hsla> = Tint::ALL
                .iter()
                .map(|&tint| {
                    themed(
                        appearance,
                        (AccentColor::Zeron, 100),
                        (tint, Theme::TINT_SATURATION),
                    )
                    .bg
                })
                .collect();
            for (i, a) in bgs.iter().enumerate() {
                for b in &bgs[i + 1..] {
                    assert_ne!(a, b, "{appearance:?} tints are distinct");
                }
            }
        }
        assert!(Theme::light().bg.s > 0.0, "paper is not grey");
    }

    #[test]
    fn unsaturated_tint_is_the_neutral_dark_and_saturated_red_is_red() {
        let dark = |s| themed(Appearance::Dark, (AccentColor::Zeron, 100), (Tint::Red, s));
        let grey_dark = dark(0);
        assert_eq!((grey_dark.bg, grey_dark.surface), (grey(6), grey(13)));
        let red = dark(70);
        let (l, c, h) = rgb_to_oklch(hsla_to_rgb24(red.surface));
        assert!(c > 0.02 && !(40.0..=340.0).contains(&h), "{l} {c} {h}");
        // Still a deep plane: the dark planes keep their lightness ladder.
        assert!(red.bg.l < red.surface.l && red.surface.l < red.surface_overlay.l);
        // More saturation, more colour, in both appearances.
        for appearance in [Appearance::Dark, Appearance::Light] {
            let chroma = |s| {
                let t = themed(appearance, (AccentColor::Zeron, 100), (Tint::Red, s));
                rgb_to_oklch(hsla_to_rgb24(t.surface)).1
            };
            assert!(chroma(0) < chroma(35) && chroma(35) < chroma(100));
        }
    }

    #[test]
    fn custom_tint_follows_the_picked_hue() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let t = themed(
                appearance,
                (AccentColor::Zeron, 100),
                (Tint::Custom(0x2060ff), Theme::TINT_SATURATION),
            );
            let (_, c, h) = rgb_to_oklch(hsla_to_rgb24(t.surface));
            assert!(
                c > 0.005 && (240.0..=280.0).contains(&h),
                "{appearance:?} {c} {h}"
            );
        }
    }

    #[test]
    fn custom_accent_keeps_its_hue() {
        for pick in [0xff0000, 0x00b050, 0x2060ff, 0xc040ff, 0xf5d000] {
            let (_, _, want) = rgb_to_oklch(pick);
            for appearance in [Appearance::Dark, Appearance::Light] {
                let tones = AccentColor::Custom(pick).tones(appearance, 100);
                for tone in [tones.text, tones.fill] {
                    let (_, _, h) = rgb_to_oklch(hsla_to_rgb24(tone));
                    let d = (h - want).abs();
                    assert!(
                        d.min(360.0 - d) < 12.0,
                        "{pick:06x} {appearance:?} {h} vs {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn custom_accent_is_the_colour_picked() {
        // The brightest red stays the brightest red: the fill in both appearances, and the
        // text in dark mode where it already reads.
        let near = |a: u32, b: u32| {
            [16, 8, 0]
                .iter()
                .all(|s| ((a >> s & 0xff) as i32 - (b >> s & 0xff) as i32).abs() <= 3)
        };
        for pick in [0xff0000, 0xd01020, 0x2060ff, 0x806070] {
            let s = AccentColor::saturation_of(pick);
            for appearance in [Appearance::Dark, Appearance::Light] {
                let fill = hsla_to_rgb24(AccentColor::Custom(pick).tones(appearance, s).fill);
                assert!(near(fill, pick), "{pick:06x} {appearance:?} -> {fill:06x}");
            }
        }
        let text = hsla_to_rgb24(
            AccentColor::Custom(0xff0000)
                .tones(Appearance::Dark, 100)
                .text,
        );
        assert!(near(text, 0xff0000), "{text:06x}");
    }

    #[test]
    fn hex_and_oklch_round_trip() {
        assert_eq!(parse_hex("#3A0A10"), Some(0x3a0a10));
        assert_eq!(parse_hex("f00"), Some(0xff0000));
        assert_eq!(parse_hex(" #abcdef "), Some(0xabcdef));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("zzzzzz"), None);
        assert_eq!(format_hex(0x0a0b0c), "#0a0b0c");
        for rgb in PICKS {
            let (l, c, h) = rgb_to_oklch(rgb);
            assert_eq!(hsla_to_rgb24(oklch(l, c, h)), rgb, "{rgb:06x}");
            assert_eq!(hsla_to_rgb24(rgb24(rgb)), rgb);
        }
    }

    #[test]
    fn accent_saturation_runs_from_grey_to_full() {
        for accent in AccentColor::ALL {
            for appearance in [Appearance::Dark, Appearance::Light] {
                let chroma = |s| {
                    let tones = accent.tones(appearance, s);
                    rgb_to_oklch(hsla_to_rgb24(tones.fill)).1
                };
                assert!(chroma(0) < 0.01, "{accent:?} {appearance:?} grey");
                assert!(chroma(50) < chroma(100), "{accent:?} {appearance:?}");
                assert!(chroma(100) > 0.08, "{accent:?} {appearance:?} vivid");
            }
        }
    }

    #[test]
    fn accent_presets_keep_their_hue_across_appearances() {
        for accent in AccentColor::ALL {
            let dark = accent.tones(Appearance::Dark, 100);
            let light = accent.tones(Appearance::Light, 100);
            assert_eq!(light.text, light.fill, "light uses one tone");
            let dh = (dark.text.h - light.text.h).abs();
            let dh = dh.min(1.0 - dh);
            assert!(dh < 0.06, "{accent:?} hue drift {dh}");
        }
        let hues: Vec<f32> = AccentColor::ALL
            .iter()
            .map(|a| a.pair(Appearance::Dark, 100).0.h)
            .collect();
        for (i, a) in hues.iter().enumerate() {
            for b in &hues[i + 1..] {
                assert!((a - b).abs() > 0.02, "presets are distinct");
            }
        }
    }

    #[test]
    fn helpers_flip_tone_with_the_installed_appearance() {
        let _guard = lock_appearance();
        set_current_appearance(Appearance::Light);
        assert_eq!(ink(0.06), hsla(0.0, 0.0, 0.0, 0.06));
        assert!((hairline(0.08).a - 0.108).abs() < 1e-6);
        assert_eq!(hairline(0.9).a, 0.5, "hairlines cap at 0.5");
        assert!(wash(0.08).l < 0.5);
        assert!(scrim(0.60).a < 0.60);
        set_current_appearance(Appearance::Dark);
        assert_eq!(ink(0.06), hsla(0.0, 0.0, 1.0, 0.06));
        assert_eq!(hairline(0.08), hsla(0.0, 0.0, 1.0, 0.08));
        assert_eq!(scrim(0.35).a, 0.35);
    }

    #[test]
    fn opaque_surface_disables_glass_and_frost() {
        let t = Theme::new(
            Appearance::Dark,
            (AccentColor::Zeron, 100),
            Surface::Opaque,
            (Tint::Amber, Theme::TINT_SATURATION),
        );
        assert_eq!(t.glass().a, 1.0);
        assert!(!t.is_frost());
        assert_eq!(t.float_bg(), t.surface_overlay);
        assert_eq!(t.panel(), t.bg);
        assert!(!t.is_panel_translucent());
        assert!(Theme::dark().is_frost());
    }

    /// `top` painted over `under` (sRGB, both treated as grey-agnostic RGB).
    fn over(top: Hsla, under: Hsla) -> Hsla {
        let (t, u) = (gpui::Rgba::from(top), gpui::Rgba::from(under));
        let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
        gpui::Rgba {
            r: mix(t.r, u.r),
            g: mix(t.g, u.g),
            b: mix(t.b, u.b),
            a: 1.0,
        }
        .into()
    }

    #[test]
    fn frosted_panel_stays_legible_over_any_backdrop() {
        // The card composites over the shell glass over the blurred desktop. Uses the
        // Windows/macOS alphas so the check also means something on Linux.
        let black = hsla(0.0, 0.0, 0.0, 1.0);
        // Contrast against black orders colours by luminance.
        let lum = |c: Hsla| contrast(c, black);
        for t in all_themes(Surface::Frosted) {
            for desktop in [black, hsla(0.0, 0.0, 1.0, 1.0)] {
                let shell = over(t.surface.opacity(t.blurred_glass_alpha()), desktop);
                let card = over(t.bg.opacity(t.blurred_panel_alpha()), shell);
                let id = format!("{} over {}", id(&t), desktop.l);
                assert!(contrast(t.text, card) >= 7.0, "{id} text");
                assert!(contrast(t.text_muted, card) >= 4.5, "{id} muted");
                // A picked accent is kept as picked wherever it reads on the opaque planes,
                // so it gets a little less room over a pure white desktop.
                let accent_min = match t.accent_color {
                    AccentColor::Custom(_) => 2.75,
                    _ => 3.0,
                };
                let c = contrast(t.accent, card);
                assert!(c >= accent_min, "{id} accent {c}");
                // The card still reads as the content panel against the sidebar.
                match t.appearance {
                    Appearance::Dark => assert!(lum(card) <= lum(shell), "{id} darker"),
                    Appearance::Light => assert!(lum(card) >= lum(shell), "{id} whiter"),
                }
            }
        }
    }

    #[test]
    fn os_appearance_maps_to_palette() {
        assert_eq!(
            Appearance::from_window(WindowAppearance::VibrantLight),
            Appearance::Light
        );
        assert_eq!(
            Appearance::from_window(WindowAppearance::Dark),
            Appearance::Dark
        );
    }
}
