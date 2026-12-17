//! Native window visibility for close/minimize-to-tray (SHELL-08). gpui's app-level hide is a
//! no-op on Windows and Linux, so the window is shown/hidden through its raw handle where the
//! windowing system supports it (Windows HWND, Linux X11 window). On Wayland, `xdg-shell`
//! cannot unmap/remap a GPUI window in place through its raw `wl_surface`, so the app closes
//! and reopens the window instead (`HideCapability::CloseAndReopen`).

use raw_window_handle::RawWindowHandle;

/// How a window can be hidden into the tray and brought back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HideCapability {
    /// Hide and show the existing window in place through its native handle (Windows, X11).
    Native,
    /// Close the window while keeping the app alive in the tray, then reopen it on demand
    /// (Wayland, where `xdg-shell` has no in-place hide on a raw `wl_surface`).
    CloseAndReopen,
    /// Hiding to the tray is not supported for this window handle.
    None,
}

/// Inspect a raw window handle to determine how (or whether) it can hide to the tray.
pub fn hide_capability(handle: &RawWindowHandle) -> HideCapability {
    match handle {
        #[cfg(windows)]
        RawWindowHandle::Win32(_) => HideCapability::Native,
        #[cfg(target_os = "linux")]
        RawWindowHandle::Xcb(_) | RawWindowHandle::Xlib(_) => HideCapability::Native,
        #[cfg(target_os = "linux")]
        RawWindowHandle::Wayland(_) => HideCapability::CloseAndReopen,
        _ => HideCapability::None,
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };

    fn hwnd(h: &super::RawWindowHandle) -> Option<HWND> {
        match h {
            super::RawWindowHandle::Win32(w) => Some(w.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub fn hide(h: &super::RawWindowHandle) {
        if let Some(w) = hwnd(h) {
            // SAFETY: a valid top-level window handle owned by this process.
            unsafe { ShowWindow(w, SW_HIDE) };
        }
    }

    pub fn show(h: &super::RawWindowHandle) {
        if let Some(w) = hwnd(h) {
            // SAFETY: as above.
            unsafe {
                if IsIconic(w) != 0 {
                    ShowWindow(w, SW_RESTORE);
                } else {
                    ShowWindow(w, SW_SHOW);
                }
                SetForegroundWindow(w);
            }
        }
    }

    pub fn is_minimized(h: &super::RawWindowHandle) -> bool {
        // SAFETY: as above.
        hwnd(h).is_some_and(|w| unsafe { IsIconic(w) != 0 })
    }

    pub fn is_hidden(h: &super::RawWindowHandle) -> bool {
        // SAFETY: as above.
        hwnd(h).is_some_and(|w| unsafe { IsWindowVisible(w) == 0 })
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::RawWindowHandle;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{
        AtomEnum, ConnectionExt as _, EventMask, MapState, UNMAP_NOTIFY_EVENT, UnmapNotifyEvent,
    };
    use x11rb::rust_connection::RustConnection;

    /// ICCCM `WM_STATE` value for an iconified (minimized) window.
    const ICONIC_STATE: u32 = 3;

    pub(super) fn x11_window_id(h: &RawWindowHandle) -> Option<u32> {
        match h {
            RawWindowHandle::Xcb(w) => Some(w.window.get()),
            RawWindowHandle::Xlib(w) => u32::try_from(w.window).ok().filter(|&id| id != 0),
            _ => None,
        }
    }

    /// Parse the first 32-bit state word of an ICCCM `WM_STATE` property.
    pub(super) fn wm_state_is_iconic(bytes: &[u8]) -> Option<bool> {
        let word: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
        Some(u32::from_ne_bytes(word) == ICONIC_STATE)
    }

    /// Check whether a `_NET_WM_STATE` atom list contains `_NET_WM_STATE_HIDDEN`.
    pub(super) fn net_wm_state_has_hidden(bytes: &[u8], hidden_atom: u32) -> bool {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_ne_bytes(c))
            .any(|atom| atom == hidden_atom)
    }

    /// ICCCM §4.1.4 `XWithdrawWindow`: unmap the window and send a synthetic `UnmapNotify` to
    /// the root window so reparenting WMs transition it to `WithdrawnState` (off the taskbar).
    pub fn hide(h: &RawWindowHandle) {
        let Some(win) = x11_window_id(h) else {
            return;
        };
        let Ok((conn, screen_num)) = RustConnection::connect(None) else {
            tracing::debug!("X11 connect failed during window::hide");
            return;
        };
        let Some(screen) = conn.setup().roots.get(screen_num) else {
            return;
        };
        let root = screen.root;
        let _ = conn.unmap_window(win);
        let event = UnmapNotifyEvent {
            response_type: UNMAP_NOTIFY_EVENT,
            sequence: 0,
            event: root,
            window: win,
            from_configure: false,
        };
        let _ = conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        );
        // Round-trip so the server processes UnmapWindow before we return.
        if let Ok(cookie) = conn.get_input_focus() {
            let _ = cookie.reply();
        }
    }

    /// Map an X11 window back to normal state and sync so gpui's `activate_window` sees a
    /// mapped window on its own connection.
    pub fn show(h: &RawWindowHandle) {
        let Some(win) = x11_window_id(h) else {
            return;
        };
        let Ok((conn, _)) = RustConnection::connect(None) else {
            tracing::debug!("X11 connect failed during window::show");
            return;
        };
        let _ = conn.map_window(win);
        // Round-trip so MapWindow completes before gpui sends _NET_ACTIVE_WINDOW / SetInputFocus.
        if let Ok(cookie) = conn.get_input_focus() {
            let _ = cookie.reply();
        }
    }

    fn intern(conn: &RustConnection, name: &[u8]) -> Option<u32> {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        (atom != 0).then_some(atom)
    }

    /// True if an X11 window is currently minimized (`WM_STATE == IconicState`, or
    /// `_NET_WM_STATE` contains `_NET_WM_STATE_HIDDEN` when `WM_STATE` is absent). Always
    /// `false` on Wayland, where `xdg-shell` does not report minimized state.
    pub fn is_minimized(h: &RawWindowHandle) -> bool {
        let Some(win) = x11_window_id(h) else {
            return false;
        };
        let Ok((conn, _)) = RustConnection::connect(None) else {
            return false;
        };
        if let Some(wm_state) = intern(&conn, b"WM_STATE")
            && let Ok(cookie) = conn.get_property(false, win, wm_state, wm_state, 0, 2)
            && let Ok(reply) = cookie.reply()
            && reply.format == 32
            && let Some(iconic) = wm_state_is_iconic(&reply.value)
        {
            return iconic;
        }
        let Some(net_wm_state) = intern(&conn, b"_NET_WM_STATE") else {
            return false;
        };
        let Some(hidden_atom) = intern(&conn, b"_NET_WM_STATE_HIDDEN") else {
            return false;
        };
        conn.get_property(false, win, net_wm_state, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|reply| {
                reply.format == 32 && net_wm_state_has_hidden(&reply.value, hidden_atom)
            })
    }

    /// True if an X11 window is currently unmapped on the X server.
    pub fn is_hidden(h: &RawWindowHandle) -> bool {
        let Some(win) = x11_window_id(h) else {
            return false;
        };
        let Ok((conn, _)) = RustConnection::connect(None) else {
            return false;
        };
        conn.get_window_attributes(win)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|attrs| attrs.map_state == MapState::UNMAPPED)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn hide(_h: &super::RawWindowHandle) {}
    pub fn show(_h: &super::RawWindowHandle) {}
    pub fn is_minimized(_h: &super::RawWindowHandle) -> bool {
        false
    }
    pub fn is_hidden(_h: &super::RawWindowHandle) -> bool {
        false
    }
}

/// Hide the window (it stays alive; the tray brings it back).
pub fn hide(handle: &RawWindowHandle) {
    imp::hide(handle)
}

/// Show, restore if minimized, and bring to the foreground.
pub fn show(handle: &RawWindowHandle) {
    imp::show(handle)
}

pub fn is_minimized(handle: &RawWindowHandle) -> bool {
    imp::is_minimized(handle)
}

/// True when the native window is currently hidden/unmapped.
pub fn is_hidden(handle: &RawWindowHandle) -> bool {
    imp::is_hidden(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;
    use std::ptr::NonNull;

    #[test]
    fn hide_capability_matches_platform_handle() {
        let xcb = RawWindowHandle::Xcb(raw_window_handle::XcbWindowHandle::new(
            NonZeroU32::new(42).unwrap(),
        ));
        let wl = RawWindowHandle::Wayland(raw_window_handle::WaylandWindowHandle::new(
            NonNull::dangling(),
        ));
        let mac = RawWindowHandle::AppKit(raw_window_handle::AppKitWindowHandle::new(
            NonNull::dangling(),
        ));
        #[cfg(target_os = "linux")]
        {
            assert_eq!(hide_capability(&xcb), HideCapability::Native);
            assert_eq!(hide_capability(&wl), HideCapability::CloseAndReopen);
            assert_eq!(hide_capability(&mac), HideCapability::None);
        }
        #[cfg(not(target_os = "linux"))]
        {
            assert_eq!(hide_capability(&xcb), HideCapability::None);
            assert_eq!(hide_capability(&wl), HideCapability::None);
            assert_eq!(hide_capability(&mac), HideCapability::None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_property_parsers_detect_minimized_state() {
        assert_eq!(imp::wm_state_is_iconic(&3u32.to_ne_bytes()), Some(true));
        assert_eq!(imp::wm_state_is_iconic(&1u32.to_ne_bytes()), Some(false));
        assert_eq!(imp::wm_state_is_iconic(&0u32.to_ne_bytes()), Some(false));
        assert_eq!(imp::wm_state_is_iconic(&[1, 2]), None);

        let mut atoms = Vec::new();
        atoms.extend_from_slice(&100u32.to_ne_bytes());
        atoms.extend_from_slice(&200u32.to_ne_bytes());
        assert!(imp::net_wm_state_has_hidden(&atoms, 200));
        assert!(!imp::net_wm_state_has_hidden(&atoms, 300));
        assert!(!imp::net_wm_state_has_hidden(&[], 200));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_window_id_accepts_xcb_and_xlib_only() {
        let xcb = RawWindowHandle::Xcb(raw_window_handle::XcbWindowHandle::new(
            NonZeroU32::new(77).unwrap(),
        ));
        assert_eq!(imp::x11_window_id(&xcb), Some(77));
        let xlib = RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(88));
        assert_eq!(imp::x11_window_id(&xlib), Some(88));
        let xlib_zero = RawWindowHandle::Xlib(raw_window_handle::XlibWindowHandle::new(0));
        assert_eq!(imp::x11_window_id(&xlib_zero), None);
        let wl = RawWindowHandle::Wayland(raw_window_handle::WaylandWindowHandle::new(
            NonNull::dangling(),
        ));
        assert_eq!(imp::x11_window_id(&wl), None);
    }
}
