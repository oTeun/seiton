//! Bundled Geist and Geist Mono (SIL OFL 1.1, see `assets/fonts/Geist-OFL.txt`).
//!
//! Sizes are absolute px (gpui's default rem size is 16). Weights used across
//! the UI are NORMAL, MEDIUM and SEMIBOLD; italics are not bundled.

use std::borrow::Cow;

use gpui::{App, Styled, px};

/// UI font family name.
pub const UI_FONT: &str = "Geist";
/// Monospace family name.
pub const MONO_FONT: &str = "Geist Mono";

const FACES: [&[u8]; 8] = [
    include_bytes!("../assets/fonts/Geist.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/GeistMono.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Bold.ttf"),
];

/// Register the bundled faces with gpui's text system. Failure is logged, not
/// fatal: gpui falls back to a system font.
pub fn register_fonts(cx: &App) {
    let fonts = FACES.iter().map(|face| Cow::Borrowed(*face)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!(error = %err, "failed to register bundled Geist fonts");
    }
}

/// Extension for elements that establish the app's base text style.
pub trait UiText: Styled + Sized {
    /// Geist at body size.
    fn ui_text(self) -> Self {
        self.font_family(UI_FONT).text_size(px(13.0))
    }
}

impl<T: Styled + Sized> UiText for T {}
