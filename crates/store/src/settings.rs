//! `settings.json` and `session.json` (DATA-05): serde structs whose fields all default, so old
//! or partial files load fine. Written atomically (temp file + rename).

use crate::cache::CacheTtls;
use crate::error::{Result, StoreError};
use seiton_core::query::{AnimeQuery, GroupBy};
use seiton_core::{AiringStatus, MediaFormat, SeasonName, TitleLanguage};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub username: String,
    /// SET-ACC-02: automatic synchronization.
    pub sync_enabled: bool,
    /// SYNC-09: synchronize once at startup.
    pub sync_at_startup: bool,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            username: String::new(),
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
    /// Countdown before updating the list: `None` = no countdown (the percent decides),
    /// `Some(0)` = update at once.
    pub update_delay_secs: Option<u32>,
    pub wait_for_close: bool,
    /// Percent watched that triggers the update (the main trigger, #36).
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

/// Default percent watched before the list is updated.
pub const DEFAULT_PERCENT: u8 = 85;

/// Default recognition notification text.
pub const DEFAULT_NOTIFY_FORMAT: &str = "%title% · Episode %episode%";

impl Default for RecognitionSettings {
    fn default() -> Self {
        Self {
            detection_enabled: true,
            poll_interval_secs: 3,
            update_delay_secs: None,
            wait_for_close: false,
            percent_threshold: DEFAULT_PERCENT,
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
    /// Countdown capped at an hour; `None` = off.
    pub fn delay(&self) -> Option<u32> {
        self.update_delay_secs.map(|d| d.min(3600))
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
    /// #146: start episodes where playback last stopped.
    pub resume: bool,
}

impl Default for MpvSettings {
    fn default() -> Self {
        Self {
            path: None,
            ipc_name: "seiton-mpv".into(),
            extra_args: Vec::new(),
            resume: true,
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

/// Version written by this build; older files are upgraded by [`Settings::load`].
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// File format version. A file without it predates version 1 (the field default is 0, not
    /// the struct default).
    #[serde(default)]
    pub version: u32,
    /// SHELL-03: the first-run steps (connect AniList, add a library folder) were finished or
    /// skipped. Not a preference, so no Reset touches it.
    pub onboarded: bool,
    pub account: AccountSettings,
    pub app: AppSettings,
    pub library: LibrarySettings,
    pub recognition: RecognitionSettings,
    pub mpv: MpvSettings,
    pub cache: CacheTtls,
    pub proxy: ProxySettings,
    pub mapping: MappingSettings,
    pub list: ListSettings,
    pub startup: StartupSettings,
    pub notifications: NotificationSettings,
    pub content: ContentSettings,
    pub history: HistorySettings,
    /// SET-APP-02 / UI-16..19.
    pub appearance: AppearanceSettings,
    /// UI-21: keybinding overrides by action name (`seiton::PlayNext`); an empty list unbinds.
    /// Actions not listed keep their default keys.
    pub shortcuts: std::collections::BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            onboarded: false,
            account: Default::default(),
            app: Default::default(),
            library: Default::default(),
            recognition: Default::default(),
            mpv: Default::default(),
            cache: Default::default(),
            proxy: Default::default(),
            mapping: Default::default(),
            list: Default::default(),
            startup: Default::default(),
            notifications: Default::default(),
            content: Default::default(),
            history: Default::default(),
            appearance: Default::default(),
            shortcuts: Default::default(),
        }
    }
}

/// The external links menu of the anime list (SET-APP-06). The old click actions
/// (`double_click`, `middle_click`, SET-APP-03) are gone: clicks follow one rule everywhere
/// (FEATURES.md Decisions 14), and their keys in old files are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListSettings {
    /// `Name|URL` lines, `-` for a separator.
    pub external_links: String,
}

impl Default for ListSettings {
    fn default() -> Self {
        Self {
            external_links: seiton_core::links::DEFAULT_EXTERNAL_LINKS.to_owned(),
        }
    }
}

/// Light/dark choice (UI-16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorScheme {
    /// Follow the OS appearance.
    System,
    Light,
    /// Seiton is dark-first.
    #[default]
    Dark,
}

/// Accent preset (UI-17): the same five colours as [`BackgroundTint`], or a picked one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    /// Zeron indigo, shown as Purple.
    #[default]
    Zeron,
    Red,
    Blue,
    /// Shown as Yellow.
    Amber,
    Green,
    /// [`AppearanceSettings::accent_custom`], from the colour picker.
    Custom,
    /// Retired presets (before #161), turned into `Custom` by [`Settings::upgrade`].
    Orange,
    Cyan,
    Pink,
}

/// Background tint (#138): the hue of the backgrounds, with a light and a dark version of
/// each; how much colour is [`AppearanceSettings::tint_saturation`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundTint {
    /// Shown as Purple.
    Indigo,
    /// `crimson` was its name while #161 was in review.
    #[serde(alias = "crimson")]
    Red,
    Blue,
    /// Shown as Yellow; at the default saturation the warm paper tone.
    #[default]
    Amber,
    Green,
    /// [`AppearanceSettings::tint_custom`], from the colour picker (only its hue counts).
    Custom,
    /// Retired presets (before #161), mapped by [`Settings::upgrade`].
    Paper,
    Grey,
    Orange,
    Cyan,
    Pink,
}

/// Window and popover material (UI-17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceStyle {
    #[default]
    Frosted,
    Opaque,
}

/// Reduced motion (UI-19).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReducedMotion {
    /// Follow the OS accessibility setting.
    #[default]
    System,
    On,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub color_scheme: ColorScheme,
    pub accent: AccentPreset,
    /// The picked accent as `#rrggbb`, used when `accent` is `Custom`.
    pub accent_custom: String,
    /// How vivid the accent is, 0 (grey) to 100 (as vivid as the screen shows).
    pub accent_saturation: u8,
    /// Background tone (#138), applied in light and dark.
    pub background_tint: BackgroundTint,
    /// The picked tint as `#rrggbb`, used when `background_tint` is `Custom`.
    pub tint_custom: String,
    /// How much colour the backgrounds carry, 0 (neutral grey) to 100.
    pub tint_saturation: u8,
    pub surface: SurfaceStyle,
    /// UI font family; empty = bundled Geist, `Libron` = bundled Libron, `.SystemUIFont` = the OS UI font (UI-18).
    pub font_family: String,
    /// UI base size in px (rem), 12-20; 16 is the design size (UI-18).
    pub font_size: u8,
    pub reduced_motion: ReducedMotion,
    /// Stop animations while the window is in the background (UI-19).
    pub pause_in_background: bool,
    /// #145: AniZip episode stills on the episode cards; off shows the banner fallback.
    pub episode_stills: bool,
    /// #145: blur the stills of episodes not watched yet (spoilers).
    pub blur_unwatched_stills: bool,
    /// #147: when there is no still, grab a frame from the episode's file with mpv.
    pub mpv_thumbnails: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            color_scheme: ColorScheme::Dark,
            accent: AccentPreset::Zeron,
            accent_custom: "#e0457b".to_owned(),
            accent_saturation: 100,
            background_tint: BackgroundTint::Amber,
            tint_custom: "#2f6f8f".to_owned(),
            tint_saturation: 35,
            surface: SurfaceStyle::Frosted,
            font_family: String::new(),
            font_size: 16,
            reduced_motion: ReducedMotion::System,
            pause_in_background: true,
            episode_stills: true,
            blur_unwatched_stills: false,
            mpv_thumbnails: false,
        }
    }
}

/// SET-APP-08: what happens when Seiton starts (SHELL-09/12). The startup library scan is
/// [`LibrarySettings::scan_at_startup`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartupSettings {
    /// Start Seiton when the user logs in (Run key / XDG autostart / LaunchAgent).
    pub autostart: bool,
    /// Ask GitHub for a newer release at startup (never downloads anything).
    pub check_updates: bool,
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            autostart: false,
            check_updates: true,
        }
    }
}

/// Desktop notifications beyond recognition (AIR-06, SYNC-11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// A new episode of a Watching/Rewatching entry aired.
    pub new_episodes: bool,
    /// An update was rejected by AniList (click retries).
    pub failed_updates: bool,
    /// Torrent notifications: new torrents, auto-downloader, download errors (TOR-06).
    pub torrents: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            new_episodes: false,
            failed_updates: true,
            torrents: true,
        }
    }
}

/// SYNC-12: adult content.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContentSettings {
    /// Show adult (isAdult / Hentai) anime in search, seasons and the airing schedule.
    pub show_adult: bool,
}

/// HIST-04: history retention.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    /// Most history rows kept; 0 keeps everything.
    pub limit: u32,
}

impl AppearanceSettings {
    pub const MIN_FONT_SIZE: u8 = 12;
    pub const MAX_FONT_SIZE: u8 = 20;

    /// Base size clamped to 12-20.
    pub fn font_size(&self) -> u8 {
        self.font_size
            .clamp(Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE)
    }

    /// #161 cut the presets to five matched colours. A retired accent becomes the same colour
    /// as a custom pick; a retired tint keeps its hue the same way. Paper is Yellow at the
    /// default saturation, and Grey is any tint at saturation 0.
    pub fn retire_old_presets(&mut self) {
        let accent = match self.accent {
            AccentPreset::Orange => Some("#f77e35"),
            AccentPreset::Cyan => Some("#2ac5df"),
            AccentPreset::Pink => Some("#f470b0"),
            _ => None,
        };
        if let Some(hex) = accent {
            self.accent = AccentPreset::Custom;
            self.accent_custom = hex.to_owned();
        }
        let tint = match self.background_tint {
            BackgroundTint::Orange => Some("#f77e35"),
            BackgroundTint::Cyan => Some("#2ac5df"),
            BackgroundTint::Pink => Some("#f470b0"),
            _ => None,
        };
        if let Some(hex) = tint {
            self.background_tint = BackgroundTint::Custom;
            self.tint_custom = hex.to_owned();
        }
        match self.background_tint {
            BackgroundTint::Paper => self.background_tint = BackgroundTint::Amber,
            BackgroundTint::Grey => {
                self.background_tint = BackgroundTint::Amber;
                self.tint_saturation = 0;
            }
            _ => {}
        }
    }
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
    /// The wide tile with the synopsis (Seasons only, FEATURES.md Decisions 15).
    Details,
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
    /// The collection query (#111): filters and sort. `None` in files written before it;
    /// the app then builds it from `sort_column` / `sort_ascending`.
    pub query: Option<AnimeQuery>,
    pub group_by: Option<GroupBy>,
}

impl Default for ListViewState {
    fn default() -> Self {
        Self {
            sort_column: "title".into(),
            sort_ascending: true,
            view_mode: ViewMode::Table,
            columns: Vec::new(),
            tab: "CURRENT".into(),
            query: None,
            group_by: None,
        }
    }
}

/// SRCH-01/02/04: search page filters, sort and view. The session holds `None` until the
/// user changes one, so the app can apply its seasonal defaults (this year and season, TV,
/// Average descending, Cards).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchViewState {
    pub view_mode: ViewMode,
    /// Sort key id used while browsing without text (the app's search sort ids).
    pub sort: String,
    pub sort_ascending: bool,
    pub year: Option<u16>,
    pub season: Option<SeasonName>,
    pub format: Option<MediaFormat>,
    pub status: Option<AiringStatus>,
    /// Local list-status filter id; empty = any.
    pub list_filter: String,
    pub genre: Option<String>,
    pub tags: Vec<String>,
    pub min_score: Option<u8>,
    /// Include adult titles.
    pub adult: bool,
    /// The collection query (#112). `None` in files written before it; the app then builds it
    /// from the fields above.
    pub query: Option<AnimeQuery>,
    pub group_by: Option<GroupBy>,
    /// Table columns (order, width, visibility), like the list's.
    pub columns: Vec<ColumnState>,
}

impl Default for SearchViewState {
    fn default() -> Self {
        Self {
            view_mode: ViewMode::Cards,
            sort: "average".into(),
            sort_ascending: false,
            year: None,
            season: None,
            format: None,
            status: None,
            list_filter: String::new(),
            genre: None,
            tags: Vec::new(),
            min_score: None,
            adult: false,
            query: None,
            group_by: None,
            columns: Vec::new(),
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

/// SEAS-02/03: Seasons page state. Ids are owned by the app; unknown values fall back to
/// its defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeasonsViewState {
    /// Last shown season as `"FALL 2024"`; empty = the current season.
    pub season: String,
    /// `airing_status`, `list_status` or `type`.
    pub group_by: String,
    /// `airing_date`, `episodes`, `popularity`, `score` or `title`.
    pub sort_by: String,
    /// `images` or `details` (Cards or Details on the collection view).
    pub view: String,
    /// Filters and sort of the season collection (#113). `None` in files written before it;
    /// the app then builds it from `sort_by`.
    pub query: Option<AnimeQuery>,
    /// Table columns (order, width, visibility).
    pub columns: Vec<ColumnState>,
}

impl Default for SeasonsViewState {
    fn default() -> Self {
        Self {
            season: String::new(),
            group_by: "type".into(),
            sort_by: "popularity".into(),
            view: "images".into(),
            query: None,
            columns: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub window: WindowState,
    pub list: ListViewState,
    pub last_page: String,
    pub sidebar_collapsed: bool,
    /// Sidebar width dragged by the user (G4); 0 is the default width.
    #[serde(default)]
    pub sidebar_width: f32,
    #[serde(default)]
    pub seasons: SeasonsViewState,
    /// `None` until the search page is first changed (see [`SearchViewState`]).
    pub search: Option<SearchViewState>,
    #[serde(default)]
    pub torrents: TorrentsViewState,
    /// The last AniList searches, newest first (UX.md 4.4: Search's empty state).
    #[serde(default)]
    pub recent_searches: Vec<String>,
    /// Card size per collection (MOTION.md G2): 0 small, 1 medium (missing), 2 large.
    #[serde(default)]
    pub card_sizes: std::collections::BTreeMap<String, u8>,
}

/// TOR-05: Torrents page state. Column ids are owned by the app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentsViewState {
    /// Feed table columns (width 0 = default); missing columns use their defaults.
    pub columns: Vec<ColumnState>,
    /// "Show hidden (N)": list items discarded by a "hide" filter.
    pub show_hidden: bool,
    /// Auto-downloader anime picker: `airing`, `all`, else airing & upcoming.
    pub anime_filter: String,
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
        let mut s: Settings = load_json(path)?;
        s.upgrade();
        Ok(s)
    }

    /// Bring a file written by an older build up to [`SETTINGS_VERSION`]. Only values still at
    /// an old default change; anything the user picked stays.
    pub fn upgrade(&mut self) {
        if self.version < 1 {
            // #36: every file had the 120 s countdown, which beat the percent trigger on any
            // full-length episode. Untouched defaults move to "85 %, no countdown".
            let r = &mut self.recognition;
            if r.update_delay_secs == Some(120) {
                r.update_delay_secs = None;
            }
            if r.percent_threshold == 80 {
                r.percent_threshold = DEFAULT_PERCENT;
            }
        }
        if self.version < 2 {
            // #155: a file from an older build means Seiton has been set up before; only a new
            // install sees the first-run steps.
            self.onboarded = true;
        }
        self.appearance.retire_old_presets();
        self.version = SETTINGS_VERSION;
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

#[cfg(test)]
mod appearance_tests {
    use super::*;

    #[test]
    fn old_files_get_appearance_defaults() {
        let s: Settings = serde_json::from_str(r#"{"app":{"close_to_tray":true}}"#).unwrap();
        assert_eq!(s.appearance, AppearanceSettings::default());
        assert_eq!(s.appearance.color_scheme, ColorScheme::Dark);
        assert_eq!(s.appearance.background_tint, BackgroundTint::Amber);
        assert!(s.shortcuts.is_empty());
    }

    #[test]
    fn retired_presets_keep_their_look() {
        let load = |json: &str| {
            let mut s: Settings = serde_json::from_str(json).unwrap();
            s.upgrade();
            s.appearance
        };
        let a = load(r#"{"version":2,"appearance":{"accent":"pink","background_tint":"grey"}}"#);
        assert_eq!(
            (a.accent, a.accent_custom.as_str()),
            (AccentPreset::Custom, "#f470b0")
        );
        assert_eq!(
            (a.background_tint, a.tint_saturation),
            (BackgroundTint::Amber, 0)
        );
        let a = load(r#"{"version":2,"appearance":{"background_tint":"paper"}}"#);
        assert_eq!(
            (a.background_tint, a.tint_saturation),
            (BackgroundTint::Amber, 35)
        );
        let a = load(r#"{"version":2,"appearance":{"accent":"zeron","background_tint":"cyan"}}"#);
        assert_eq!(a.accent, AccentPreset::Zeron);
        assert_eq!(
            (a.background_tint, a.tint_custom.as_str()),
            (BackgroundTint::Custom, "#2ac5df")
        );
    }

    #[test]
    fn custom_colours_round_trip() {
        let mut s = Settings::default();
        s.appearance.accent = AccentPreset::Custom;
        s.appearance.accent_custom = "#123456".to_owned();
        s.appearance.accent_saturation = 60;
        s.appearance.background_tint = BackgroundTint::Red;
        s.appearance.tint_saturation = 80;
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"accent\":\"custom\""));
        assert!(json.contains("\"background_tint\":\"red\""));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.appearance, s.appearance);
    }

    #[test]
    fn appearance_and_shortcuts_round_trip() {
        let mut s = Settings::default();
        s.appearance.color_scheme = ColorScheme::System;
        s.appearance.accent = AccentPreset::Red;
        s.appearance.background_tint = BackgroundTint::Blue;
        s.appearance.surface = SurfaceStyle::Opaque;
        s.appearance.font_size = 18;
        s.appearance.reduced_motion = ReducedMotion::On;
        s.shortcuts
            .insert("seiton::PlayNext".into(), vec!["ctrl-p".into()]);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"color_scheme\":\"system\""));
        assert!(json.contains("\"background_tint\":\"blue\""));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn font_size_is_clamped() {
        let big = AppearanceSettings {
            font_size: 40,
            ..Default::default()
        };
        assert_eq!(big.font_size(), 20);
        let small = AppearanceSettings {
            font_size: 3,
            ..Default::default()
        };
        assert_eq!(small.font_size(), 12);
    }
}
