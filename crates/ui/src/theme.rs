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
    pub const SPACE_XS: f32 = 4.0;
    pub const SPACE_SM: f32 = 8.0;
    pub const SPACE_MD: f32 = 12.0;
    pub const SPACE_LG: f32 = 16.0;
    /// Sidebar width when expanded.
    pub const SIDEBAR_WIDTH: f32 = 236.0;
    /// Default and minimum window size.
    pub const WINDOW_SIZE: (f32, f32) = (1320.0, 880.0);
    pub const WINDOW_MIN_SIZE: (f32, f32) = (900.0, 600.0);
    /// Backdrop-blur sigma shared by floating cards.
    pub const MENU_BLUR: f32 = 16.0;
    /// Text sizes at the default base size of 16 (see `typography::ui_size`).
    pub const TEXT_BODY: f32 = 13.0;
    pub const TEXT_SMALL: f32 = 12.0;
    pub const TEXT_TINY: f32 = 10.5;
    pub const TEXT_FIELD: f32 = 14.0;
    pub const TEXT_TITLE: f32 = 15.0;
    pub const TEXT_PAGE_TITLE: f32 = 20.0;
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

/// Accent presets (UI-17). One hue identity across both appearances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum AccentColor {
    /// Zeron's indigo.
    #[default]
    Zeron,
    Orange,
    Amber,
    Green,
    Cyan,
    Blue,
    Pink,
}

impl AccentColor {
    pub const ALL: [Self; 7] = [
        Self::Zeron,
        Self::Orange,
        Self::Amber,
        Self::Green,
        Self::Cyan,
        Self::Blue,
        Self::Pink,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zeron => "Indigo",
            Self::Orange => "Orange",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Cyan => "Cyan",
            Self::Blue => "Blue",
            Self::Pink => "Pink",
        }
    }

    /// (primary, strong) accent pair, authored per appearance in oklch. Light uses the
    /// 600-level sibling for both so accent text keeps its contrast on white.
    pub fn pair(self, appearance: Appearance) -> (Hsla, Hsla) {
        let (dark, strong, light) = match self {
            Self::Zeron => (
                (0.673, 0.182, 276.935),
                (0.585, 0.233, 277.117),
                (0.511, 0.262, 276.966),
            ),
            Self::Orange => ((0.75, 0.18, 55.0), (0.54, 0.19, 55.0), (0.50, 0.19, 55.0)),
            Self::Amber => ((0.80, 0.17, 84.0), (0.52, 0.14, 84.0), (0.48, 0.14, 84.0)),
            Self::Green => (
                (0.75, 0.17, 150.0),
                (0.50, 0.15, 150.0),
                (0.46, 0.14, 150.0),
            ),
            Self::Cyan => (
                (0.76, 0.13, 205.0),
                (0.49, 0.12, 205.0),
                (0.45, 0.11, 205.0),
            ),
            Self::Blue => (
                (0.70, 0.17, 255.0),
                (0.50, 0.20, 255.0),
                (0.47, 0.21, 255.0),
            ),
            Self::Pink => (
                (0.72, 0.18, 350.0),
                (0.51, 0.20, 350.0),
                (0.48, 0.20, 350.0),
            ),
        };
        let c = |(l, c, h): (f32, f32, f32)| oklch(l, c, h);
        match appearance {
            Appearance::Dark => (c(dark), c(strong)),
            Appearance::Light => (c(light), c(light)),
        }
    }
}

/// Frosted glass or opaque surfaces (UI-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Surface {
    #[default]
    Frosted,
    Opaque,
}

/// The colour tokens. Installed with [`Theme::install`], read anywhere with
/// [`Theme::of`].
#[derive(Clone, Debug)]
pub struct Theme {
    pub appearance: Appearance,
    pub accent_color: AccentColor,
    pub surface_style: Surface,
    /// Main panel (the content card).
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
    pub accent: Hsla,
    pub accent_strong: Hsla,
    pub accent_wash: Hsla,
    pub selection: Hsla,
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
    /// Window translucency over the blurred backdrop: Windows/macOS 0.80 (glass),
    /// Linux opaque because compositor blur is not guaranteed.
    pub const GLASS_ALPHA: f32 = if cfg!(any(target_os = "macos", target_os = "windows")) {
        0.80
    } else {
        1.0
    };

    /// Zeron Dark with the default indigo accent and frost.
    pub fn dark() -> Self {
        Self::new(Appearance::Dark, AccentColor::Zeron, Surface::Frosted)
    }

    /// Zeron Light with the default indigo accent and frost.
    pub fn light() -> Self {
        Self::new(Appearance::Light, AccentColor::Zeron, Surface::Frosted)
    }

    /// Build the palette for an appearance, accent and surface preference.
    pub fn new(appearance: Appearance, accent_color: AccentColor, surface_style: Surface) -> Self {
        let (accent, accent_strong) = accent_color.pair(appearance);
        match appearance {
            Appearance::Dark => Self {
                appearance,
                accent_color,
                surface_style,
                bg: grey(6),
                surface: grey(13),
                surface_raised: neutral(0.235),
                surface_raised_hover: neutral(0.29),
                surface_card: grey(14),
                surface_dialog: grey(16),
                surface_overlay: grey(22),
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
                on_accent: neutral(0.985),
                caret: accent,
                danger: oklch(0.704, 0.191, 22.216),
                danger_muted: oklch(0.808, 0.114, 19.571),
                danger_strong: oklch(0.58, 0.16, 25.0),
                warning: oklch(0.828, 0.189, 84.429),
                warning_muted: oklch(0.924, 0.12, 95.746),
                success: oklch(0.765, 0.177, 163.223),
                success_muted: oklch(0.845, 0.143, 164.978),
            },
            Appearance::Light => Self {
                appearance,
                accent_color,
                surface_style,
                // Light is designed, not inverted: the content card is white and the
                // shell recedes by getting greyer.
                bg: grey(0xff),
                surface: neutral(0.968),
                surface_raised: neutral(0.940),
                surface_raised_hover: neutral(0.900),
                surface_card: grey(0xff),
                surface_dialog: grey(0xff),
                surface_overlay: grey(0xff),
                element_hover: hsla(0.0, 0.0, 0.10, 0.06),
                element_active: hsla(0.0, 0.0, 0.10, 0.10),
                border: hsla(0.0, 0.0, 0.0, 0.10),
                border_strong: hsla(0.0, 0.0, 0.0, 0.17),
                input_bg: grey(0xff),
                band: band_for(appearance),
                text: neutral(0.25),
                text_muted: neutral(0.439),
                text_faint: neutral(0.535),
                text_dim: neutral(0.50),
                solid: neutral(0.205),
                on_solid: neutral(0.985),
                thumb: grey(0xff),
                accent,
                accent_strong,
                accent_wash: accent.opacity(0.10),
                selection: accent.opacity(0.24),
                on_accent: neutral(0.985),
                caret: accent,
                danger: oklch(0.577, 0.245, 27.325),
                danger_muted: oklch(0.505, 0.213, 27.518),
                danger_strong: oklch(0.51, 0.20, 25.0),
                warning: oklch(0.555, 0.163, 48.998),
                warning_muted: oklch(0.473, 0.137, 46.201),
                success: oklch(0.596, 0.145, 163.225),
                success_muted: oklch(0.508, 0.118, 165.612),
            },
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
            Surface::Frosted => self.surface.opacity(Self::GLASS_ALPHA),
        }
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
            (true, Appearance::Dark) => self.bg.opacity(0.55),
            // Light frost keeps more coverage so menu text stays legible over posters.
            (true, Appearance::Light) => self.surface_overlay.opacity(0.72),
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

/// Björn Ottosson's OKLab to sRGB (the matrices CSS Color 4 uses), gamut-clamped.
fn oklch_to_srgb(l: f32, c: f32, h_deg: f32) -> [f32; 3] {
    let h = h_deg.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    [gamma_encode(r), gamma_encode(g), gamma_encode(b)]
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

    #[test]
    fn text_is_legible_in_both_appearances() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            for accent in AccentColor::ALL {
                let t = Theme::new(appearance, accent, Surface::Frosted);
                assert!(contrast(t.text, t.bg) >= 12.0, "{appearance:?} text");
                assert!(contrast(t.text_muted, t.bg) >= 4.5, "{appearance:?} muted");
                assert!(contrast(t.text, t.surface) >= 7.0, "{appearance:?} shell");
                assert!(contrast(t.on_solid, t.solid) >= 7.0, "{appearance:?} solid");
                // Accent text (links, checks) stays readable on the page.
                assert!(
                    contrast(t.accent, t.bg) >= 3.0,
                    "{appearance:?} {accent:?} accent {}",
                    contrast(t.accent, t.bg)
                );
            }
        }
    }

    #[test]
    fn focus_ring_meets_non_text_contrast() {
        // WCAG 1.4.11: a focus indicator needs 3:1 against what it sits on.
        for appearance in [Appearance::Dark, Appearance::Light] {
            for accent in AccentColor::ALL {
                let t = Theme::new(appearance, accent, Surface::Opaque);
                assert!(
                    contrast(t.focus_ring(), t.bg) >= 3.0,
                    "{appearance:?} {accent:?}"
                );
            }
        }
    }

    #[test]
    fn light_is_designed_not_inverted() {
        let (d, l) = (Theme::dark(), Theme::light());
        assert!(d.bg.l < d.surface.l, "dark: content darker than shell");
        assert!(l.bg.l > l.surface.l, "light: content whiter than shell");
        // Light accents move down the scale.
        assert!(l.accent.l < d.accent.l);
    }

    #[test]
    fn accent_presets_keep_their_hue_across_appearances() {
        for accent in AccentColor::ALL {
            let (dark, _) = accent.pair(Appearance::Dark);
            let (light, strong) = accent.pair(Appearance::Light);
            assert_eq!(light, strong, "light uses one tone");
            let dh = (dark.h - light.h).abs().min(1.0 - (dark.h - light.h).abs());
            assert!(dh < 0.06, "{accent:?} hue drift {dh}");
        }
        let hues: Vec<f32> = AccentColor::ALL
            .iter()
            .map(|a| a.pair(Appearance::Dark).0.h)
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
        let t = Theme::new(Appearance::Dark, AccentColor::Zeron, Surface::Opaque);
        assert_eq!(t.glass().a, 1.0);
        assert!(!t.is_frost());
        assert_eq!(t.float_bg(), t.surface_overlay);
        assert!(Theme::dark().is_frost());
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
