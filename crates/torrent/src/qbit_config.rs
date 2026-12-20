//! qBittorrent's own settings file, read and edited by the setup helper (#291): is the Web UI
//! on, on which port, and does it ask programs on this computer to log in.
//!
//! qBittorrent keeps them in `qBittorrent.ini` (Windows) or `qBittorrent.conf` (elsewhere),
//! a Qt settings file whose `[Preferences]` section holds keys like `WebUI\Enabled=true`.
//! qBittorrent writes the file again when it exits, so it must be closed while Seiton edits it.

use std::io;
use std::path::{Path, PathBuf};

const SECTION: &str = "Preferences";
pub const KEY_ENABLED: &str = r"WebUI\Enabled";
pub const KEY_PORT: &str = r"WebUI\Port";
pub const KEY_LOCALHOST_AUTH: &str = r"WebUI\LocalHostAuth";
/// The address the Web UI listens on (`*` = every network).
pub const KEY_ADDRESS: &str = r"WebUI\Address";
const KEY_USERNAME: &str = r"WebUI\Username";

/// The Web UI part of qBittorrent's settings. `None`: the key is not in the file, so
/// qBittorrent uses its default (Web UI off, port 8080, login asked, user `admin`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebUiConfig {
    pub enabled: Option<bool>,
    pub port: Option<u16>,
    pub localhost_auth: Option<bool>,
    pub username: Option<String>,
}

impl WebUiConfig {
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(8080)
    }
    /// Whether programs on this computer must log in.
    pub fn asks_local_login(&self) -> bool {
        self.localhost_auth.unwrap_or(true)
    }
}

/// `(section, key, value)` of a `key=value` line; `section` is the last `[header]` above it.
fn entries(text: &str) -> impl Iterator<Item = (String, &str, &str)> {
    let mut section = String::new();
    text.lines().filter_map(move |line| {
        let l = line.trim();
        if let Some(name) = l.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            section = name.trim().to_string();
            return None;
        }
        if l.starts_with([';', '#']) {
            return None;
        }
        let (k, v) = l.split_once('=')?;
        Some((section.clone(), k.trim(), v.trim()))
    })
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// Pure: the Web UI settings in a qBittorrent settings file.
pub fn parse_webui(text: &str) -> WebUiConfig {
    let mut c = WebUiConfig::default();
    for (section, k, v) in entries(text) {
        if section != SECTION {
            continue;
        }
        match k {
            KEY_ENABLED => c.enabled = parse_bool(v),
            KEY_PORT => c.port = v.parse().ok(),
            KEY_LOCALHOST_AUTH => c.localhost_auth = parse_bool(v),
            KEY_USERNAME => c.username = Some(v.to_string()),
            _ => {}
        }
    }
    c
}

/// Pure: `text` with each `(key, value)` set in `[Preferences]`: existing lines are replaced
/// in place, missing keys are added at the end of the section (the section is made when the
/// file has none). Everything else is kept as it was.
pub fn set_preferences(text: &str, values: &[(&str, &str)]) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut done = vec![false; values.len()];
    // Where [Preferences] starts and ends (exclusive), if present.
    let mut start = None;
    let mut end = lines.len();
    for (i, line) in lines.iter().enumerate() {
        let l = line.trim();
        if l.starts_with('[') && l.ends_with(']') {
            if start.is_some() {
                end = i;
                break;
            }
            if l[1..l.len() - 1].trim() == SECTION {
                start = Some(i);
            }
        }
    }
    if let Some(s) = start {
        for line in &mut lines[s + 1..end] {
            let Some((k, _)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            if let Some(j) = values.iter().position(|(key, _)| *key == k) {
                *line = format!("{k}={}", values[j].1);
                done[j] = true;
            }
        }
        // Add the rest before the trailing blank lines of the section.
        let mut at = end;
        while at > s + 1 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        let missing: Vec<String> = values
            .iter()
            .zip(&done)
            .filter(|(_, d)| !**d)
            .map(|((k, v), _)| format!("{k}={v}"))
            .collect();
        lines.splice(at..at, missing);
    } else {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{SECTION}]"));
        lines.extend(values.iter().map(|(k, v)| format!("{k}={v}")));
    }
    let mut out = lines.join(newline);
    out.push_str(newline);
    out
}

/// Where qBittorrent keeps its settings, most specific first: a portable install's
/// `profile` folder next to `executable`, then the per-user file (and the Flatpak one).
pub fn config_candidates(executable: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    let file = if cfg!(windows) {
        "qBittorrent.ini"
    } else {
        "qBittorrent.conf"
    };
    if let Some(dir) = executable.and_then(Path::parent) {
        v.push(
            dir.join("profile")
                .join("qBittorrent")
                .join("config")
                .join(file),
        );
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            v.push(PathBuf::from(appdata).join("qBittorrent").join(file));
        }
    } else {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".config")));
        if let Some(c) = config {
            v.push(c.join("qBittorrent").join(file));
        }
        if let Some(h) = home {
            v.push(
                h.join(".var/app/org.qbittorrent.qBittorrent/config/qBittorrent")
                    .join(file),
            );
            if cfg!(target_os = "macos") {
                v.push(h.join("Library/Preferences/qBittorrent").join(file));
            }
        }
    }
    v
}

/// The settings file in use: the first candidate that exists.
pub fn config_path(executable: Option<&Path>) -> Option<PathBuf> {
    config_candidates(executable)
        .into_iter()
        .find(|p| p.is_file())
}

/// Read the Web UI settings from `path`.
pub fn read_webui(path: &Path) -> io::Result<WebUiConfig> {
    Ok(parse_webui(&std::fs::read_to_string(path)?))
}

/// Set `values` in `[Preferences]` of `path`, after copying the file to a backup next to it.
/// Returns the backup. qBittorrent must be closed, or it writes its own values back on exit.
pub fn edit_preferences(path: &Path, values: &[(&str, &str)]) -> io::Result<PathBuf> {
    let text = std::fs::read_to_string(path)?;
    let backup = path.with_extension(format!(
        "{}.seiton-backup",
        path.extension().and_then(|e| e.to_str()).unwrap_or("ini")
    ));
    std::fs::copy(path, &backup)?;
    std::fs::write(path, set_preferences(&text, values))?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[BitTorrent]\nSession\\Port=6881\n\n[Preferences]\nGeneral\\Locale=en\nWebUI\\Enabled=false\nWebUI\\Port=8081\n\n[RSS]\nAutoDownloader\\Enabled=false\n";

    #[test]
    fn parses_the_web_ui_settings() {
        let c = parse_webui(SAMPLE);
        assert_eq!(c.enabled, Some(false));
        assert_eq!(c.port, Some(8081));
        assert_eq!(c.localhost_auth, None);
        assert!(c.asks_local_login());
        // Keys of other sections do not count.
        let c = parse_webui("[Other]\nWebUI\\Enabled=true\n");
        assert_eq!(c, WebUiConfig::default());
        assert!(!c.is_enabled());
        assert_eq!(c.port(), 8080);
    }

    #[test]
    fn edits_keys_in_place_and_adds_missing_ones() {
        let out = set_preferences(
            SAMPLE,
            &[
                (KEY_ENABLED, "true"),
                (KEY_PORT, "8080"),
                (KEY_LOCALHOST_AUTH, "false"),
            ],
        );
        assert_eq!(
            out,
            "[BitTorrent]\nSession\\Port=6881\n\n[Preferences]\nGeneral\\Locale=en\n\
             WebUI\\Enabled=true\nWebUI\\Port=8080\nWebUI\\LocalHostAuth=false\n\n\
             [RSS]\nAutoDownloader\\Enabled=false\n"
        );
        let c = parse_webui(&out);
        assert!(c.is_enabled() && !c.asks_local_login());
        assert_eq!(c.port(), 8080);
    }

    #[test]
    fn adds_the_section_when_missing_and_keeps_crlf() {
        let out = set_preferences("[BitTorrent]\r\nA=1\r\n", &[(KEY_ENABLED, "true")]);
        assert_eq!(
            out,
            "[BitTorrent]\r\nA=1\r\n\r\n[Preferences]\r\nWebUI\\Enabled=true\r\n"
        );
        assert_eq!(
            set_preferences("", &[(KEY_ENABLED, "true")]),
            "[Preferences]\nWebUI\\Enabled=true\n"
        );
    }

    #[test]
    fn edit_makes_a_backup() {
        let dir = std::env::temp_dir().join(format!("seiton-qbt-conf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("qBittorrent.ini");
        std::fs::write(&path, SAMPLE).unwrap();
        let backup = edit_preferences(&path, &[(KEY_ENABLED, "true")]).unwrap();
        assert_eq!(backup, dir.join("qBittorrent.ini.seiton-backup"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), SAMPLE);
        assert_eq!(read_webui(&path).unwrap().enabled, Some(true));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
