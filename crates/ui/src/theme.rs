//! Zeron design tokens (dark and light) as a gpui [`Global`] (UI-03).
//!
//! Numbers drive layout, colours are paint: sizes live in [`layout`], colours on
//! [`Theme`]. Alphas quoted at call sites (`ink(0.06)`, `hairline(0.08)`) are the
//! dark-mode values from Zeron; light derives from them like Zeron does: fills keep
//! their alpha with the tone flipped to black ([`INK_FILL_SCALE`]), hairlines scale up
//! so a 1 px edge survives a bright surround ([`INK_HAIRLINE_SCALE`]). The free paint
//! helpers ([`ink`], [`hairline`], [`wash`], [`scrim`], [`band`]) have no `cx`, so the
//! installed appearance is mirrored in an atomic that [`Theme::install`] writes.
//! Values follow Zeron's `crates/ui` theme.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use gpui::{App, BoxShadow, Global, Hsla, WindowBackgroundAppearance, hsla, px};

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
    /// Widest the settings column grows, so a toggle stays near its label; narrower windows
    /// use their full width (#3).
    pub const CONTENT_MAX_W: f32 = 680.0;
    /// Buttons, inputs, nav rows, icon buttons: every control shares one corner.
    pub const CONTROL_RADIUS: f32 = 8.0;
    /// Height of every control that can sit in a row with another (#348): buttons, selects,
    /// text and search fields, segmented controls and toolbar icon buttons. In px at the
    /// default 16 px base; apply it with `ui_size` so it grows with the UI text size.
    pub const CONTROL_H: f32 = 32.0;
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
    /// Between XS and SM.
    pub const SPACE_XS_SM: f32 = 6.0;
    pub const SPACE_SM: f32 = 8.0;
    /// Between SM and MD.
    pub const SPACE_SM_MD: f32 = 10.0;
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
    /// The number on a large picture.
    pub const TEXT_NUMBER: f32 = 16.0;
    pub const TEXT_SECTION: f32 = 17.0;
    pub const TEXT_PAGE_TITLE: f32 = 22.0;
    /// Hero titles over art and big figures: the one size above the page title.
    pub const TEXT_DISPLAY: f32 = 28.0;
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

/// Which way a palette runs (UI-16), read off its background since #161: Dark is a
/// background that takes light text, Light one that takes dark text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    /// Dark when white text reads better on `background` than black.
    pub fn of_background(background: Hsla) -> Self {
        let (white, black) = (hsla(0.0, 0.0, 1.0, 1.0), hsla(0.0, 0.0, 0.0, 1.0));
        if contrast(white, background) >= contrast(black, background) {
            Self::Dark
        } else {
            Self::Light
        }
    }

    pub fn is_dark(self) -> bool {
        self == Self::Dark
    }
}

/// A starting point in Settings > Appearance > Theme: a background and an accent. Picking
/// one just sets both colours; they can be changed freely afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePreset {
    pub name: &'static str,
    /// `0xRRGGBB`.
    pub background: u32,
    pub accent: u32,
}

impl ThemePreset {
    pub const fn new(name: &'static str, background: u32, accent: u32) -> Self {
        Self {
            name,
            background,
            accent,
        }
    }

    /// Near-black indigo with a violet accent.
    pub const DEFAULT: Self = Self::new("Midnight", 0x000005, 0x9600c1);

    pub const ALL: [Self; 8] = [
        Self::DEFAULT,
        // The neutral dark theme from before #161, exactly.
        Self::new("Graphite", 0x060606, 0x5c57fb),
        Self::new("Crimson", 0x160409, 0xf42a52),
        Self::new("Forest", 0x02100b, 0x1dd68a),
        Self::new("Ember", 0x140a04, 0xf29f24),
        // The light theme from before #161.
        Self::new("Paper", 0xebe5dc, 0x5c57fb),
        Self::new("Sky", 0xdcecf8, 0x1278eb),
        Self::new("Rose", 0xf7e3e8, 0xd6368c),
    ];

    pub fn theme(self, surface: Surface) -> Theme {
        Theme::new(self.background, self.accent, surface)
    }
}

/// An oklch triple (L 0..1, C, H degrees).
type Lch = (f32, f32, f32);

/// `tone` at lightness `from`, or the first one `step`ping away from it (0.01 at a time)
/// where `ok` holds; the last one tried when none does.
fn settle(tone: &dyn Fn(f32) -> Hsla, from: f32, step: f32, ok: impl Fn(Hsla) -> bool) -> Hsla {
    let mut last = tone(from);
    for i in 0..=100 {
        let l = from + step * i as f32;
        last = tone(l.clamp(0.0, 1.0));
        if ok(last) || !(0.0..=1.0).contains(&l) {
            break;
        }
    }
    last
}

/// How saturated `rgb` is: its chroma as a share (0-100) of the most its hue holds at its
/// lightness inside the sRGB gamut.
pub fn saturation_of(rgb: u32) -> u8 {
    let (l, c, h) = rgb_to_oklch(rgb);
    let max = max_chroma(l, h);
    if max <= 0.0 {
        return 0;
    }
    (c / max * 100.0).round().clamp(0.0, 100.0) as u8
}

/// The colour with `rgb`'s lightness and hue at `saturation` (0-100, see [`saturation_of`]).
pub fn with_saturation(rgb: u32, hue: f32, saturation: u8) -> u32 {
    let (l, _, _) = rgb_to_oklch(rgb);
    let s = f32::from(saturation.min(100)) / 100.0;
    hsla_to_rgb24(oklch(l, s * max_chroma(l, hue), hue))
}

/// The colour a picker's hue (degrees), saturation (0-100, see [`saturation_of`]) and
/// brightness (oklch lightness, 0-100) give.
pub fn hsb_to_rgb(hue: f32, saturation: f32, brightness: f32) -> u32 {
    let l = (brightness / 100.0).clamp(0.0, 1.0);
    let s = (saturation / 100.0).clamp(0.0, 1.0);
    match l {
        0.0 => 0x000000,
        1.0 => 0xffffff,
        _ => hsla_to_rgb24(oklch(l, s * max_chroma(l, hue), hue)),
    }
}

/// `rgb` as (hue, saturation, brightness), the inverse of [`hsb_to_rgb`]. Black has no hue
/// or saturation and a grey no hue; both come back as 0.
pub fn rgb_to_hsb(rgb: u32) -> (f32, f32, f32) {
    let (l, c, h) = rgb_to_oklch(rgb);
    let max = max_chroma(l, h);
    let s = if max <= 1e-4 || c < 1e-3 {
        0.0
    } else {
        (c / max * 100.0).clamp(0.0, 100.0)
    };
    (
        if s == 0.0 { 0.0 } else { h },
        s,
        (l * 100.0).clamp(0.0, 100.0),
    )
}

/// A colour family at a fixed hue whose tones keep a share `s` of the most chroma each
/// lightness holds, so moving a tone lighter or darker never washes it out.
#[derive(Clone, Copy)]
struct Family {
    h: f32,
    s: f32,
}

impl Family {
    fn of(rgb: u32) -> (Self, f32) {
        let (l, _, h) = rgb_to_oklch(rgb);
        let s = f32::from(saturation_of(rgb)) / 100.0;
        (Self { h, s }, l)
    }

    fn tone(self, l: f32) -> Hsla {
        oklch(l, self.s * max_chroma(l, self.h), self.h)
    }
}

/// A fixed-hue colour (status colours) at chroma `c`, kept inside the gamut.
fn hued(c: f32, h: f32) -> impl Fn(f32) -> Hsla {
    move |l: f32| oklch(l, c.min(max_chroma(l, h)), h)
}

/// The derived accent: `text` (links, icons, rings, the active row) keeps 4.5:1 on the
/// page and the shell, `fill` (chips, toggles, bars) is the pick with white or dark text on
/// it, moved only as far as that text needs.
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

/// The colour tokens. Installed with [`Theme::install`], read anywhere with
/// [`Theme::of`].
#[derive(Clone, Debug)]
pub struct Theme {
    /// Read off `background`.
    pub appearance: Appearance,
    /// The picked background (`0xRRGGBB`), exactly [`Theme::bg`].
    pub background: u32,
    /// The picked accent (`0xRRGGBB`); see [`Theme::new`] for what is derived from it.
    pub accent_pick: u32,
    pub surface_style: Surface,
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
    /// The near-white that dark-mode hairlines and washes are drawn in, nudged toward the
    /// background's hue (pure white on a neutral background).
    pub line_ink: Hsla,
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
    /// The background at banner-scrim depth (see [`Theme::banner_scrim`]).
    pub deep: Hsla,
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

/// Process-wide mirror of the installed [`Theme::line_ink`] (hue, saturation, lightness as
/// `f32` bits), for the context-free helpers. Starts as pure white.
static LINE_INK: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0x3f80_0000), // 1.0
];

fn current_line_ink() -> Hsla {
    let [h, s, l] = LINE_INK
        .each_ref()
        .map(|v| f32::from_bits(v.load(Ordering::Relaxed)));
    hsla(h, s, l, 1.0)
}

fn set_current_line_ink(c: Hsla) {
    for (slot, v) in LINE_INK.iter().zip([c.h, c.s, c.l]) {
        slot.store(v.to_bits(), Ordering::Relaxed);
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

    /// The default theme ([`ThemePreset::DEFAULT`]) with frost.
    pub fn dark() -> Self {
        ThemePreset::DEFAULT.theme(Surface::Frosted)
    }

    /// The Paper preset with frost.
    pub fn light() -> Self {
        ThemePreset::ALL[5].theme(Surface::Frosted)
    }

    /// Build the whole palette from two picked colours (#161):
    ///
    /// - `background` is the content panel, exactly. The other planes step a fixed amount of
    ///   oklch lightness away from it, which is perceptual (close to logarithmic in light),
    ///   so the steps look alike on any background. On a dark background the shell, cards
    ///   and popovers get lighter; on a light one the shell recedes darker and floating
    ///   cards lift lighter. They keep the background's hue and saturation.
    /// - Text is near-white on a dark background and near-black on a light one (whichever
    ///   reads better), each level pushed further out until it meets its contrast.
    /// - `accent`: its hue and saturation (share of the gamut) are kept in every tone, so it
    ///   never washes out; only the lightness moves, and only as far as contrast needs.
    pub fn new(background: u32, accent: u32, surface_style: Surface) -> Self {
        let bg = rgb24(background);
        let appearance = Appearance::of_background(bg);
        let dark = appearance.is_dark();
        let (lb, cb, hb) = rgb_to_oklch(background);
        // A plane `dl` lighter than the background with `cs` times its chroma.
        let plane = |dl: f32, cs: f32| {
            let l = (lb + dl).clamp(0.0, 1.0);
            oklch(l, (cb * cs).min(max_chroma(l, hb)), hb)
        };
        // Floating planes lift lighter, or darker where a near-white background has no room.
        let lift = |dl: f32| {
            if lb + dl <= 0.985 {
                plane(dl, 1.0)
            } else {
                plane(-dl, 1.0)
            }
        };
        let (surface, surface_raised, surface_raised_hover) = if dark {
            (plane(0.037, 1.0), plane(0.113, 1.0), plane(0.168, 1.0))
        } else {
            (plane(-0.055, 1.25), plane(-0.08, 1.25), plane(-0.11, 1.25))
        };
        let (surface_card, surface_dialog, surface_overlay, input_bg) = if dark {
            (
                lift(0.042),
                lift(0.051),
                lift(0.078),
                hsla(0.0, 0.0, 1.0, 0.03),
            )
        } else {
            (bg, lift(0.02), lift(0.02), lift(0.02))
        };
        // Text runs away from the background: up on dark, down on light.
        let out = if dark { 0.01 } else { -0.01 };
        let ink = |l: f32| {
            let c = if dark { 0.0 } else { (cb * 0.8).min(0.025) };
            oklch(l, c.min(max_chroma(l, hb)), hb)
        };
        // A level reads against the page and the shell, which can be either side of it.
        let reads = |min: f32| move |c: Hsla| contrast(c, bg).min(contrast(c, surface)) >= min;
        let level = |dark_l: f32, light_l: f32, min: f32| {
            settle(&ink, if dark { dark_l } else { light_l }, out, reads(min))
        };
        // The secondary levels lean slightly toward the background's hue on dark too.
        let tinted = |l: f32| {
            let c = if dark {
                (cb * 0.45).min(0.015)
            } else {
                (cb * 0.8).min(0.025)
            };
            oklch(l, c.min(max_chroma(l, hb)), hb)
        };
        let tinted_level = |dark_l: f32, light_l: f32, min: f32| {
            settle(
                &tinted,
                if dark { dark_l } else { light_l },
                out,
                reads(min),
            )
        };
        let text = level(0.922, 0.25, 12.0);
        let text_muted = tinted_level(0.725, 0.41, 5.5);
        let text_faint = tinted_level(0.556, 0.50, 4.5);
        let text_dim = tinted_level(0.67, 0.48, 4.8);
        // Dark hairlines and washes: a near-white with a trace of the background's hue.
        let line_ink = if dark {
            let c = (cb * 0.6).min(0.02);
            oklch(0.97, c.min(max_chroma(0.97, hb)), hb)
        } else {
            hsla(0.0, 0.0, 0.0, 1.0)
        };
        let line = |a: f32| line_ink.opacity(a);
        let (solid, on_solid, thumb) = if dark {
            (text, grey(14), text)
        } else {
            (text, plane(0.97 - lb, 1.0), plane(0.985 - lb, 1.0))
        };

        let (family, la) = Family::of(accent);
        let tone = |l: f32| family.tone(l);
        // Accent text on a dark page starts no darker than the built-in accents' text, so it
        // also holds up where frosted glass lets a white desktop lighten the page.
        let text_from = if dark { la.max(0.67) } else { la };
        let accent_text = settle(&tone, text_from, out, reads(4.6));
        let (white, dark_ink) = (neutral(0.985), neutral(0.18));
        let picked = tone(la);
        let on_accent = if contrast(white, picked) >= contrast(dark_ink, picked) {
            white
        } else {
            dark_ink
        };
        let away = if on_accent == white { -0.01 } else { 0.01 };
        let accent_strong = settle(&tone, la, away, |c| contrast(c, on_accent) >= 4.6);

        // Status colours: authored per direction, then moved until they read like text.
        let status = |c: f32, h: f32, dark_l: f32, light_l: f32| {
            settle(
                &hued(c, h),
                if dark { dark_l } else { light_l },
                out,
                reads(4.6),
            )
        };
        let (danger, danger_muted, warning, warning_muted, success, success_muted) = if dark {
            (
                status(0.191, 22.2, 0.704, 0.0),
                status(0.114, 19.6, 0.808, 0.0),
                status(0.189, 84.4, 0.828, 0.0),
                status(0.12, 95.7, 0.924, 0.0),
                status(0.177, 163.2, 0.765, 0.0),
                status(0.143, 165.0, 0.845, 0.0),
            )
        } else {
            (
                status(0.245, 27.3, 0.0, 0.577),
                status(0.213, 27.5, 0.0, 0.505),
                status(0.163, 49.0, 0.0, 0.555),
                status(0.137, 46.2, 0.0, 0.473),
                status(0.145, 163.2, 0.0, 0.596),
                status(0.118, 165.6, 0.0, 0.508),
            )
        };
        // A plate under white text whatever the background.
        let danger_strong = settle(&hued(0.17, 25.0), 0.58, -0.01, |c| {
            contrast(white, c) >= 4.6
        });
        // What the banner scrim darkens (or lightens) art with: the background, pushed to
        // at least the depth of the built-in themes so text keeps 4.5:1 over any art.
        let deep = if dark {
            oklch(lb.min(0.15), cb.min(max_chroma(lb.min(0.15), hb)), hb)
        } else {
            oklch(lb.max(0.92), cb.min(max_chroma(lb.max(0.92), hb)), hb)
        };
        Self {
            appearance,
            background,
            accent_pick: accent,
            surface_style,
            bg,
            surface,
            surface_raised,
            surface_raised_hover,
            surface_card,
            surface_dialog,
            surface_overlay,
            element_hover: if dark {
                line(0.105)
            } else {
                hsla(0.0, 0.0, 0.10, 0.06)
            },
            element_active: if dark {
                line(0.155)
            } else {
                hsla(0.0, 0.0, 0.10, 0.10)
            },
            line_ink,
            border: if dark {
                line(0.10)
            } else {
                hsla(0.0, 0.0, 0.0, 0.12)
            },
            border_strong: if dark {
                line(0.14)
            } else {
                hsla(0.0, 0.0, 0.0, 0.17)
            },
            input_bg,
            band: band_for(appearance),
            text,
            text_muted,
            text_faint,
            text_dim,
            solid,
            on_solid,
            thumb,
            accent: accent_text,
            accent_strong,
            accent_wash: if dark {
                accent_strong.opacity(0.45)
            } else {
                accent_text.opacity(0.10)
            },
            selection: accent_text.opacity(if dark { 0.35 } else { 0.24 }),
            on_accent,
            caret: accent_text,
            danger,
            danger_muted,
            danger_strong,
            warning,
            warning_muted,
            success,
            success_muted,
            deep,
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
        set_current_line_ink(self.line_ink);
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
            Appearance::Light => 0.55,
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
            (true, Appearance::Dark) => self.bg.opacity(self.frost_alpha(0.84)),
            // Light frost keeps more coverage so menu text stays legible over posters.
            (true, Appearance::Light) => self.surface_overlay.opacity(self.frost_alpha(0.92)),
            (false, _) => self.surface_overlay,
        }
    }

    /// Elevation of a floating card (popover, menu, dialog, tooltip, palette, toast), in every
    /// surface mode: a tight contact shadow plus a soft ambient one.
    pub fn float_shadow(&self) -> Vec<BoxShadow> {
        let (contact, ambient) = match self.appearance {
            Appearance::Dark => (0.30, 0.35),
            Appearance::Light => (0.08, 0.12),
        };
        vec![
            BoxShadow::new(px(0.0), px(1.0), hsla(0.0, 0.0, 0.0, contact)).blur_radius(px(2.0)),
            BoxShadow::new(px(0.0), px(8.0), hsla(0.0, 0.0, 0.0, ambient)).blur_radius(px(24.0)),
        ]
    }

    /// The outline of a floating card; pairs with [`Theme::float_shadow`].
    pub fn float_border(&self) -> Hsla {
        self.hairline(0.08)
    }

    /// Background of the selected/active row.
    pub fn selected_bg(&self) -> Hsla {
        match self.appearance {
            Appearance::Dark => self.wash(0.11),
            Appearance::Light => wash_for(self.appearance, 0.06),
        }
    }

    /// The wash over banner art that text sits on (UX.md R1): strong enough that body text
    /// keeps 4.5:1 over a pure white or pure black banner (see `banner_text_is_legible`).
    pub fn banner_scrim(&self) -> Hsla {
        self.deep.opacity(BANNER_SCRIM)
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
        match self.appearance {
            Appearance::Dark => self.line_ink.opacity(alpha),
            Appearance::Light => hairline_for(self.appearance, alpha),
        }
    }

    /// Interactive-state wash; see [`wash`].
    pub fn wash(&self, alpha: f32) -> Hsla {
        let ink = self.line_ink;
        match self.appearance {
            Appearance::Dark => hsla(ink.h, ink.s, ink.l.min(0.92), alpha),
            Appearance::Light => wash_for(self.appearance, alpha),
        }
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
        Appearance::Dark => current_line_ink().opacity(alpha),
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
        Appearance::Dark => {
            let ink = current_line_ink();
            hsla(ink.h, ink.s, ink.l.min(0.92), alpha)
        }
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

    /// Picker colours the palette must survive: the hue wheel at full strength, the
    /// extremes, greys and a few deep and pale picks.
    const PICKS: [u32; 16] = [
        0xff0000, 0xff8000, 0xffff00, 0x80ff00, 0x00ff00, 0x00ffff, 0x0080ff, 0x0000ff, 0x8000ff,
        0xff00ff, 0xffffff, 0x000000, 0x808080, 0x3a0a10, 0xf5d000, 0xd8e8ff,
    ];

    /// Backgrounds across the whole range: every 0.1 of lightness at four hues, grey, half
    /// and full saturation, plus the presets and the picks.
    fn backgrounds() -> Vec<u32> {
        let mut all: Vec<u32> = ThemePreset::ALL.iter().map(|p| p.background).collect();
        all.extend(PICKS);
        for i in 0..=10 {
            let l = i as f32 / 10.0;
            for h in [20.0, 90.0, 160.0, 265.0] {
                for s in [0.0, 0.5, 1.0] {
                    all.push(hsla_to_rgb24(oklch(l, s * max_chroma(l, h), h)));
                }
            }
        }
        all
    }

    fn accents() -> Vec<u32> {
        let mut all: Vec<u32> = ThemePreset::ALL.iter().map(|p| p.accent).collect();
        all.extend(PICKS);
        all
    }

    fn presets(surface: Surface) -> impl Iterator<Item = Theme> {
        ThemePreset::ALL.into_iter().map(move |p| p.theme(surface))
    }

    fn id(t: &Theme) -> String {
        format!("bg {:06x} accent {:06x}", t.background, t.accent_pick)
    }

    /// The best contrast text can have on `t`'s page and shell: white on a dark
    /// background, black on a light one.
    fn best(t: &Theme) -> f32 {
        let extreme = if t.is_dark() { 1.0 } else { 0.0 };
        let c = hsla(0.0, 0.0, extreme, 1.0);
        contrast(c, t.bg).min(contrast(c, t.surface))
    }

    #[test]
    fn the_background_is_the_colour_picked() {
        for bg in backgrounds() {
            let t = Theme::new(bg, 0x8557ff, Surface::Opaque);
            assert_eq!(hsla_to_rgb24(t.bg), bg);
        }
    }

    #[test]
    fn every_background_and_accent_stays_readable() {
        for bg in backgrounds() {
            for accent in accents() {
                let t = Theme::new(bg, accent, Surface::Opaque);
                let id = id(&t);
                // Whatever is reachable: white or black text on a mid grey is ~4.6:1.
                let want = |min: f32| min.min(best(&t) - 0.1);
                let on_page = |c: Hsla| contrast(c, t.bg).min(contrast(c, t.surface));
                assert!(contrast(t.text, t.bg) >= 4.5, "{id} text");
                assert!(on_page(t.text_muted) >= want(4.5), "{id} muted");
                assert!(on_page(t.text_faint) >= want(3.0), "{id} faint");
                assert!(on_page(t.accent) >= want(4.5), "{id} accent text");
                assert!(on_page(t.danger) >= want(4.5), "{id} danger");
                assert!(on_page(t.warning) >= want(4.5), "{id} warning");
                assert!(on_page(t.success) >= want(4.5), "{id} success");
                let c = contrast(t.on_accent, t.accent_strong);
                assert!(c >= 4.5, "{id} on accent {c}");
                assert!(
                    contrast(neutral(0.985), t.danger_strong) >= 4.5,
                    "{id} danger plate"
                );
                assert!(contrast(t.on_solid, t.solid) >= 4.5, "{id} solid");
            }
        }
    }

    #[test]
    fn presets_meet_the_full_targets() {
        for t in presets(Surface::Frosted) {
            let id = id(&t);
            assert!(contrast(t.text, t.bg) >= 12.0, "{id} text");
            assert!(contrast(t.text_muted, t.bg) >= 4.5, "{id} muted");
            assert!(contrast(t.text, t.surface) >= 7.0, "{id} shell");
            assert!(contrast(t.on_solid, t.solid) >= 7.0, "{id} solid");
            for (plane, bg) in [("panel", t.bg), ("shell", t.surface)] {
                let c = contrast(t.accent, bg);
                assert!(c >= 4.5, "{id} accent on {plane} {c}");
            }
        }
    }

    #[test]
    fn accent_keeps_its_colour_and_saturation() {
        // The brightest red stays the brightest red as a fill, and its text tone is still a
        // vivid red, not a pastel.
        let t = ThemePreset::DEFAULT.theme(Surface::Opaque);
        let t = Theme::new(t.background, 0xff0000, Surface::Opaque);
        let (_, c, h) = rgb_to_oklch(hsla_to_rgb24(t.accent_strong));
        let (_, c0, h0) = rgb_to_oklch(0xff0000);
        assert!(
            (c - c0).abs() < 0.03 && (h - h0).abs() < 4.0,
            "fill {c} {h}"
        );
        let (l, c, h) = rgb_to_oklch(hsla_to_rgb24(t.accent));
        assert!(c > 0.17 && (h - h0).abs() < 8.0, "text {l} {c} {h}");
        for pick in [0x2060ff, 0x00b050, 0xc040ff, 0xf5d000] {
            let (_, _, want) = rgb_to_oklch(pick);
            for bg in [0x040a1c, 0xebe5dc] {
                let t = Theme::new(bg, pick, Surface::Opaque);
                for tone in [t.accent, t.accent_strong] {
                    let (_, _, h) = rgb_to_oklch(hsla_to_rgb24(tone));
                    let d = (h - want).abs();
                    assert!(
                        d.min(360.0 - d) < 12.0,
                        "{pick:06x} on {bg:06x}: {h} vs {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_dark_accent_on_a_dark_background_still_reads_as_text() {
        let t = Theme::new(0x040a1c, 0x101860, Surface::Opaque);
        assert!(contrast(t.accent, t.bg) >= 4.5);
        let t = Theme::new(0xebe5dc, 0xfff080, Surface::Opaque);
        assert!(contrast(t.accent, t.bg) >= 4.5);
    }

    #[test]
    fn the_background_decides_which_way_the_palette_runs() {
        assert!(Theme::new(0x101010, 0x8557ff, Surface::Opaque).is_dark());
        assert!(!Theme::new(0xf0f0f0, 0x8557ff, Surface::Opaque).is_dark());
        // A light background takes dark text, even a saturated one.
        let t = Theme::new(0xffd000, 0x8557ff, Surface::Opaque);
        assert!(!t.is_dark() && t.text.l < 0.3);
    }

    #[test]
    fn graphite_is_the_old_dark_theme() {
        let t = Theme::new(0x060606, 0x5c57fb, Surface::Opaque);
        let near = |a: Hsla, b: Hsla| (a.l - b.l).abs() < 1.5 / 255.0 && a.s < 0.01;
        assert!(
            near(t.bg, grey(6)) && near(t.surface, grey(13)),
            "{:?}",
            t.surface
        );
        assert!(near(t.surface_overlay, grey(22)), "{:?}", t.surface_overlay);
    }

    #[test]
    fn planes_step_the_same_way_on_any_background() {
        for bg in [0x060606, 0x040a1c, 0x190304, 0x404040] {
            let t = Theme::new(bg, 0x8557ff, Surface::Opaque);
            assert!(
                t.bg.l < t.surface.l && t.surface.l < t.surface_raised.l,
                "{bg:06x}"
            );
            assert!(t.surface_overlay.l > t.bg.l, "{bg:06x}");
        }
        for bg in [0xebe5dc, 0xdaebf7, 0xc0c0c0] {
            let t = Theme::new(bg, 0x8557ff, Surface::Opaque);
            assert!(t.bg.l > t.surface.l, "{bg:06x}: the shell recedes");
            assert!(
                t.surface_overlay.l > t.bg.l,
                "{bg:06x}: floating cards lift"
            );
        }
        // White has no room above: floating cards step down instead of vanishing.
        let t = Theme::new(0xffffff, 0x8557ff, Surface::Opaque);
        assert_ne!(t.surface_overlay, t.bg);
    }

    #[test]
    fn saturation_round_trips() {
        for rgb in [0xff0000, 0xd01020, 0x806070, 0x3a0a10, 0x2f6f8f, 0x040a1c] {
            let (_, _, h) = rgb_to_oklch(rgb);
            let back = with_saturation(rgb, h, saturation_of(rgb));
            let near = [16, 8, 0]
                .iter()
                .all(|sh| ((rgb >> sh & 0xff) as i32 - (back >> sh & 0xff) as i32).abs() <= 3);
            assert!(near, "{rgb:06x} -> {back:06x}");
        }
        assert_eq!(saturation_of(0x808080), 0);
        assert_eq!(saturation_of(0xff0000), 100);
    }

    #[test]
    fn picker_sliders_round_trip() {
        for rgb in [
            0xff0000, 0xd01020, 0x806070, 0x3a0a10, 0x2f6f8f, 0x040a1c, 0x8557ff, 0xebe5dc,
            0xeeb400, 0xffffff, 0x000000, 0x777777,
        ] {
            let (h, s, b) = rgb_to_hsb(rgb);
            let back = hsb_to_rgb(h, s, b);
            let near = [16, 8, 0]
                .iter()
                .all(|sh| ((rgb >> sh & 0xff) as i32 - (back >> sh & 0xff) as i32).abs() <= 1);
            assert!(near, "{rgb:06x} -> {back:06x}");
        }
        assert_eq!(rgb_to_hsb(0x000000), (0.0, 0.0, 0.0));
        assert_eq!(rgb_to_hsb(0x808080).1, 0.0);
        // Black at any hue and saturation, white too.
        assert_eq!(hsb_to_rgb(250.0, 80.0, 0.0), 0x000000);
        assert_eq!(hsb_to_rgb(250.0, 80.0, 100.0), 0xffffff);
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
        for bg in backgrounds() {
            let t = Theme::new(bg, 0x8557ff, Surface::Opaque);
            for pixel in [[1.0, 1.0, 1.0], [0.0, 0.0, 0.0]] {
                let plate = over(t.deep, BANNER_SCRIM, pixel);
                let c = contrast(t.text, plate);
                assert!(c >= 4.5, "{} {pixel:?} {c}", id(&t));
            }
        }
    }

    #[test]
    fn light_presets_have_no_pure_white_surface() {
        // #138: the light theme was too bright.
        for t in presets(Surface::Opaque).filter(|t| !t.is_dark()) {
            for (name, c) in [
                ("bg", t.bg),
                ("surface", t.surface),
                ("card", t.surface_card),
                ("dialog", t.surface_dialog),
                ("overlay", t.surface_overlay),
                ("input", t.input_bg),
            ] {
                assert!(c.l < 0.96, "{} {name} {}", id(&t), c.l);
            }
        }
    }

    #[test]
    fn presets_are_distinct() {
        let all = ThemePreset::ALL;
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.background, b.background, "{} {}", a.name, b.name);
                assert_ne!(a.name, b.name);
            }
        }
        assert_eq!(all[0], ThemePreset::DEFAULT);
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
        let t = ThemePreset::DEFAULT.theme(Surface::Opaque);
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
        for t in presets(Surface::Frosted) {
            for desktop in [black, hsla(0.0, 0.0, 1.0, 1.0)] {
                let shell = over(t.surface.opacity(t.blurred_glass_alpha()), desktop);
                let card = over(t.bg.opacity(t.blurred_panel_alpha()), shell);
                let id = format!("{} over {}", id(&t), desktop.l);
                assert!(contrast(t.text, card) >= 7.0, "{id} text");
                assert!(contrast(t.text_muted, card) >= 4.5, "{id} muted");
                let c = contrast(t.accent, card);
                assert!(c >= 3.0, "{id} accent {c}");
                // The card still reads as the content panel against the sidebar.
                match t.appearance {
                    Appearance::Dark => assert!(lum(card) <= lum(shell), "{id} darker"),
                    Appearance::Light => assert!(lum(card) >= lum(shell), "{id} whiter"),
                }
            }
        }
    }
}
