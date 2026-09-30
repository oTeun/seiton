//! Desktop integration: native notifications (SHELL-04) and opening folders (LIBR-04).

use std::path::Path;

/// Show a desktop notification. Errors are logged, never fatal.
pub fn notify(title: &str, body: &str) {
    let result = notify_rust::Notification::new()
        .appname("Seiton")
        .summary(title)
        .body(body)
        .show();
    if let Err(e) = result {
        tracing::warn!("notification failed: {e}");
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
