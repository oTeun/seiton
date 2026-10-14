//! Desktop integration: native notifications (SHELL-04) and opening folders (LIBR-04).
//!
//! A notification may carry an action id (SYNC-11 "retry:<id>", AIR-06 "anime:<id>"); a click
//! on it (or on its button) is reported on [`notification_clicks`] with that id, so the app
//! can route it. Plain notifications report `None` (just show the window).

use std::path::Path;
use std::sync::OnceLock;

type Clicks = (
    async_channel::Sender<Option<String>>,
    async_channel::Receiver<Option<String>>,
);

/// Clicks on our notifications. Created on first use; the app drains it.
fn clicks() -> &'static Clicks {
    static CLICKS: OnceLock<Clicks> = OnceLock::new();
    CLICKS.get_or_init(async_channel::unbounded)
}

/// Receives one message per notification click: the notification's action id, if any.
/// (Windows and Linux report clicks; macOS never sends.)
pub fn notification_clicks() -> async_channel::Receiver<Option<String>> {
    clicks().1.clone()
}

/// Show a desktop notification. Errors are logged, never fatal.
pub fn notify(title: &str, body: &str) {
    if let Err(e) = imp::notify(title, body, None) {
        tracing::warn!("notification failed: {e}");
    }
}

/// A notification whose click (or its `button`) reports `action` on [`notification_clicks`].
pub fn notify_with_action(title: &str, body: &str, button: &str, action: &str) {
    if let Err(e) = imp::notify(title, body, Some((button, action))) {
        tracing::warn!("notification failed: {e}");
    }
}
/// A blocking error message box (Windows); elsewhere the message only goes to stderr.
pub fn error_box(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (title, message) = (wide(title), wide(message));
        // SAFETY: NUL-terminated wide strings that outlive the call; no owner window.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = (title, message);
}

#[cfg(windows)]
mod imp {
    use tauri_winrt_notification::Toast;

    /// AppUserModelID toasts are sent as. Unpackaged apps name themselves by registering it
    /// under HKCU\Software\Classes\AppUserModelId (otherwise Windows shows the raw id).
    const APP_ID: &str = "Seiton.Seiton";

    fn register_app_id() {
        use std::sync::Once;
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegSetValueExW,
        };
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
            let key = wide(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
            let mut hkey: HKEY = std::ptr::null_mut();
            // SAFETY: valid NUL-terminated wide strings and out-pointers; the key is closed below.
            unsafe {
                if RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    std::ptr::null(),
                    &mut hkey,
                    std::ptr::null_mut(),
                ) != 0
                {
                    tracing::debug!("could not register the notification app id");
                    return;
                }
                let name = wide("DisplayName");
                let value = wide("Seiton");
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                );
                RegCloseKey(hkey);
            }
        });
    }

    pub fn notify(title: &str, body: &str, action: Option<(&str, &str)>) -> Result<(), String> {
        register_app_id();
        let tx = super::clicks().0.clone();
        let default = action.map(|(_, a)| a.to_owned());
        let mut toast = Toast::new(APP_ID).title(title).text1(body);
        if let Some((button, action)) = action {
            toast = toast.add_button(button, action);
        }
        toast
            .on_activated(move |arg| {
                // A click on the body has no argument: it means the toast's own action.
                let _ = tx.try_send(arg.or_else(|| default.clone()));
                Ok(())
            })
            .show()
            .map_err(|e| e.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub fn notify(title: &str, body: &str, action: Option<(&str, &str)>) -> Result<(), String> {
        let mut n = notify_rust::Notification::new();
        // `seiton` is the packaged desktop entry and icon name (packaging/linux), which also
        // matches the window's app id; servers use it for the icon and notification grouping.
        n.appname("Seiton")
            .summary(title)
            .body(body)
            .icon("seiton")
            .hint(notify_rust::Hint::DesktopEntry("seiton".into()));
        if let Some((button, id)) = action {
            n.action("default", button);
            n.action(id, button);
        }
        let handle = n.show().map_err(|e| e.to_string())?;
        if let Some((_, id)) = action {
            let id = id.to_owned();
            let tx = super::clicks().0.clone();
            // Blocks until the notification is acted on or closed.
            std::thread::spawn(move || {
                handle.wait_for_action(|a| {
                    if a != "__closed" {
                        let _ = tx.try_send(Some(id));
                    }
                })
            });
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn notify(title: &str, body: &str, _action: Option<(&str, &str)>) -> Result<(), String> {
        notify_rust::Notification::new()
            .appname("Seiton")
            .summary(title)
            .body(body)
            .show()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Open a folder (or reveal a file) in the system file manager.
pub fn open_path(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        if path.is_file() {
            c.arg(format!("/select,{}", path.display()));
        } else {
            c.arg(path);
        }
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        if path.is_file() {
            c.arg("-R");
        }
        c.arg(path);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        });
        c
    };
    cmd.spawn().map(|_| ())
}
