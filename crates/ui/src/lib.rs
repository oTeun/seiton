//! seiton-ui: Zeron's frosted-dark design language for GPUI.
//!
//! Like Zeron, this is deliberately *not* a component library: components are
//! free functions over [`Theme`] that return styled gpui elements, which the app
//! decorates with ids and listeners. Frost and edge-fade need the zeronsh/zui
//! gpui fork.

pub mod anime;
pub mod badge;
pub mod button;
pub mod calendar;
pub mod clip;
pub mod cut_text;
pub mod dialog;
pub mod eased;
pub mod episode;
pub mod focus;
pub mod frost;
pub mod fuzzy;
pub mod glow;
pub mod hover;
pub mod icons;
pub mod input;
pub mod loader;
pub mod menu;
pub mod motion;
pub mod notice;
pub mod page;
pub mod palette;
pub mod poster;
pub mod score;
pub mod scroll;
pub mod tabs;
pub mod theme;
pub mod toggle;
pub mod typography;
pub mod video;
pub mod windowed;

pub use icons::{Assets, Icon, icon};
pub use theme::{Theme, hairline, ink, layout, wash};
pub use typography::ui_size;

use gpui::App;

/// Install everything the UI needs: gpui-base infrastructure, the bundled fonts,
/// input styling and the Zeron Dark theme (the app then installs the user's
/// appearance). Call once at startup, before opening a window.
pub fn init(cx: &mut App) {
    gpui_base::init(cx);
    typography::register_fonts(cx);
    input::init(cx);
    focus::init(cx);
    Theme::dark().install(cx);
}
