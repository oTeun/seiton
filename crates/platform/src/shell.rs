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
///
/// Goes through the shell's own "open folder" so a replacement file manager set as the
/// default (File Pilot, Directory Opus, ...) is used instead of always Explorer (#121).
pub fn open_path(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        win::open_path(path)
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("open");
        if path.is_file() {
            c.arg("-R");
        }
        c.arg(path).spawn().map(|_| ())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(if path.is_file() {
                path.parent().unwrap_or(path)
            } else {
                path
            })
            .spawn()
            .map(|_| ())
    }
}

/// `path` as the shell expects it: backslashes, and no `\\?\` verbatim prefix (which
/// `canonicalize` adds and the item-id functions reject).
#[cfg(any(windows, test))]
fn shell_path(path: &str) -> String {
    let path = path.replace('/', "\\");
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path
    }
}

#[cfg(windows)]
mod win {
    use std::path::Path;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        ILCreateFromPathW, ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
        SHOpenFolderAndSelectItems, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Checks the path here so the caller can report a missing folder, then hands the shell
    /// call to a short-lived thread: shell handlers may block, and they want their own
    /// single-threaded COM apartment.
    pub fn open_path(path: &Path) -> std::io::Result<()> {
        if !path.exists() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let is_file = path.is_file();
        let path = super::shell_path(&path.to_string_lossy());
        std::thread::Builder::new()
            .name("open-path".into())
            .spawn(move || {
                // SAFETY: plain COM init for this thread, balanced below when it succeeded.
                let hr = unsafe {
                    CoInitializeEx(
                        std::ptr::null(),
                        (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                    )
                };
                let result = if is_file {
                    reveal(&path).or_else(|e| {
                        tracing::debug!("reveal failed ({e}), opening the parent instead");
                        let parent = Path::new(&path).parent().map(|p| p.to_string_lossy());
                        open(parent.as_deref().unwrap_or(&path))
                    })
                } else {
                    open(&path)
                };
                if let Err(e) = result {
                    tracing::warn!("could not open {path} in the file manager: {e}");
                }
                if hr >= 0 {
                    // SAFETY: matches the successful CoInitializeEx above.
                    unsafe { CoUninitialize() };
                }
            })
            .map(|_| ())
    }

    /// Open a folder with its default verb, as a double-click in the shell would.
    fn open(folder: &str) -> std::io::Result<()> {
        let file = wide(folder);
        // SAFETY: all-zero is a valid SHELLEXECUTEINFOW (null pointers, no flags).
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        // NOASYNC: this thread uninitializes COM and exits right after, so let the shell
        // finish first. NO_UI: no error dialog from a background thread; we log instead.
        info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpFile = file.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: `info` is initialized and `file` (NUL-terminated) outlives the call; a null
        // verb means the default verb.
        if unsafe { ShellExecuteExW(&mut info) } != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    /// Open the file's folder with the file selected. Replacement file managers hook this
    /// call; without one it opens Explorer.
    fn reveal(file: &str) -> std::io::Result<()> {
        let wide = wide(file);
        // SAFETY: NUL-terminated wide string; the returned id list is freed below.
        let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
        if pidl.is_null() {
            return Err(std::io::Error::other("ILCreateFromPath failed"));
        }
        // SAFETY: `pidl` is a valid absolute id list; with no children it selects the item
        // itself in its parent folder.
        let hr = unsafe {
            let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
            ILFree(pidl);
            hr
        };
        if hr >= 0 {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(hr))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shell_path;

    #[test]
    fn shell_path_drops_verbatim_prefix() {
        assert_eq!(shell_path(r"\\?\D:\Anime\Show"), r"D:\Anime\Show");
        assert_eq!(shell_path(r"\\?\UNC\nas\anime\Show"), r"\\nas\anime\Show");
        assert_eq!(shell_path(r"D:\Anime\Show"), r"D:\Anime\Show");
        assert_eq!(shell_path(r"\\nas\anime"), r"\\nas\anime");
    }

    #[test]
    fn shell_path_uses_backslashes() {
        assert_eq!(shell_path("D:/Anime/Show/01.mkv"), r"D:\Anime\Show\01.mkv");
    }
}
