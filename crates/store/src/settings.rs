//! `settings.json` and `session.json`: serde structs whose every field has a default, so old
//! or partial files load fine. Written atomically (temp file + rename).

use crate::cache::CacheTtls;
use crate::error::{Result, StoreError};
use seiton_core::TitleLanguage;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub username: String,
    /// AniList API client id registered by the owner (implicit grant). Its redirect URL must
    /// be `http://127.0.0.1:47653/callback` for the loopback login; token paste works with any.
    pub client_id: String,
    /// SET-ACC-02: automatic synchronization.
    pub sync_enabled: bool,
    pub sync_at_startup: bool,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            username: String::new(),
            client_id: String::new(),
            sync_enabled: true,
            sync_at_startup: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub title_language: TitleLanguage,
    pub close_to_tray: bool,
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            title_language: TitleLanguage::Romaji,
            close_to_tray: false,
            minimize_to_tray: false,
            start_minimized: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibrarySettings {
    pub folders: Vec<PathBuf>,
    /// LIBR-05: look for changed files when Seiton starts.
    pub scan_at_startup: bool,
    /// LIBR-05: look for changed files every this many minutes; 0 = never.
    pub rescan_minutes: u32,
    /// LIBR-07 / SET-LIB-02: watch the folders and rescan when files change.
    pub watch_folders: bool,
    /// SET-ADV-02: smaller files are samples or extras, in MiB (Taiga: 10).
    pub min_file_size_mb: u32,
    /// MATCH-17: path regex -> anime, checked before the matcher.
    pub match_rules: Vec<MatchRule>,
    /// MATCH-17: file name regex -> episode number expression.
    pub hydration_rules: Vec<HydrationRule>,
    /// SET-APP-04 / LIST-12: highlight list rows whose next episode is in the library.
    pub highlight_available: bool,
    /// SET-APP-04 / LIST-12: and list them first.
    pub float_available: bool,
    /// SET-APP-04 / LIST-11: progress bars mark episodes available in the library.
    pub progress_available: bool,
    /// SET-APP-04 / LIST-11: progress bars show how far the anime has aired.
    pub progress_aired: bool,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            scan_at_startup: true,
            rescan_minutes: 30,
            watch_folders: true,
            min_file_size_mb: 10,
            match_rules: Vec::new(),
            hydration_rules: Vec::new(),
            highlight_available: true,
            float_available: false,
            progress_available: true,
            progress_aired: true,
        }
    }
}

impl LibrarySettings {
    /// Minimum video file size in bytes.
    pub fn min_file_size(&self) -> u64 {
        u64::from(self.min_file_size_mb) * 1024 * 1024
    }
}

/// A matching rule (MATCH-17, Seanime `matching.rules`): files whose full path (with `/`
/// separators) matches `pattern` belong to `media_id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchRule {
    pub pattern: String,
    pub media_id: u32,
}

/// A hydration rule (MATCH-17, Seanime `hydration.rules`): for files whose name matches
/// `pattern` (and, when set, that belong to `media_id`), the episode is `episode`, an integer
/// expression over the capture groups such as `$1 - 12` or `calc($1 + $2)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HydrationRule {
    pub pattern: String,
    /// 0 = any anime.
    pub media_id: u32,
    pub episode: String,
    /// "main" (default), "special" or "nc".
    pub kind: String,
}

/// What to do when the watched episode is ahead of the next expected one (SET-REC-02).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeAhead {
    Allow,
    #[default]
    Confirm,
    Ignore,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecognitionSettings {
    pub detection_enabled: bool,
    /// mpv IPC poll interval, 1-60 s (see [`RecognitionSettings::poll_interval`]).
    pub poll_interval_secs: u32,
    /// Countdown before updating the list.
    pub update_delay_secs: u32,
    pub wait_for_close: bool,
    /// Percent watched that triggers the update.
    pub percent_threshold: u8,
    pub pause_countdown_while_paused: bool,
    pub ask_confirmation: bool,
    pub ignore_outside_library: bool,
    pub episode_ahead: EpisodeAhead,
    /// NP-13 / SET-REC-04: notify when media is recognized.
    pub notify_recognized: bool,
    /// NP-13 / SET-REC-04: notify when media is not recognized.
    pub notify_not_recognized: bool,
    /// SET-REC-04 "go to Now Playing": bring Seiton forward when media is recognized.
    pub show_on_recognized: bool,
    /// SET-REC-04: bring Seiton forward when media is not recognized.
    pub show_on_not_recognized: bool,
    /// SET-ADV-02: notification text; `%title%`, `%episode%`, `%total%`, `%group%`,
    /// `%resolution%` and `%file%` are replaced.
    pub notify_format: String,
}

/// Default recognition notification text.
pub const DEFAULT_NOTIFY_FORMAT: &str = "%title% · Episode %episode%";

impl Default for RecognitionSettings {
    fn default() -> Self {
        Self {
            detection_enabled: true,
            poll_interval_secs: 3,
            update_delay_secs: 120,
            wait_for_close: false,
            percent_threshold: 80,
            pause_countdown_while_paused: true,
            ask_confirmation: true,
            ignore_outside_library: false,
            episode_ahead: EpisodeAhead::Confirm,
            notify_recognized: false,
            notify_not_recognized: true,
            show_on_recognized: false,
            show_on_not_recognized: false,
            notify_format: DEFAULT_NOTIFY_FORMAT.into(),
        }
    }
}

impl RecognitionSettings {
    /// Poll interval clamped to 1-60 s.
    pub fn poll_interval(&self) -> u32 {
        self.poll_interval_secs.clamp(1, 60)
    }
    /// Threshold clamped to 1-100.
    pub fn percent(&self) -> u8 {
        self.percent_threshold.clamp(1, 100)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MpvSettings {
    /// Executable path; `None` = look up `mpv` on PATH.
    pub path: Option<PathBuf>,
    /// Pipe (Windows) or socket (Unix) name.
    pub ipc_name: String,
    pub extra_args: Vec<String>,
}

impl Default for MpvSettings {
    fn default() -> Self {
        Self {
            path: None,
            ipc_name: "seiton-mpv".into(),
            extra_args: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    #[default]
    None,
    Http,
    Socks5,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxySettings {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl ProxySettings {
    /// URL form (`http://user:pass@host:port`), `None` when disabled or incomplete.
    pub fn url(&self) -> Option<String> {
        if self.kind == ProxyKind::None || self.host.is_empty() {
            return None;
        }
        let scheme = if self.kind == ProxyKind::Socks5 {
            "socks5"
        } else {
            "http"
        };
        let auth = if self.username.is_empty() {
            String::new()
        } else {
            format!("{}:{}@", self.username, self.password)
        };
        let port = if self.port == 0 {
            String::new()
        } else {
            format!(":{}", self.port)
        };
        Some(format!("{scheme}://{auth}{}{port}", self.host))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub account: AccountSettings,
    pub app: AppSettings,
    pub library: LibrarySettings,
    pub recognition: RecognitionSettings,
    pub mpv: MpvSettings,
    pub cache: CacheTtls,
    pub proxy: ProxySettings,
    pub mapping: MappingSettings,
}

/// Episode mapping provider (MATCH-23).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MappingSettings {
    /// AniZip-compatible base URL; empty = `https://api.ani.zip`.
    pub base_url: String,
}

// ---- session ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Table,
    Cards,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnState {
    pub id: String,
    pub width: u32,
    pub visible: bool,
}

impl Default for ColumnState {
    fn default() -> Self {
        Self {
            id: String::new(),
            width: 0,
            visible: true,
        }
    }
}

/// LIST-10: list page state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListViewState {
    pub sort_column: String,
    pub sort_ascending: bool,
    pub view_mode: ViewMode,
    pub columns: Vec<ColumnState>,
    /// Last selected status tab (AniList status string).
    pub tab: String,
}

impl Default for ListViewState {
    fn default() -> Self {
        Self {
            sort_column: "title".into(),
            sort_ascending: true,
            view_mode: ViewMode::Table,
            columns: Vec::new(),
            tab: "CURRENT".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub width: u32,
    pub height: u32,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub window: WindowState,
    pub list: ListViewState,
    pub last_page: String,
    pub sidebar_collapsed: bool,
}

// ---- file io ----------------------------------------------------------------------------

/// Read JSON from `path`; a missing file yields `T::default()`. A corrupt file is an error
/// (callers may back it up and fall back to defaults).
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(StoreError::io(path, e)),
    }
}

/// Atomic write: temp file in the same directory, fsync, rename over the target.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir).map_err(|e| StoreError::io(dir, e))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let bytes = serde_json::to_vec_pretty(value)?;
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        StoreError::io(path, e)
    })
}

impl Settings {
    pub fn load(path: &Path) -> Result<Settings> {
        load_json(path)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }
}

impl Session {
    pub fn load(path: &Path) -> Result<Session> {
        load_json(path)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }
}
