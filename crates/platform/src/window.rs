//! Native window visibility for close/minimize-to-tray (SHELL-08). gpui's app-level hide is a
//! no-op on Windows, so the window is shown/hidden through its raw handle.

use raw_window_handle::RawWindowHandle;

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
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
}

#[cfg(not(windows))]
mod imp {
    pub fn hide(_h: &super::RawWindowHandle) {}
    pub fn show(_h: &super::RawWindowHandle) {}
    pub fn is_minimized(_h: &super::RawWindowHandle) -> bool {
        false
    }
}

/// Whether hiding to the tray is supported (a tray exists to bring the window back).
pub const CAN_HIDE: bool = cfg!(windows);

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
