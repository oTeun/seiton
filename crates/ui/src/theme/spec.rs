//! The theme recipe (UI-17): the handful of knobs a user turns, from which
//! [`super::Theme::from_spec`] derives every colour token. Presets are just recipes.

use super::{AccentColor, Appearance, Surface, Tint};
use gpui::Hsla;

/// Most chroma a background tint reaches at full strength.
pub const MAX_TINT_CHROMA: f32 = 0.05;

/// The accent: a preset with hand-authored tones, or any hue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Accent {
    Preset(AccentColor),
    /// `hue` in degrees; `vividness` 0..1 is the share of the most chroma the sRGB gamut
    /// allows at each tone, so 1 is as saturated as the screen can show.
    Custom {
        hue: f32,
        vividness: f32,
    },
}

impl Default for Accent {
    fn default() -> Self {
        Self::Preset(AccentColor::Zeron)
    }
}

/// A background tint: `hue` in degrees, `strength` 0..1 of [`MAX_TINT_CHROMA`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TintColor {
    pub hue: f32,
    pub strength: f32,
}

impl TintColor {
    /// No tint: plain neutral greys.
    pub const NEUTRAL: Self = Self {
        hue: 0.0,
        strength: 0.0,
    };

    /// Chroma of the content card in this tint.
    pub fn chroma(self) -> f32 {
        self.strength.clamp(0.0, 1.0) * MAX_TINT_CHROMA
    }

    /// A neutral at oklch lightness `l` carrying `chroma_scale` times the tint's chroma.
    pub fn tone(self, l: f32, chroma_scale: f32) -> Hsla {
        super::solve::paint((l, self.chroma() * chroma_scale, self.hue))
    }

    /// The tint at swatch strength, for the settings pickers.
    pub fn swatch(self) -> Hsla {
        self.tone(0.86, 3.0)
    }

    /// [`TintColor::swatch`] for the dark palette: a deep tone of the tint.
    pub fn dark_swatch(self) -> Hsla {
        self.tone(0.32, 4.0)
    }
}

impl Default for TintColor {
    fn default() -> Self {
        Tint::Paper.color()
    }
}

/// Everything that decides how Seiton looks. `Default` is Zeron Dark with frost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeSpec {
    pub appearance: Appearance,
    pub accent: Accent,
    /// Paper tone of the light palette (#138).
    pub light_tint: TintColor,
    /// Tone of the dark palette's greys.
    pub dark_tint: TintColor,
    /// Dark palette depth, 0 (OLED black) to 1 (soft charcoal);
    /// [`ThemeSpec::DEFAULT_DARK_DEPTH`] is Zeron's.
    pub dark_depth: f32,
    pub surface: Surface,
    /// How much more of the backdrop frosted layers let through than their base alpha
    /// (`1 - alpha` is multiplied by it); 0 makes the glass opaque.
    pub see_through: f32,
    /// Backdrop-blur sigma of floating cards, in px.
    pub blur: f32,
    /// An in-app wallpaper lies under the glass, veiled by this much (0..1) of the shell
    /// tone. `None`: the glass shows the desktop (Windows/macOS) or nothing (Linux).
    pub wallpaper_dim: Option<f32>,
}

impl ThemeSpec {
    pub const DEFAULT_DARK_DEPTH: f32 = 0.5;
    pub const DEFAULT_SEE_THROUGH: f32 = 1.5;
    /// Most see-through the settings allow.
    pub const MAX_SEE_THROUGH: f32 = 2.5;
    pub const DEFAULT_BLUR: f32 = 16.0;
    pub const MAX_BLUR: f32 = 40.0;

    /// The same recipe in another appearance (the theme picture tiles, tests).
    pub fn with_appearance(self, appearance: Appearance) -> Self {
        Self { appearance, ..self }
    }

    /// The tint of the palette being built.
    pub fn tint(&self) -> TintColor {
        match self.appearance {
            Appearance::Dark => self.dark_tint,
            Appearance::Light => self.light_tint,
        }
    }
}

impl Default for ThemeSpec {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            accent: Accent::default(),
            light_tint: Tint::Paper.color(),
            dark_tint: TintColor::NEUTRAL,
            dark_depth: Self::DEFAULT_DARK_DEPTH,
            surface: Surface::Frosted,
            see_through: Self::DEFAULT_SEE_THROUGH,
            blur: Self::DEFAULT_BLUR,
            wallpaper_dim: None,
        }
    }
}
