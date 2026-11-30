//! Finding an installed torrent client's executable (#285, TOR-13), so Seiton can start it when
//! a download needs it and the user typed no path in Settings > Torrents > Clients.
//!
//! Windows: the "App Paths" registry entry (current user, then machine), then the Program Files
//! folders, then `PATH`. Elsewhere: `PATH`. The search over candidates is pure and takes the
//! file check as a parameter, so it is tested without touching the system.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// A torrent client with a Web API Seiton can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TorrentClient {
    QBittorrent,
    Transmission,
}

impl TorrentClient {
    /// Executable names, the preferred one first.
    pub fn exe_names(self, windows: bool) -> &'static [&'static str] {
        match (self, windows) {
            (TorrentClient::QBittorrent, true) => &["qbittorrent.exe"],
            (TorrentClient::QBittorrent, false) => &["qbittorrent"],
            (TorrentClient::Transmission, true) => &["transmission-qt.exe"],
            (TorrentClient::Transmission, false) => &["transmission-qt", "transmission-gtk"],
        }
    }

    /// The installer's folder under Program Files (Windows).
    fn program_dir(self) -> &'static str {
        match self {
            TorrentClient::QBittorrent => "qBittorrent",
            TorrentClient::Transmission => "Transmission",
        }
    }
}

/// The client's executable, if one is installed where Seiton looks. Reads the registry or
/// the file system: call it when needed, not on every frame.
pub fn find(client: TorrentClient) -> Option<PathBuf> {
    let windows = cfg!(windows);
    let names = client.exe_names(windows);
    #[cfg(windows)]
    {
        if let Some(p) = names.iter().find_map(|n| imp::app_path(n)) {
            return Some(p);
        }
    }
    let dirs = if windows {
        program_files_dirs(
            client,
            std::env::var_os("ProgramFiles").as_deref(),
            std::env::var_os("ProgramFiles(x86)").as_deref(),
        )
    } else {
        Vec::new()
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    // A relative `PATH` entry would depend on the working directory: never start that.
    let on_path = std::env::split_paths(&path).filter(|d| d.is_absolute());
    search(dirs.into_iter().chain(on_path), names, Path::is_file)
}

/// `<Program Files>\<client>` and the x86 one (Windows installers), skipping unset values.
pub fn program_files_dirs(
    client: TorrentClient,
    program_files: Option<&OsStr>,
    program_files_x86: Option<&OsStr>,
) -> Vec<PathBuf> {
    [program_files, program_files_x86]
        .into_iter()
        .flatten()
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(client.program_dir()))
        .collect()
}

/// The first `dir/name` that `is_file` accepts: every directory for the preferred name first.
pub fn search(
    dirs: impl IntoIterator<Item = PathBuf>,
    names: &[&str],
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|d| !d.as_os_str().is_empty())
        .collect();
    names
        .iter()
        .flat_map(|n| dirs.iter().map(move |d| d.join(n)))
        .find(|p| is_file(p))
}

/// The path in an App Paths default value: trimmed, without NULs, and for a quoted path only
/// what is inside the quotes (some installers write `"C:\...\app.exe" --arguments`).
pub fn registry_path(raw: &str) -> Option<PathBuf> {
    let s = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let s = match s.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or_default(),
        None => s,
    }
    .trim();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// `%NAME%` replaced by the environment variable `var` returns, as Windows expands a
/// `REG_EXPAND_SZ` value (`%ProgramFiles%\qBittorrent\qbittorrent.exe`). Unknown names and a
/// lone `%` stay as written.
pub fn expand_env(s: &str, var: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match Some(name).filter(|n| !n.is_empty()).and_then(&var) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + end + 2]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_EXPAND_SZ, REG_SZ,
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// `SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\<exe>` (default value), current
    /// user first, when it names an existing file.
    pub fn app_path(exe: &str) -> Option<PathBuf> {
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .find_map(|root| read(root, exe))
            .filter(|p| p.is_file())
    }

    fn read(root: HKEY, exe: &str) -> Option<PathBuf> {
        let key = wide(&format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"
        ));
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated key name and out-pointer.
        let rc = unsafe { RegOpenKeyExW(root, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) };
        if rc != 0 {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = 0u32;
        let mut kind = 0u32;
        let mut rc = ERROR_MORE_DATA;
        // A longer value says its size: ask once more with room for it.
        for _ in 0..2 {
            if rc != ERROR_MORE_DATA {
                break;
            }
            if (len as usize) > buf.len() * 2 {
                buf = vec![0u16; (len as usize).div_ceil(2)];
            }
            len = (buf.len() * 2) as u32;
            // SAFETY: `hkey` is open; a null name reads the default value into `buf`, whose
            // size in bytes is `len`.
            rc = unsafe {
                RegQueryValueExW(
                    hkey,
                    std::ptr::null(),
                    std::ptr::null(),
                    &mut kind,
                    buf.as_mut_ptr().cast(),
                    &mut len,
                )
            };
        }
        // SAFETY: opened above, closed once on every path.
        unsafe { RegCloseKey(hkey) };
        if rc != 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
            return None;
        }
        // The value need not end in a NUL: stop at the first one or at its size.
        let n = (len as usize / 2).min(buf.len());
        let n = buf[..n].iter().position(|&c| c == 0).unwrap_or(n);
        let mut value = String::from_utf16_lossy(&buf[..n]);
        if kind == REG_EXPAND_SZ {
            value = super::expand_env(&value, |name| std::env::var(name).ok());
        }
        super::registry_path(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_files_folders_come_first_and_unset_ones_are_skipped() {
        let dirs = program_files_dirs(
            TorrentClient::QBittorrent,
            Some(OsStr::new("C:\\Program Files")),
            Some(OsStr::new("")),
        );
        assert_eq!(dirs, [Path::new("C:\\Program Files").join("qBittorrent")]);
        assert!(program_files_dirs(TorrentClient::Transmission, None, None).is_empty());
    }

    #[test]
    fn search_prefers_the_first_name_then_the_first_directory() {
        let dirs = || vec![PathBuf::from("/a"), PathBuf::new(), PathBuf::from("/b")];
        let names = TorrentClient::Transmission.exe_names(false);
        // Only the GTK client in /a, the Qt one in /b: the Qt one wins.
        let found = search(dirs(), names, |p| {
            p == Path::new("/a/transmission-gtk") || p == Path::new("/b/transmission-qt")
        });
        assert_eq!(found, Some(PathBuf::from("/b/transmission-qt")));
        let found = search(dirs(), names, |p| p == Path::new("/a/transmission-gtk"));
        assert_eq!(found, Some(PathBuf::from("/a/transmission-gtk")));
        assert_eq!(search(dirs(), names, |_| false), None);
        // An empty PATH entry is not the current directory.
        let found = search(dirs(), &["qbittorrent"], |p| p == Path::new("qbittorrent"));
        assert_eq!(found, None);
    }

    #[test]
    fn names_follow_the_platform() {
        assert_eq!(
            TorrentClient::QBittorrent.exe_names(true),
            ["qbittorrent.exe"]
        );
        assert_eq!(TorrentClient::QBittorrent.exe_names(false), ["qbittorrent"]);
        assert_eq!(
            TorrentClient::Transmission.exe_names(true),
            ["transmission-qt.exe"]
        );
    }

    #[test]
    fn registry_values_lose_quotes_and_nuls() {
        let p = "C:\\Program Files\\qBittorrent\\qbittorrent.exe";
        assert_eq!(registry_path(&format!("\"{p}\"\0")), Some(PathBuf::from(p)));
        assert_eq!(registry_path(&format!(" {p}\0\0")), Some(PathBuf::from(p)));
        assert_eq!(registry_path("\0"), None);
        assert_eq!(registry_path("\"\""), None);
        // A quoted path with arguments after it: only the path.
        assert_eq!(
            registry_path(&format!("\"{p}\" --profile=x\0")),
            Some(PathBuf::from(p))
        );
    }

    #[test]
    fn expandable_registry_values_use_the_environment() {
        let var = |n: &str| (n == "ProgramFiles").then(|| "C:\\Program Files".to_string());
        assert_eq!(
            expand_env("%ProgramFiles%\\qBittorrent\\qbittorrent.exe", var),
            "C:\\Program Files\\qBittorrent\\qbittorrent.exe"
        );
        // Unknown names, an empty name and a lone % stay as written.
        assert_eq!(expand_env("%Nope%\\a%b", var), "%Nope%\\a%b");
        assert_eq!(
            expand_env("100%% %ProgramFiles%", var),
            "100%% C:\\Program Files"
        );
        assert_eq!(expand_env("plain", var), "plain");
    }
}
