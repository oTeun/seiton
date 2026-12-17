//! Tray icon with Open / Settings / Exit and a recognized/unrecognized badge (SHELL-07,
//! NP-14). Windows and macOS use `tray-icon`; Linux implements `org.kde.StatusNotifierItem` +
//! `com.canonical.dbusmenu` over `zbus` and reports host availability so a window is never
//! hidden when no tray host is present.
//!
//! Create it on the main thread after the UI event loop runs; events arrive on the channel
//! returned by [`Tray::new`].

/// What the user did in the tray, or a tray-host lifecycle change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// Left click on the icon or "Open Seiton".
    Open,
    Settings,
    Exit,
    /// The tray host disappeared (Linux StatusNotifierWatcher/host gone): any hidden window
    /// must be shown again so the user is never stranded without a way back.
    HostLost,
}

/// Badge on the icon (Qt Taiga: green when the playing media is recognized, red when not).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayBadge {
    #[default]
    None,
    Recognized,
    Unrecognized,
}

/// The app icon at 32x32 as raw RGBA, generated from `assets/icon/seiton.svg` by
/// `scripts/app_icon.py` (no image decoder needed at runtime).
const APP_ICON_32: &[u8; 32 * 32 * 4] = include_bytes!("../../../assets/icon/seiton-32.rgba");

/// 32x32 RGBA tray icon: the app icon, plus an optional status dot in the corner.
pub fn icon_rgba(badge: TrayBadge) -> Vec<u8> {
    const N: i32 = 32;
    let mut px = APP_ICON_32.to_vec();
    let dot = match badge {
        TrayBadge::None => return px,
        TrayBadge::Recognized => [0x22, 0xc5, 0x5e],
        TrayBadge::Unrecognized => [0xef, 0x44, 0x44],
    };
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 + 0.5 - 25.0, y as f32 + 0.5 - 25.0);
            let dr = (dx * dx + dy * dy).sqrt();
            if dr <= 7.0 {
                let c = if dr <= 5.5 {
                    [dot[0], dot[1], dot[2], 0xff]
                } else {
                    [0x10, 0x10, 0x14, 0xff]
                };
                let i = ((y * N + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
    }
    px
}

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use super::{TrayBadge, TrayEvent, icon_rgba};
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    /// The tooltip before anything plays.
    const START_TOOLTIP: &str = "Seiton";

    pub struct Tray {
        icon: TrayIcon,
        badge: TrayBadge,
        /// The tooltip shown, so an unchanged one is not set again (#246).
        tooltip: String,
    }

    fn icon(badge: TrayBadge) -> Option<Icon> {
        Icon::from_rgba(icon_rgba(badge), 32, 32).ok()
    }

    impl Tray {
        pub fn new() -> Result<(Tray, async_channel::Receiver<TrayEvent>), String> {
            let (tx, rx) = async_channel::unbounded();
            let open = MenuItem::with_id(MenuId::new("open"), "Open Seiton", true, None);
            let settings = MenuItem::with_id(MenuId::new("settings"), "Settings", true, None);
            let exit_label = if cfg!(target_os = "macos") {
                "Quit Seiton"
            } else {
                "Exit"
            };
            let exit = MenuItem::with_id(MenuId::new("exit"), exit_label, true, None);
            let menu = Menu::new();
            menu.append_items(&[&open, &settings, &PredefinedMenuItem::separator(), &exit])
                .map_err(|e| e.to_string())?;
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(START_TOOLTIP)
                .with_icon(icon(TrayBadge::None).ok_or("icon")?)
                .build()
                .map_err(|e| e.to_string())?;
            let menu_tx = tx.clone();
            MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                let ev = match e.id.as_ref() {
                    "open" => TrayEvent::Open,
                    "settings" => TrayEvent::Settings,
                    "exit" => TrayEvent::Exit,
                    _ => return,
                };
                let _ = menu_tx.try_send(ev);
            }));
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                {
                    let _ = tx.try_send(TrayEvent::Open);
                }
            }));
            Ok((
                Tray {
                    icon: tray,
                    badge: TrayBadge::None,
                    tooltip: START_TOOLTIP.to_owned(),
                },
                rx,
            ))
        }

        /// Whether a tray host is currently available to show the icon and restore the window.
        pub fn is_available(&self) -> bool {
            true
        }

        /// Availability is known from the start here; only Linux has to wait for it.
        pub fn wait_ready(&self) {}

        /// Tooltip text, e.g. "Watching: Frieren #14" (v1).
        pub fn set_tooltip(&mut self, text: &str) {
            if text != self.tooltip {
                self.tooltip = text.to_owned();
                let _ = self.icon.set_tooltip(Some(text));
            }
        }

        pub fn set_badge(&mut self, badge: TrayBadge) {
            if badge != self.badge {
                self.badge = badge;
                let _ = self.icon.set_icon(icon(badge));
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[path = "tray_linux.rs"]
mod imp;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use super::{TrayBadge, TrayEvent};

    /// No tray on this platform yet.
    pub struct Tray;

    impl Tray {
        pub fn new() -> Result<(Tray, async_channel::Receiver<TrayEvent>), String> {
            Err("tray icons are not supported on this platform yet".into())
        }
        pub fn is_available(&self) -> bool {
            false
        }
        pub fn wait_ready(&self) {}
        pub fn set_tooltip(&mut self, _text: &str) {}
        pub fn set_badge(&mut self, _badge: TrayBadge) {}
    }
}

pub use imp::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_the_app_icon_with_a_badge() {
        let plain = icon_rgba(TrayBadge::None);
        assert_eq!(plain.len(), 32 * 32 * 4);
        assert_eq!(plain, APP_ICON_32.to_vec());
        let px = |v: &[u8], x: usize, y: usize| v[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].to_vec();
        assert_eq!(px(&plain, 0, 0)[3], 0, "transparent rounded corner");
        let edge = px(&plain, 16, 2);
        assert!(
            edge[3] == 0xff && edge[2] > edge[0],
            "opaque indigo background"
        );
        assert_eq!(
            px(&plain, 16, 16),
            [0xff, 0xff, 0xff, 0xff],
            "white middle bar"
        );
        let ok = icon_rgba(TrayBadge::Recognized);
        assert_eq!(px(&ok, 25, 25), [0x22, 0xc5, 0x5e, 0xff]);
        let bad = icon_rgba(TrayBadge::Unrecognized);
        assert_eq!(px(&bad, 25, 25), [0xef, 0x44, 0x44, 0xff]);
    }
}
