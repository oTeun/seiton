//! Finding the programs Seiton works with (mpv, qBittorrent) for the setup helper (#291):
//! where they are installed, whether one is running, its version, and how to install it.
//!
//! The lookups only read the file system and the process list; nothing here installs or
//! changes anything.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A desktop program Seiton can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Program {
    Mpv,
    QBittorrent,
}

impl Program {
    /// The executable's file name without extension.
    pub fn exe_name(self) -> &'static str {
        match self {
            Program::Mpv => "mpv",
            Program::QBittorrent => "qbittorrent",
        }
    }

    /// The name shown to people.
    pub fn label(self) -> &'static str {
        match self {
            Program::Mpv => "mpv",
            Program::QBittorrent => "qBittorrent",
        }
    }

    /// The official download page.
    pub fn download_url(self) -> &'static str {
        match self {
            Program::Mpv => "https://mpv.io/installation/",
            Program::QBittorrent => "https://www.qbittorrent.org/download",
        }
    }

    /// The Flatpak application id (Linux).
    fn flatpak_id(self) -> &'static str {
        match self {
            Program::Mpv => "io.mpv.Mpv",
            Program::QBittorrent => "org.qbittorrent.qBittorrent",
        }
    }
}

/// Environment lookup, swapped out in tests.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn real_env(key: &str) -> Option<OsString> {
    std::env::var_os(key)
}

/// `name` with the platform's executable extension.
fn exe_file(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// The first `name` executable in a `PATH`-style list of directories.
pub fn find_in_path_list(name: &str, path_list: &std::ffi::OsStr) -> Option<PathBuf> {
    let file = exe_file(name);
    std::env::split_paths(path_list)
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

/// The `name` executable that `PATH` finds, as starting it by bare name would.
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    find_in_path_list(name, &std::env::var_os("PATH")?)
}

/// Where installers and package managers usually put `program`, most likely first. Pure apart
/// from `env`; the paths may not exist.
fn known_locations(program: Program, env: Env) -> Vec<PathBuf> {
    let var = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut v = Vec::new();
    if cfg!(windows) {
        let exe = exe_file(program.exe_name());
        let folder = match program {
            Program::Mpv => "mpv",
            Program::QBittorrent => "qBittorrent",
        };
        for base in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(b) = var(base) {
                v.push(b.join(folder).join(&exe));
            }
        }
        if let Some(local) = var("LOCALAPPDATA") {
            v.push(local.join("Programs").join(folder).join(&exe));
            // winget's links for portable packages.
            v.push(
                local
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join(&exe),
            );
        }
        if let Some(home) = var("USERPROFILE") {
            let scoop = var("SCOOP").unwrap_or_else(|| home.join("scoop"));
            v.push(
                scoop
                    .join("apps")
                    .join(program.exe_name())
                    .join("current")
                    .join(&exe),
            );
            v.push(scoop.join("shims").join(&exe));
            if program == Program::Mpv {
                // mpv for Windows is a zip people often unzip in place.
                v.push(home.join("mpv").join(&exe));
            }
        }
        if let Some(data) = var("ProgramData") {
            v.push(data.join("chocolatey").join("bin").join(&exe));
        }
        if program == Program::Mpv {
            v.push(PathBuf::from(r"C:\mpv").join(&exe));
        }
    } else if cfg!(target_os = "macos") {
        let app = match program {
            Program::Mpv => "/Applications/mpv.app/Contents/MacOS/mpv",
            Program::QBittorrent => "/Applications/qbittorrent.app/Contents/MacOS/qbittorrent",
        };
        v.push(PathBuf::from(app));
        for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
            v.push(Path::new(dir).join(program.exe_name()));
        }
    } else {
        for dir in ["/usr/bin", "/usr/local/bin", "/snap/bin"] {
            v.push(Path::new(dir).join(program.exe_name()));
        }
        v.push(Path::new("/var/lib/flatpak/exports/bin").join(program.flatpak_id()));
        if let Some(home) = var("HOME") {
            v.push(
                home.join(".local/share/flatpak/exports/bin")
                    .join(program.flatpak_id()),
            );
            v.push(home.join(".local/bin").join(program.exe_name()));
        }
    }
    v
}

/// Unzipped mpv folders in the Downloads folder (`Downloads\mpv-x86_64-...\mpv.exe`).
fn downloaded_mpv(env: Env) -> Vec<PathBuf> {
    let Some(home) = env("USERPROFILE").or_else(|| env("HOME")) else {
        return Vec::new();
    };
    let Ok(dir) = std::fs::read_dir(PathBuf::from(home).join("Downloads")) else {
        return Vec::new();
    };
    let exe = exe_file("mpv");
    let mut found: Vec<PathBuf> = dir
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("mpv")
        })
        .map(|e| e.path().join(&exe))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found
}

/// Installed copies of `program`: the one on `PATH` first, then the usual install places.
/// Only files that exist, without duplicates.
pub fn find(program: Program) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        let same = |q: &PathBuf| {
            if cfg!(windows) {
                q.to_string_lossy()
                    .eq_ignore_ascii_case(&p.to_string_lossy())
            } else {
                *q == p
            }
        };
        if p.is_file() && !out.iter().any(same) {
            out.push(p);
        }
    };
    if let Some(p) = find_on_path(program.exe_name()) {
        push(p);
    }
    for p in known_locations(program, &real_env) {
        push(p);
    }
    if program == Program::Mpv && cfg!(windows) {
        for p in downloaded_mpv(&real_env) {
            push(p);
        }
    }
    out
}

/// Whether `program` is running now; `None` where Seiton cannot tell.
pub fn is_running(program: Program) -> Option<bool> {
    running_impl(program.exe_name())
}

#[cfg(target_os = "linux")]
fn running_impl(name: &str) -> Option<bool> {
    let dir = std::fs::read_dir("/proc").ok()?;
    Some(dir.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
            && std::fs::read_to_string(e.path().join("comm"))
                .is_ok_and(|c| c.trim().eq_ignore_ascii_case(name))
    }))
}

#[cfg(windows)]
fn running_impl(name: &str) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let want = exe_file(name);
    // SAFETY: a process snapshot read with a correctly sized entry, closed before returning.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(&want) {
                found = true;
                break;
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        Some(found)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn running_impl(_name: &str) -> Option<bool> {
    None
}

/// The first line `exe --version` prints, or an empty string when it prints nothing
/// readable. Gives up after `timeout` (the file may not be the program it claims to be).
/// Blocking: call it off the UI thread.
pub fn version(exe: &Path, timeout: Duration) -> io::Result<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take();
    // Read on its own thread so a chatty program cannot fill the pipe and stall.
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(out) = stdout.as_mut() {
            use std::io::Read as _;
            let _ = out.take(64 * 1024).read_to_string(&mut s);
        }
        s
    });
    let started = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(String::new());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let text = reader.join().unwrap_or_default();
    Ok(first_line(&text))
}

/// The first non-empty line, trimmed.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

/// Start `exe` on its own, without waiting for it.
pub fn start(exe: &Path) -> io::Result<()> {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(|_| ())
}

/// A command that installs `program` with the system's package manager, when Seiton knows
/// one: winget on Windows, the distribution's manager on Linux (from `/etc/os-release`).
pub fn install_command(program: Program) -> Option<String> {
    if cfg!(windows) {
        return match program {
            Program::QBittorrent => Some("winget install qBittorrent.qBittorrent".into()),
            // mpv has no official winget package; the download page explains the builds.
            Program::Mpv => None,
        };
    }
    if cfg!(target_os = "macos") {
        return Some(match program {
            Program::Mpv => "brew install mpv".into(),
            Program::QBittorrent => "brew install --cask qbittorrent".into(),
        });
    }
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    linux_install_command(&release, program)
}

/// Pure: the install command for the distribution described by `os_release`.
pub fn linux_install_command(os_release: &str, program: Program) -> Option<String> {
    let mut ids = Vec::new();
    for line in os_release.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if matches!(k.trim(), "ID" | "ID_LIKE") {
            let v = v.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
            ids.extend(v.split_whitespace().map(str::to_string));
        }
    }
    let name = program.exe_name();
    let has = |id: &str| ids.iter().any(|i| i == id);
    let cmd = if has("debian") || has("ubuntu") {
        format!("sudo apt install {name}")
    } else if has("fedora") || has("rhel") {
        format!("sudo dnf install {name}")
    } else if has("arch") {
        format!("sudo pacman -S {name}")
    } else if has("opensuse") || has("suse") {
        format!("sudo zypper install {name}")
    } else if has("void") {
        format!("sudo xbps-install {name}")
    } else {
        format!("flatpak install flathub {}", program.flatpak_id())
    };
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_commands_follow_the_distribution() {
        let ubuntu = "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n";
        assert_eq!(
            linux_install_command(ubuntu, Program::Mpv).as_deref(),
            Some("sudo apt install mpv")
        );
        let mint = "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        assert_eq!(
            linux_install_command(mint, Program::QBittorrent).as_deref(),
            Some("sudo apt install qbittorrent")
        );
        let fedora = "ID=fedora\n";
        assert_eq!(
            linux_install_command(fedora, Program::Mpv).as_deref(),
            Some("sudo dnf install mpv")
        );
        let manjaro = "ID=manjaro\nID_LIKE=arch\n";
        assert_eq!(
            linux_install_command(manjaro, Program::Mpv).as_deref(),
            Some("sudo pacman -S mpv")
        );
        // Unknown distributions get Flathub.
        assert_eq!(
            linux_install_command("ID=nixos\n", Program::QBittorrent).as_deref(),
            Some("flatpak install flathub org.qbittorrent.qBittorrent")
        );
    }

    #[test]
    fn path_list_lookup() {
        let dir = std::env::temp_dir().join(format!("seiton-programs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(exe_file("seiton-test-tool"));
        std::fs::write(&exe, b"").unwrap();
        let list =
            std::env::join_paths([PathBuf::from("/nonexistent-seiton"), dir.clone()]).unwrap();
        assert_eq!(find_in_path_list("seiton-test-tool", &list), Some(exe));
        assert_eq!(find_in_path_list("seiton-missing-tool", &list), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn known_locations_use_the_environment() {
        let env = |k: &str| -> Option<OsString> {
            match k {
                "ProgramFiles" => Some(r"C:\Program Files".into()),
                "LOCALAPPDATA" => Some(r"C:\Users\a\AppData\Local".into()),
                "USERPROFILE" => Some(r"C:\Users\a".into()),
                "HOME" => Some("/home/a".into()),
                _ => None,
            }
        };
        let q = known_locations(Program::QBittorrent, &env);
        assert!(!q.is_empty());
        if cfg!(windows) {
            assert_eq!(
                q[0],
                PathBuf::from(r"C:\Program Files\qBittorrent\qbittorrent.exe")
            );
        } else if cfg!(target_os = "linux") {
            assert!(q.contains(&PathBuf::from(
                "/home/a/.local/share/flatpak/exports/bin/org.qbittorrent.qBittorrent"
            )));
        }
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(
            first_line("\n  mpv v0.39.0 Copyright\nbuilt on"),
            "mpv v0.39.0 Copyright"
        );
        assert_eq!(first_line(""), "");
    }
}
