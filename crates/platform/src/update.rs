//! In-app update install detection and OS-specific apply/relaunch (#362).
//!
//! Supported install kinds:
//! - Windows installer (`seiton-*-windows-x64-setup.exe`): runs Inno Setup silently with
//!   `/SILENT /SP- /relaunch=1` so Seiton reopens after replacing itself.
//! - Windows portable (`.zip` alongside a `portable` marker next to `seiton.exe`): extracts the
//!   archive, renames the running `seiton.exe` to `seiton.exe.old`, moves the new binary in, and
//!   relaunches after a short delay.
//! - Linux AppImage (`$APPIMAGE` env var): atomically replaces `$APPIMAGE`, marks it executable,
//!   and relaunches after a short delay.
//! - Anything else (`.deb`, tarball, macOS, dev builds): [`InstallKind::External`] (browser link).

use std::path::{Path, PathBuf};

/// How this Seiton binary was installed, which decides whether and how it can self-update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    WindowsInstaller,
    WindowsPortable,
    LinuxAppImage,
    External,
}

/// Pure install-kind classification (OS-parameterized for unit tests).
pub fn classify_install(
    os: &str,
    exe: &Path,
    portable_marker: bool,
    appimage: Option<&Path>,
    debug_build: bool,
) -> InstallKind {
    if debug_build {
        return InstallKind::External;
    }
    match os {
        "windows" => {
            if portable_marker {
                InstallKind::WindowsPortable
            } else if looks_like_cargo_target(exe) {
                InstallKind::External
            } else {
                InstallKind::WindowsInstaller
            }
        }
        "linux" => {
            if appimage.is_some() {
                InstallKind::LinuxAppImage
            } else {
                InstallKind::External
            }
        }
        _ => InstallKind::External,
    }
}

fn looks_like_cargo_target(exe: &Path) -> bool {
    let mut prev_target = false;
    for comp in exe.components() {
        let s = comp.as_os_str().to_string_lossy();
        if prev_target && (s.eq_ignore_ascii_case("debug") || s.eq_ignore_ascii_case("release")) {
            return true;
        }
        prev_target = s.eq_ignore_ascii_case("target");
    }
    false
}

/// Detect the install kind for the currently running Seiton process.
pub fn current_install_kind() -> InstallKind {
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::External;
    };
    let portable = exe.parent().is_some_and(|d| d.join("portable").is_file());
    let appimage = std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    classify_install(
        std::env::consts::OS,
        &exe,
        portable,
        appimage.as_deref(),
        cfg!(debug_assertions),
    )
}

/// Remove a leftover `seiton.exe.old` from a previous portable self-update (best effort).
pub fn cleanup_old_binary() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let old = old_exe_path(&exe);
        if old.exists() {
            let _ = std::fs::remove_file(&old);
        }
    }
}

#[cfg(any(windows, test))]
fn old_exe_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

/// Apply a verified update package for `kind` and schedule Seiton to relaunch.
/// On `Ok(())`, the caller should quit Seiton immediately so the new version can take over.
pub fn apply_update(
    kind: InstallKind,
    package: &Path,
    forward_args: &[String],
) -> Result<(), String> {
    match kind {
        InstallKind::WindowsInstaller => apply_windows_installer(package),
        InstallKind::WindowsPortable => apply_windows_portable(package, forward_args),
        InstallKind::LinuxAppImage => apply_linux_appimage(package, forward_args),
        InstallKind::External => {
            Err("In-app updates are not supported for this install type.".into())
        }
    }
}

#[cfg(windows)]
fn apply_windows_installer(package: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    Command::new(package)
        .args(["/SILENT", "/SP-", "/relaunch=1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start the installer: {e}"))
}

#[cfg(not(windows))]
fn apply_windows_installer(_package: &Path) -> Result<(), String> {
    Err("Windows installer updates only run on Windows.".into())
}

#[cfg(windows)]
fn apply_windows_portable(package: &Path, forward_args: &[String]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let exe =
        std::env::current_exe().map_err(|e| format!("Could not locate current executable: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "Current executable has no parent folder.".to_string())?;
    let staging = dir.join(".seiton-update-staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("Could not create update staging folder: {e}"))?;

    let status = Command::new("tar.exe")
        .arg("-xf")
        .arg(package)
        .arg("-C")
        .arg(&staging)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("Could not extract portable update: {e}")
        })?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("Could not extract portable update archive.".into());
    }

    let extracted_root = find_extracted_exe_dir(&staging).ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&staging);
        "Portable update archive did not contain seiton.exe.".to_string()
    })?;
    let new_exe = extracted_root.join("seiton.exe");
    let old_exe = old_exe_path(&exe);
    let _ = std::fs::remove_file(&old_exe);
    std::fs::rename(&exe, &old_exe).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("Could not move current seiton.exe aside: {e}")
    })?;
    if let Err(e) = std::fs::rename(&new_exe, &exe) {
        let _ = std::fs::rename(&old_exe, &exe);
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("Could not install new seiton.exe: {e}"));
    }
    for doc in ["LICENSE", "THIRD_PARTY_NOTICES.md", "README.md"] {
        let src = extracted_root.join(doc);
        if src.is_file() {
            let _ = std::fs::copy(&src, dir.join(doc));
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(package);

    // Relaunch after a ~1 s delay so this process can exit and release its single-instance pipe.
    let mut cmdline = format!(
        "ping -n 2 127.0.0.1 >NUL && start \"\" \"{}\"",
        exe.display()
    );
    for arg in forward_args {
        let escaped = arg.replace('"', "\"\"");
        cmdline.push_str(&format!(" \"{escaped}\""));
    }
    Command::new("cmd.exe")
        .args(["/C", &cmdline])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Updated, but could not relaunch Seiton: {e}"))
}

#[cfg(any(windows, test))]
fn find_extracted_exe_dir(staging: &Path) -> Option<PathBuf> {
    if staging.join("seiton.exe").is_file() {
        return Some(staging.to_path_buf());
    }
    for entry in std::fs::read_dir(staging).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() && p.join("seiton.exe").is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(not(windows))]
fn apply_windows_portable(_package: &Path, _forward_args: &[String]) -> Result<(), String> {
    Err("Windows portable updates only run on Windows.".into())
}

#[cfg(target_os = "linux")]
fn apply_linux_appimage(package: &Path, forward_args: &[String]) -> Result<(), String> {
    use std::process::{Command, Stdio};

    let target = std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "APPIMAGE path is not set.".to_string())?;
    replace_appimage_file(package, &target)?;

    // Relaunch after 1 s so this process can exit and drop the single-instance socket.
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "sleep 1; exec \"$@\"", "_"])
        .arg(&target)
        .args(forward_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Updated AppImage, but could not relaunch Seiton: {e}"))
}

#[cfg(any(target_os = "linux", test))]
fn replace_appimage_file(package: &Path, target: &Path) -> Result<(), String> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    let parent = target
        .parent()
        .ok_or_else(|| "AppImage has no parent folder.".to_string())?;
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Seiton.AppImage");
    let sibling = parent.join(format!(".{name}.new"));
    let _ = std::fs::remove_file(&sibling);
    // Copy to a sibling on the same filesystem so the final rename is atomic even when `package`
    // lives on a different mount (e.g. /tmp vs $HOME).
    std::fs::copy(package, &sibling).map_err(|e| {
        let _ = std::fs::remove_file(&sibling);
        format!("Could not stage new AppImage: {e}")
    })?;
    #[cfg(unix)]
    std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).map_err(|e| {
        let _ = std::fs::remove_file(&sibling);
        format!("Could not mark new AppImage executable: {e}")
    })?;
    std::fs::rename(&sibling, target).map_err(|e| {
        let _ = std::fs::remove_file(&sibling);
        format!("Could not replace AppImage: {e}")
    })?;
    let _ = std::fs::remove_file(package);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn apply_linux_appimage(_package: &Path, _forward_args: &[String]) -> Result<(), String> {
    Err("AppImage updates only run on Linux.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_install_kinds_per_os() {
        let win_exe = Path::new(r"C:\Users\me\AppData\Local\Programs\Seiton\seiton.exe");
        assert_eq!(
            classify_install("windows", win_exe, false, None, false),
            InstallKind::WindowsInstaller
        );
        assert_eq!(
            classify_install("windows", win_exe, true, None, false),
            InstallKind::WindowsPortable
        );
        assert_eq!(
            classify_install("windows", win_exe, false, None, true),
            InstallKind::External
        );
        let cargo_exe = Path::new("/repo/target/release/seiton.exe");
        assert_eq!(
            classify_install("windows", cargo_exe, false, None, false),
            InstallKind::External
        );
        let appimage = Path::new("/home/me/Apps/Seiton.AppImage");
        assert_eq!(
            classify_install(
                "linux",
                Path::new("/tmp/.mount/seiton"),
                false,
                Some(appimage),
                false
            ),
            InstallKind::LinuxAppImage
        );
        assert_eq!(
            classify_install("linux", Path::new("/usr/bin/seiton"), false, None, false),
            InstallKind::External
        );
        assert_eq!(
            classify_install(
                "macos",
                Path::new("/Applications/Seiton.app/seiton"),
                false,
                None,
                false
            ),
            InstallKind::External
        );
    }

    #[test]
    fn old_exe_and_portable_staging_paths() {
        assert_eq!(
            old_exe_path(Path::new("/dir/seiton.exe")),
            PathBuf::from("/dir/seiton.exe.old")
        );
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("seiton-0.3.1-windows-x64-portable");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("seiton.exe"), b"exe").unwrap();
        assert_eq!(find_extracted_exe_dir(tmp.path()), Some(sub));
    }

    #[test]
    fn replaces_appimage_atomically_and_sets_executable() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("downloaded.AppImage");
        let target = tmp.path().join("Seiton.AppImage");
        std::fs::write(&target, b"old").unwrap();
        std::fs::write(&pkg, b"new-bytes").unwrap();
        replace_appimage_file(&pkg, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new-bytes");
        assert!(!pkg.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }
}
