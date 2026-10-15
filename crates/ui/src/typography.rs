//! Bundled Geist and Geist Mono (UI-04; SIL OFL 1.1, see `assets/fonts/Geist-OFL.txt`), the
//! optional bundled Libron (SIL OFL 1.1, see `assets/fonts/Libron-OFL.txt`), the user's UI
//! font choice and base size (UI-18).
//!
//! Text sizes are rem based: [`ui_size`] takes the Zeron px value at the default base of
//! 16 and the window's rem size (`window.set_rem_size`, from [`Typography::base_size`])
//! scales every label at once. Weights used across the UI are NORMAL, MEDIUM and
//! SEMIBOLD; italics are not bundled. Libron ships only Regular and Bold, so MEDIUM
//! renders as Regular and SEMIBOLD as Bold.

use std::borrow::Cow;

use gpui::{App, Global, Rems, SharedString, Styled, rems};

/// UI font family name.
pub const UI_FONT: &str = "Geist";
/// Monospace family name.
pub const MONO_FONT: &str = "Geist Mono";
/// Bundled alternative UI family (<https://github.com/nicoverbruggen/libron>).
pub const LIBRON_FONT: &str = "Libron";
/// gpui's name for the platform UI font (Segoe UI on Windows).
pub const SYSTEM_UI_FONT: &str = ".SystemUIFont";
/// The design base size; layout px constants are quoted at this size.
pub const DEFAULT_BASE_SIZE: f32 = 16.0;

const FACES: [&[u8]; 10] = [
    include_bytes!("../assets/fonts/Geist.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/GeistMono.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Bold.ttf"),
    include_bytes!("../assets/fonts/Libron.ttf"),
    include_bytes!("../assets/fonts/Libron-Bold.ttf"),
];

/// Register the bundled faces with gpui's text system. Failure is logged, not
/// fatal: gpui falls back to a system font.
pub fn register_fonts(cx: &App) {
    let fonts = FACES.iter().map(|face| Cow::Borrowed(*face)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!(error = %err, "failed to register bundled fonts");
    }
}

/// A text size (or line height) that follows the UI base size: `px_at_16` px at the
/// default base of 16.
pub fn ui_size(px_at_16: f32) -> Rems {
    rems(px_at_16 / DEFAULT_BASE_SIZE)
}

/// The user's font family and base size, read by the root view.
#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    pub family: SharedString,
    /// Rem size in px (12-20).
    pub base_size: f32,
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            family: UI_FONT.into(),
            base_size: DEFAULT_BASE_SIZE,
        }
    }
}

impl Global for Typography {}

impl Typography {
    /// From the persisted setting: an empty family means bundled Geist.
    pub fn new(family: &str, base_size: f32) -> Self {
        let family = family.trim();
        Self {
            family: if family.is_empty() {
                UI_FONT.into()
            } else {
                SharedString::from(family.to_string())
            },
            base_size: base_size.clamp(12.0, 20.0),
        }
    }

    pub fn of(cx: &App) -> Typography {
        cx.try_global::<Typography>().cloned().unwrap_or_default()
    }

    pub fn install(self, cx: &mut App) {
        cx.set_global(self);
    }
}

/// Human label for a stored family name.
pub fn family_label(family: &str) -> &str {
    match family.trim() {
        "" | UI_FONT => "Geist (default)",
        SYSTEM_UI_FONT => "System UI",
        other => other,
    }
}

/// Families a user can pick: Geist, Libron and System UI first, then installed families
/// (hidden `.`-prefixed names and the bundled faces dropped), sorted and deduplicated.
pub fn font_choices(installed: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut rest: Vec<String> = installed
        .into_iter()
        .map(|f| f.trim().to_string())
        .filter(|f| {
            !f.is_empty()
                && !f.starts_with('.')
                && ![UI_FONT, MONO_FONT, LIBRON_FONT].contains(&f.as_str())
        })
        .collect();
    rest.sort_by_key(|f| f.to_lowercase());
    rest.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut out = vec![
        String::new(),
        LIBRON_FONT.to_string(),
        SYSTEM_UI_FONT.to_string(),
    ];
    out.extend(rest);
    out
}

/// Extension for elements that establish the app's base text style.
pub trait UiText: Styled + Sized {
    /// Geist at body size.
    fn ui_text(self) -> Self {
        self.font_family(UI_FONT).text_size(ui_size(13.0))
    }
}

impl<T: Styled + Sized> UiText for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_size_is_relative_to_sixteen() {
        assert_eq!(ui_size(16.0), rems(1.0));
        assert_eq!(ui_size(13.0), rems(13.0 / 16.0));
    }

    #[test]
    fn typography_clamps_and_defaults() {
        assert_eq!(Typography::new("", 30.0).family.as_ref(), UI_FONT);
        assert_eq!(Typography::new("", 30.0).base_size, 20.0);
        assert_eq!(Typography::new(" Arial ", 8.0).family.as_ref(), "Arial");
        assert_eq!(Typography::new("Arial", 8.0).base_size, 12.0);
    }

    #[test]
    fn font_choices_put_defaults_first_and_hide_internal_names() {
        let got = font_choices(
            [
                "Segoe UI",
                ".SystemUIFont",
                "arial",
                "Geist",
                "Geist Mono",
                "Libron",
                "Arial",
                "",
            ]
            .map(String::from),
        );
        assert_eq!(got, ["", LIBRON_FONT, SYSTEM_UI_FONT, "arial", "Segoe UI"]);
        assert_eq!(family_label(""), "Geist (default)");
        assert_eq!(family_label(SYSTEM_UI_FONT), "System UI");
        assert_eq!(family_label(LIBRON_FONT), "Libron");
        assert_eq!(family_label("Arial"), "Arial");
    }
}
