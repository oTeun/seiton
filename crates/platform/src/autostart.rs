//! Start Seiton at login (SHELL-09): the `HKCU\...\Run` value on Windows, an XDG autostart
//! `.desktop` file on Linux, a LaunchAgent plist on macOS. The text of each entry is built by
//! pure, tested functions; only [`set_enabled`] / [`is_enabled`] touch the system.

use std::path::{Path, PathBuf};

/// Name of the Run value / autostart file.
pub const ENTRY_NAME: &str = "Seiton";
/// macOS LaunchAgent label.
pub const LAUNCH_AGENT_LABEL: &str = "io.github.oteun.seiton";

/// Quote one argument for a Windows command line (CommandLineToArgvW rules).
fn quote_windows(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// The Run value: the quoted executable followed by its arguments.
pub fn windows_command(exe: &Path, args: &[String]) -> String {
    let mut parts = vec![format!("\"{}\"", exe.display())];
    parts.extend(args.iter().map(|a| quote_windows(a)));
    parts.join(" ")
}

/// Quote one argument for a desktop entry `Exec=` line.
fn quote_exec(arg: &str) -> String {
    let plain = arg
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@".contains(c));
    if plain && !arg.is_empty() {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    for c in arg.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    // `%` is a field code in Exec lines.
    out.replace('%', "%%")
}

/// XDG autostart file contents.
pub fn desktop_entry(exe: &Path, args: &[String]) -> String {
    let mut exec = vec![quote_exec(&exe.to_string_lossy())];
    exec.extend(args.iter().map(|a| quote_exec(a)));
    format!(
        "[Desktop Entry]\nType=Application\nName={ENTRY_NAME}\nComment=Anime tracker\n\
         Exec={}\nIcon=seiton\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec.join(" ")
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// macOS LaunchAgent plist contents.
pub fn launch_agent_plist(exe: &Path, args: &[String]) -> String {
    let mut program = format!(
        "    <string>{}</string>\n",
        xml_escape(&exe.to_string_lossy())
    );
    for a in args {
        program.push_str(&format!("    <string>{}</string>\n", xml_escape(a)));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{LAUNCH_AGENT_LABEL}</string>\n\
         \x20 <key>ProgramArguments</key>\n  <array>\n{program}  </array>\n\
         \x20 <key>RunAtLoad</key>\n  <true/>\n</dict>\n</plist>\n"
    )
}

/// `$XDG_CONFIG_HOME/autostart/seiton.desktop`, falling back to `~/.config`.
pub fn xdg_autostart_path(config_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let base = config_home
        .filter(|p| p.has_root())
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".config")))?;
    Some(base.join("autostart").join("seiton.desktop"))
}

/// `~/Library/LaunchAgents/<label>.plist`.
pub fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
}

/// The program a login entry should start. Inside an AppImage the running executable lives in
/// a temporary mount (`/tmp/.mount_*`) that is gone after logout, so the entry points at the
/// `.AppImage` file itself (the runtime exports its path as `$APPIMAGE`).
pub fn login_program(current_exe: PathBuf, appimage: Option<&Path>) -> PathBuf {
    match appimage {
        Some(image) if cfg!(target_os = "linux") && image.is_absolute() => image.to_path_buf(),
        _ => current_exe,
    }
}

/// Register (or unregister) Seiton to start at login with `args`, pointing at the running
/// executable (or its AppImage). Re-registering refreshes the path after the exe moved.
pub fn set_enabled(enabled: bool, args: &[String]) -> std::io::Result<()> {
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let exe = login_program(std::env::current_exe()?, appimage.as_deref());
    imp::set(enabled, &exe, args)
}

/// Whether a login entry exists.
pub fn is_enabled() -> bool {
    imp::get()
}

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn open(access: u32) -> std::io::Result<HKEY> {
        let key = wide(RUN_KEY);
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: valid NUL-terminated key name and out-pointer.
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, access, &mut hkey) };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc as i32));
        }
        Ok(hkey)
    }

    pub fn set(enabled: bool, exe: &Path, args: &[String]) -> std::io::Result<()> {
        let hkey = open(KEY_SET_VALUE)?;
        let name = wide(super::ENTRY_NAME);
        // SAFETY: `hkey` is open; strings are NUL-terminated wide strings that outlive the call.
        let rc = unsafe {
            let rc = if enabled {
                let value = wide(&super::windows_command(exe, args));
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            } else {
                match RegDeleteValueW(hkey, name.as_ptr()) {
                    ERROR_FILE_NOT_FOUND => 0,
                    rc => rc,
                }
            };
            RegCloseKey(hkey);
            rc
        };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc as i32));
        }
        Ok(())
    }

    pub fn get() -> bool {
        let Ok(hkey) = open(KEY_QUERY_VALUE) else {
            return false;
        };
        let name = wide(super::ENTRY_NAME);
        // SAFETY: `hkey` is open; null data pointers only ask whether the value exists.
        unsafe {
            let rc = RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            RegCloseKey(hkey);
            rc == 0
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    fn home() -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }

    fn entry_path() -> Option<PathBuf> {
        if cfg!(target_os = "macos") {
            home().map(|h| super::launch_agent_path(&h))
        } else {
            let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            super::xdg_autostart_path(config.as_deref(), home().as_deref())
        }
    }

    pub fn set(enabled: bool, exe: &Path, args: &[String]) -> std::io::Result<()> {
        let path = entry_path().ok_or_else(|| std::io::Error::other("home folder not found"))?;
        if !enabled {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                r => r,
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = if cfg!(target_os = "macos") {
            super::launch_agent_plist(exe, args)
        } else {
            super::desktop_entry(exe, args)
        };
        std::fs::write(path, text)
    }

    pub fn get() -> bool {
        entry_path().is_some_and(|p| p.exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_command_quotes_paths_and_args() {
        let exe = Path::new(r"C:\Program Files\Seiton\seiton.exe");
        assert_eq!(
            windows_command(exe, &[]),
            r#""C:\Program Files\Seiton\seiton.exe""#
        );
        let args = ["--data-dir".to_string(), r"D:\My Anime\".to_string()];
        assert_eq!(
            windows_command(exe, &args),
            r#""C:\Program Files\Seiton\seiton.exe" --data-dir "D:\My Anime\\""#
        );
        assert_eq!(quote_windows(r#"a"b"#), r#""a\"b""#);
    }

    #[test]
    fn desktop_entry_escapes_exec() {
        let text = desktop_entry(
            Path::new("/opt/Seiton App/seiton"),
            &["--data-dir".into(), "/home/me/100%".into()],
        );
        assert!(text.starts_with("[Desktop Entry]\n"));
        assert!(text.contains("Exec=\"/opt/Seiton App/seiton\" --data-dir \"/home/me/100%%\"\n"));
        assert!(text.contains("Name=Seiton\n"));
        assert!(text.contains("Icon=seiton\n"));
    }

    #[test]
    fn login_program_prefers_the_appimage_on_linux() {
        let exe = PathBuf::from("/tmp/.mount_SeitonAbc/usr/bin/seiton");
        let image = Path::new("/home/me/Apps/Seiton-x86_64.AppImage");
        let expected = if cfg!(target_os = "linux") {
            image.to_path_buf()
        } else {
            exe.clone()
        };
        assert_eq!(login_program(exe.clone(), Some(image)), expected);
        assert_eq!(login_program(exe.clone(), None), exe);
        // A relative $APPIMAGE is not something the runtime sets; keep the real exe.
        assert_eq!(
            login_program(exe.clone(), Some(Path::new("Seiton.AppImage"))),
            exe
        );
    }

    #[test]
    fn plist_lists_program_arguments() {
        let text = launch_agent_plist(
            Path::new("/Applications/Seiton.app/seiton"),
            &["-x&".into()],
        );
        assert!(text.contains("<string>io.github.oteun.seiton</string>"));
        assert!(text.contains("<string>/Applications/Seiton.app/seiton</string>"));
        assert!(text.contains("<string>-x&amp;</string>"));
        assert!(text.contains("<key>RunAtLoad</key>\n  <true/>"));
    }

    #[test]
    fn autostart_paths() {
        assert_eq!(
            xdg_autostart_path(Some(Path::new("/cfg")), Some(Path::new("/home/me"))),
            Some(PathBuf::from("/cfg/autostart/seiton.desktop"))
        );
        // A relative XDG_CONFIG_HOME is invalid per spec and ignored.
        assert_eq!(
            xdg_autostart_path(Some(Path::new("rel")), Some(Path::new("/home/me"))),
            Some(Path::new("/home/me").join(".config/autostart/seiton.desktop"))
        );
        assert_eq!(xdg_autostart_path(None, None), None);
        assert!(
            launch_agent_path(Path::new("/Users/me")).ends_with(Path::new(
                "Library/LaunchAgents/io.github.oteun.seiton.plist"
            ))
        );
    }
}
