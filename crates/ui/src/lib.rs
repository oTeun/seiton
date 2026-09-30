//! seiton-ui: Zeron's frosted-dark design language for GPUI.
//!
//! Like Zeron, this is deliberately *not* a component library: components are
//! free functions over [`Theme`] that return styled gpui elements, which the app
//! decorates with ids and listeners. Frost and edge-fade need the zeronsh/zui
//! gpui fork.

pub mod badge;
pub mod button;
pub mod dialog;
pub mod frost;
pub mod icons;
pub mod input;
pub mod loader;
pub mod menu;
pub mod motion;
pub mod poster;
pub mod scroll;
pub mod tabs;
pub mod theme;
pub mod toggle;
pub mod typography;

pub use icons::{Assets, Icon, icon};
pub use theme::{Theme, hairline, ink, layout, wash};

use gpui::App;

/// Install everything the UI needs: gpui-base infrastructure, the bundled fonts
/// and the Zeron Dark theme. Call once at startup, before opening a window.
pub fn init(cx: &mut App) {
    gpui_base::init(cx);
    typography::register_fonts(cx);
    Theme::dark().install(cx);
}
