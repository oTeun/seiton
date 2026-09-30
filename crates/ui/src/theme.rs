//! Zeron Dark design tokens as a gpui [`Global`].
//!
//! Numbers drive layout, colours are paint: sizes live in [`layout`], colours on
//! [`Theme`]. Alphas quoted at call sites (`ink(0.06)`, `hairline(0.08)`) are the
//! dark-mode values from Zeron; Seiton is dark-first so there is no light
//! derivation. See `docs/recon/zeron_design.md` section 2.

use gpui::{App, Global, Hsla, WindowBackgroundAppearance, hsla};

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
    /// Text sizes.
    pub const TEXT_BODY: f32 = 13.0;
    pub const TEXT_SMALL: f32 = 12.0;
    pub const TEXT_TINY: f32 = 10.5;
    pub const TEXT_FIELD: f32 = 14.0;
    pub const TEXT_TITLE: f32 = 15.0;
    pub const TEXT_PAGE_TITLE: f32 = 20.0;
}

/// The colour tokens. Installed once with [`Theme::install`], read anywhere with
/// [`Theme::of`].
#[derive(Clone, Debug)]
pub struct Theme {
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
    pub accent: Hsla,
    pub accent_strong: Hsla,
    pub accent_wash: Hsla,
    pub selection: Hsla,
    pub on_accent: Hsla,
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

impl Theme {
    /// Window translucency over the blurred backdrop: Windows/macOS 0.80 (glass),
    /// Linux opaque because compositor blur is not guaranteed.
    pub const GLASS_ALPHA: f32 = if cfg!(any(target_os = "macos", target_os = "windows")) {
        0.80
    } else {
        1.0
    };

    /// Zeron Dark with the default indigo accent.
    pub fn dark() -> Self {
        let accent = oklch(0.673, 0.182, 276.935);
        let accent_strong = oklch(0.585, 0.233, 277.117);
        Self {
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
            band: band(),
            text: neutral(0.922),
            text_muted: neutral(0.708),
            text_faint: neutral(0.556),
            text_dim: grey(0x98),
            solid: neutral(0.922),
            on_solid: grey(14),
            accent,
            accent_strong,
            accent_wash: accent_strong.opacity(0.45),
            selection: accent.opacity(0.35),
            on_accent: neutral(0.985),
            danger: oklch(0.704, 0.191, 22.216),
            danger_muted: oklch(0.808, 0.114, 19.571),
            danger_strong: oklch(0.58, 0.16, 25.0),
            warning: oklch(0.828, 0.189, 84.429),
            warning_muted: oklch(0.924, 0.12, 95.746),
            success: oklch(0.765, 0.177, 163.223),
            success_muted: oklch(0.845, 0.143, 164.978),
        }
    }

    /// Install (or replace) the theme global and sync gpui-base's scrollbar
    /// colours to it.
    pub fn install(self, cx: &mut App) {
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
    }

    /// Read the theme global.
    pub fn of(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// The shell tint painted over the (blurred) window background.
    pub fn glass(&self) -> Hsla {
        self.surface.opacity(Self::GLASS_ALPHA)
    }

    /// Whether floating cards paint a backdrop blur (scene level, so it works
    /// on every platform including opaque-window Linux).
    pub fn is_frost(&self) -> bool {
        true
    }

    /// The window background gpui should request from the platform.
    pub fn window_background(&self) -> WindowBackgroundAppearance {
        if cfg!(target_os = "linux") {
            // Transparent so the client-side rounded corners show through.
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Blurred
        }
    }

    /// Fill of a floating card (popover, menu, dialog, tooltip).
    pub fn float_bg(&self) -> Hsla {
        if self.is_frost() {
            self.bg.opacity(0.55)
        } else {
            self.surface_overlay
        }
    }

    /// Background of the selected/active row: `wash(0.11)`.
    pub fn selected_bg(&self) -> Hsla {
        wash(0.11)
    }

    /// Soft-white translucent fill; see [`ink`].
    pub fn ink(&self, alpha: f32) -> Hsla {
        ink(alpha)
    }

    /// Hairline for borders and dividers; see [`hairline`].
    pub fn hairline(&self, alpha: f32) -> Hsla {
        hairline(alpha)
    }

    /// Interactive-state wash; see [`wash`].
    pub fn wash(&self, alpha: f32) -> Hsla {
        wash(alpha)
    }
}

/// Translucent fill ink (white on dark) for chip plates and control fills.
pub fn ink(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 1.0, alpha)
}

/// Translucent ink for 1px borders, dividers and rings.
pub fn hairline(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 1.0, alpha)
}

/// Softened ink for hover/selection plates: stops short of pure white so they
/// read as tinted glass. Hover fades rest on `wash(0.0)`.
pub fn wash(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 0.92, alpha)
}

/// Recessed strip tone (translucent black).
pub fn band() -> Hsla {
    hsla(0.0, 0.0, 0.0, 0.16)
}

/// Modal backdrop.
pub fn scrim(alpha: f32) -> Hsla {
    hsla(0.0, 0.0, 0.0, alpha)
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
        // Hue ~ 239 deg (indigo-400 is #818cf8 -> ~229 deg).
        assert!(c.h > 0.6 && c.h < 0.7, "hue {}", c.h);
        assert!(c.s > 0.7);
    }
}
