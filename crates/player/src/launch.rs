//! Starting mpv (DET-17, LIBR-04/09) and adding `input-ipc-server` to `mpv.conf` for mpv
//! started elsewhere (DET-18).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::mpv::ipc_path;

/// Launch options (from `MpvSettings`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchConfig {
    /// mpv executable; `None` = `mpv` from PATH.
    pub executable: Option<PathBuf>,
    /// IPC pipe/socket name.
    pub ipc_name: String,
    pub extra_args: Vec<String>,
}

/// Command line for playing `file`, from `start` seconds when resuming (#146). Exposed for tests
/// and logging.
pub fn command_line(cfg: &LaunchConfig, file: &Path, start: Option<f64>) -> (PathBuf, Vec<String>) {
    let exe = cfg
        .executable
        .clone()
        .unwrap_or_else(|| PathBuf::from("mpv"));
    let mut args = vec![format!("--input-ipc-server={}", ipc_path(&cfg.ipc_name))];
    args.extend(cfg.extra_args.iter().cloned());
    // After the user's arguments, so the resume position wins over a `--start` of theirs.
    if let Some(s) = start.filter(|s| s.is_finite() && *s > 0.0) {
        args.push(format!("--start={s:.1}"));
    }
    args.push("--".into());
    args.push(file.to_string_lossy().into_owned());
    (exe, args)
}

/// Where a file opened in a running mpv starts: at `start` when resuming, else where the user's
/// own `--start` says, else at the beginning.
pub fn start_position(cfg: &LaunchConfig, start: Option<f64>) -> f64 {
    let theirs = || {
        let values = cfg.extra_args.iter().rev();
        values
            .filter_map(|a| a.strip_prefix("--start="))
            .find_map(|v| v.parse().ok())
    };
    start
        .or_else(theirs)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(0.0)
}

/// Start mpv on `file` without waiting for it, from `start` seconds when resuming.
pub fn play(cfg: &LaunchConfig, file: &Path, start: Option<f64>) -> io::Result<()> {
    let (exe, args) = command_line(cfg, file, start);
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS: no console window for mpv's stdio.
        cmd.creation_flags(0x0000_0008);
    }
    cmd.spawn().map(|_| ())
}

/// Candidate `mpv.conf` locations, most specific first: `portable_config` next to the executable,
/// then the per-user config dir (`%APPDATA%\mpv` on Windows, `$XDG_CONFIG_HOME/mpv` or
/// `~/.config/mpv` elsewhere).
pub fn config_candidates(executable: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = executable.and_then(Path::parent) {
        v.push(dir.join("portable_config").join("mpv.conf"));
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        v.push(PathBuf::from(appdata).join("mpv").join("mpv.conf"));
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        if let Some(b) = base {
            v.push(b.join("mpv").join("mpv.conf"));
        }
    }
    v
}

/// The config file to edit: an existing candidate, else the user config dir one.
pub fn config_path(executable: Option<&Path>) -> Option<PathBuf> {
    let c = config_candidates(executable);
    c.iter()
        .find(|p| p.exists())
        .cloned()
        .or_else(|| c.last().cloned())
}

/// Result of [`ensure_ipc_server`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfResult {
    /// The line was already there.
    AlreadyConfigured,
    /// Added; the previous file (if any) was copied to `backup`.
    Added { backup: Option<PathBuf> },
}

/// Pure: `mpv.conf` text with `input-ipc-server=<path>`; `None` when an active
/// `input-ipc-server` line already exists (any value is respected).
pub fn with_ipc_server(conf: &str, path: &str) -> Option<String> {
    let has = conf.lines().any(|l| {
        let l = l.trim();
        !l.starts_with('#')
            && l.split('=')
                .next()
                .is_some_and(|k| k.trim() == "input-ipc-server")
    });
    if has {
        return None;
    }
    let mut out = conf.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("# Added by Seiton: lets Seiton see what mpv is playing.\n");
    out.push_str(&format!("input-ipc-server={path}\n"));
    Some(out)
}

/// Add `input-ipc-server` to `mpv.conf` at `conf_path` (backup first, create if missing).
pub fn ensure_ipc_server(conf_path: &Path, ipc_name: &str) -> io::Result<ConfResult> {
    let current = match std::fs::read_to_string(conf_path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let Some(new) = with_ipc_server(current.as_deref().unwrap_or(""), &ipc_path(ipc_name)) else {
        return Ok(ConfResult::AlreadyConfigured);
    };
    if let Some(dir) = conf_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let backup = if current.is_some() {
        let b = conf_path.with_extension("conf.seiton-backup");
        std::fs::copy(conf_path, &b)?;
        Some(b)
    } else {
        None
    };
    std::fs::write(conf_path, new)?;
    Ok(ConfResult::Added { backup })
}

/// The key of an active (not commented-out) `mpv.conf` line, and its value.
fn conf_option(line: &str) -> Option<(&str, &str)> {
    let l = line.trim();
    if l.starts_with('#') {
        return None;
    }
    let (k, v) = l.split_once('=')?;
    Some((k.trim(), v.trim().trim_matches('"')))
}

/// Pure: the pipe or socket the `input-ipc-server` lines of `conf` set (mpv takes the last
/// one), or `None` when there is none (#291).
pub fn ipc_server_value(conf: &str) -> Option<String> {
    conf.lines()
        .filter_map(conf_option)
        .filter(|(k, _)| *k == "input-ipc-server")
        .map(|(_, v)| v.to_string())
        .next_back()
}

/// Pure: whether the `input-ipc-server` value `value` makes mpv listen where Seiton connects
/// (`expected`, from [`ipc_path`]). On Windows mpv adds `\\.\pipe\` itself and pipe names
/// ignore case.
pub fn ipc_matches(value: &str, expected: &str) -> bool {
    if cfg!(windows) {
        let bare = |s: &str| {
            let s = s.trim();
            let lower = s.to_ascii_lowercase();
            let prefix = r"\\.\pipe\";
            if lower.starts_with(prefix) {
                s[prefix.len()..].to_ascii_lowercase()
            } else {
                lower
            }
        };
        bare(value) == bare(expected)
    } else {
        value.trim() == expected
    }
}

/// Pure: `conf` with its `input-ipc-server` lines set to `path`: the first is replaced, later
/// ones are commented out, so mpv listens where Seiton connects (#291).
pub fn with_ipc_server_replaced(conf: &str, path: &str) -> String {
    let mut seen = false;
    let mut out = String::with_capacity(conf.len() + 64);
    for line in conf.lines() {
        match conf_option(line) {
            Some(("input-ipc-server", _)) if !seen => {
                seen = true;
                out.push_str(&format!("input-ipc-server={path}"));
            }
            Some(("input-ipc-server", _)) => {
                out.push_str("# ");
                out.push_str(line);
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    if seen {
        out
    } else {
        with_ipc_server(conf, path).unwrap_or(out)
    }
}

/// Point the `input-ipc-server` lines of `conf_path` at Seiton's pipe or socket, after a
/// backup. Returns the backup.
pub fn replace_ipc_server(conf_path: &Path, ipc_name: &str) -> io::Result<PathBuf> {
    let current = std::fs::read_to_string(conf_path)?;
    let backup = conf_path.with_extension("conf.seiton-backup");
    std::fs::copy(conf_path, &backup)?;
    std::fs::write(
        conf_path,
        with_ipc_server_replaced(&current, &ipc_path(ipc_name)),
    )?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command() {
        let (exe, args) = command_line(
            &LaunchConfig {
                executable: None,
                ipc_name: "seiton-mpv".into(),
                extra_args: vec!["--fs".into()],
            },
            Path::new("E:/Anime/a.mkv"),
            None,
        );
        assert_eq!(exe, PathBuf::from("mpv"));
        assert!(args[0].starts_with("--input-ipc-server="));
        assert!(args[0].ends_with("seiton-mpv"));
        assert_eq!(&args[1..], ["--fs", "--", "E:/Anime/a.mkv"]);
    }

    #[test]
    fn resume_start_follows_the_user_arguments() {
        let cfg = LaunchConfig {
            executable: None,
            ipc_name: "seiton-mpv".into(),
            extra_args: vec!["--start=10".into()],
        };
        let (_, args) = command_line(&cfg, Path::new("a.mkv"), Some(755.04));
        assert_eq!(&args[1..], ["--start=10", "--start=755.0", "--", "a.mkv"]);
        let (_, args) = command_line(&cfg, Path::new("a.mkv"), Some(f64::NAN));
        assert_eq!(&args[1..], ["--start=10", "--", "a.mkv"]);
        assert_eq!(start_position(&cfg, Some(755.0)), 755.0);
        assert_eq!(start_position(&cfg, None), 10.0);
        assert_eq!(start_position(&LaunchConfig::default(), None), 0.0);
    }

    #[test]
    fn conf_text() {
        assert_eq!(
            with_ipc_server("", "P").unwrap(),
            "# Added by Seiton: lets Seiton see what mpv is playing.\ninput-ipc-server=P\n"
        );
        assert!(with_ipc_server("vo=gpu\ninput-ipc-server=/tmp/x\n", "P").is_none());
        // Commented-out lines do not count.
        assert!(with_ipc_server("#input-ipc-server=/tmp/x", "P").is_some());
        assert!(
            with_ipc_server("vo=gpu", "P")
                .unwrap()
                .starts_with("vo=gpu\n#")
        );
    }

    #[test]
    fn conf_file() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("mpv").join("mpv.conf");
        assert_eq!(
            ensure_ipc_server(&conf, "seiton-mpv").unwrap(),
            ConfResult::Added { backup: None }
        );
        assert_eq!(
            ensure_ipc_server(&conf, "seiton-mpv").unwrap(),
            ConfResult::AlreadyConfigured
        );
        std::fs::write(&conf, "vo=gpu\n").unwrap();
        let ConfResult::Added { backup: Some(b) } = ensure_ipc_server(&conf, "x").unwrap() else {
            panic!("expected a backup");
        };
        assert_eq!(std::fs::read_to_string(b).unwrap(), "vo=gpu\n");
    }

    #[test]
    fn conf_ipc_value() {
        assert_eq!(ipc_server_value("vo=gpu\n"), None);
        assert_eq!(ipc_server_value("#input-ipc-server=/tmp/x\n"), None);
        assert_eq!(
            ipc_server_value("input-ipc-server = \"/tmp/a\"\ninput-ipc-server=/tmp/b\n").as_deref(),
            Some("/tmp/b")
        );
        if cfg!(windows) {
            assert!(ipc_matches("mpvsocket", r"\\.\pipe\MPVSocket"));
            assert!(ipc_matches(r"\\.\pipe\seiton-mpv", &ipc_path("seiton-mpv")));
            assert!(!ipc_matches("mpvsocket", &ipc_path("seiton-mpv")));
        } else {
            assert!(ipc_matches(
                "/run/user/1/seiton-mpv",
                "/run/user/1/seiton-mpv"
            ));
            assert!(!ipc_matches("/tmp/mpvsocket", "/run/user/1/seiton-mpv"));
        }
    }

    #[test]
    fn conf_ipc_replaced() {
        assert_eq!(
            with_ipc_server_replaced(
                "vo=gpu\ninput-ipc-server=/tmp/a\ninput-ipc-server=/tmp/b",
                "P"
            ),
            "vo=gpu\ninput-ipc-server=P\n# input-ipc-server=/tmp/b\n"
        );
        // Without a line it is added like `with_ipc_server` does.
        assert_eq!(
            with_ipc_server_replaced("vo=gpu\n", "P"),
            with_ipc_server("vo=gpu\n", "P").unwrap()
        );
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("mpv.conf");
        std::fs::write(&conf, "input-ipc-server=/tmp/old\n").unwrap();
        let backup = replace_ipc_server(&conf, "seiton-mpv").unwrap();
        assert_eq!(
            std::fs::read_to_string(backup).unwrap(),
            "input-ipc-server=/tmp/old\n"
        );
        let value = ipc_server_value(&std::fs::read_to_string(&conf).unwrap()).unwrap();
        assert!(ipc_matches(&value, &ipc_path("seiton-mpv")));
    }
}
