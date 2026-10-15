//! Embedded icon set and the gpui [`AssetSource`] that serves it.
//!
//! Most glyphs are **Solar Icons** (Linear weight) by 480 Design (R4IN80W),
//! licensed CC BY 4.0 (<https://creativecommons.org/licenses/by/4.0/>); see
//! `THIRD_PARTY_NOTICES.md`. `plus`, `minus`, `spinner`, `download` and `magnet`
//! are hand-drawn in the same linear style. gpui tints SVGs with the element text
//! colour.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString, Styled as _, Svg, px, svg};

macro_rules! icons {
    ($($variant:ident => $file:literal),+ $(,)?) => {
        /// Every icon Seiton draws.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($variant),+
        }

        impl Icon {
            /// Every variant, for asset listing.
            pub const ALL: &'static [Icon] = &[$(Icon::$variant),+];

            /// Asset path handed to gpui's SVG renderer.
            pub const fn path(self) -> &'static str {
                match self {
                    $(Icon::$variant => concat!("icons/", $file, ".svg")),+
                }
            }

            const fn bytes(self) -> &'static [u8] {
                match self {
                    $(Icon::$variant => include_bytes!(concat!("../assets/icons/", $file, ".svg"))),+
                }
            }
        }
    };
}

icons! {
    Home => "home",
    List => "list",
    Grid => "widget",
    Calendar => "calendar",
    Search => "magnifer",
    History => "clock-circle",
    Folder => "folder",
    Settings => "settings",
    Sync => "refresh",
    Play => "action-play",
    Close => "close",
    CloseCircle => "close-circle",
    WindowMinimize => "window-minimize",
    WindowMaximize => "window-maximize",
    WindowRestore => "window-restore",
    ChevronDown => "alt-arrow-down",
    ChevronUp => "alt-arrow-up",
    ChevronLeft => "alt-arrow-left",
    ChevronRight => "alt-arrow-right",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    Plus => "plus",
    Minus => "minus",
    Star => "star",
    More => "more-horizontal",
    Filter => "tuning",
    Warning => "danger-triangle",
    Check => "check",
    Offline => "wifi-off",
    Info => "info-circle",
    Bell => "bell",
    Trash => "trash-bin-minimalistic",
    Cloud => "cloud",
    Download => "download",
    Magnet => "magnet",
    User => "user-circle",
    SidebarLeft => "sidebar-minimalistic-left",
    Spinner => "spinner",
}

/// An SVG element for `icon`, `16px` square; chain `.size(..)` / `.text_color(..)`.
pub fn icon(icon: Icon) -> Svg {
    svg().path(icon.path()).size(px(16.0)).flex_none()
}

/// Serves the embedded icons to gpui.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .filter(|icon| icon.path().starts_with(path))
            .map(|icon| SharedString::from(icon.path()))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_served_and_is_svg() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().expect("embedded");
            assert!(bytes.starts_with(b"<svg"), "{:?}", icon);
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
