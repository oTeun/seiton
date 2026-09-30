//! Desktop integration: native notifications (SHELL-04) and opening folders (LIBR-04).

use std::path::Path;
use std::sync::OnceLock;

/// Clicks on our notifications (SHELL-04 "click focuses the window"). Created on first use;
/// the app drains it and brings the window forward.
fn clicks() -> &'static (async_channel::Sender<()>, async_channel::Receiver<()>) {
    static CLICKS: OnceLock<(async_channel::Sender<()>, async_channel::Receiver<()>)> =
        OnceLock::new();
    CLICKS.get_or_init(async_channel::unbounded)
}

/// Receives one message per notification click (Windows; other platforms never send).
pub fn notification_clicks() -> async_channel::Receiver<()> {
    clicks().1.clone()
}

/// Show a desktop notification. Errors are logged, never fatal.
pub fn notify(title: &str, body: &str) {
    if let Err(e) = imp::notify(title, body) {
        tracing::warn!("notification failed: {e}");
    }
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

    pub fn notify(title: &str, body: &str) -> Result<(), String> {
        register_app_id();
        let tx = super::clicks().0.clone();
        Toast::new(APP_ID)
            .title(title)
            .text1(body)
            .on_activated(move |_| {
                let _ = tx.try_send(());
                Ok(())
            })
            .show()
            .map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn notify(title: &str, body: &str) -> Result<(), String> {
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
