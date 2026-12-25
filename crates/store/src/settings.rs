//! `settings.json` and `session.json` (DATA-05): serde structs whose fields all default, so old
//! or partial files load fine. Written atomically (temp file + rename).

use crate::cache::CacheTtls;
use crate::error::{Result, StoreError};
use seiton_core::query::{AnimeQuery, GroupBy};
use seiton_core::{AiringStatus, MediaFormat, SeasonName, TitleLanguage};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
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
    /// Kept in the OS keyring, never in settings.json (#249). The app fills it in from the
    /// keyring after loading.
    #[serde(skip)]
    pub password: String,
    /// A password that a version before #249 wrote to settings.json. The app moves it to the
    /// keyring at startup and then clears it; while that fails (no keyring) it is written
    /// back, so the password is not lost.
    #[serde(rename = "password", skip_serializing_if = "String::is_empty")]
    pub legacy_password: String,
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

/// Window and popover material (UI-17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceStyle {
    #[default]
    Frosted,
    Opaque,
}

/// Accent light behind the top of every page (UI-27).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundStyle {
    #[default]
    None,
    LightLeak,
    Aurora,
    Lamp,
    DotGrid,
    Stars,
}

/// How strongly the [`BackgroundStyle`] shows (UI-27).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlowStrength {
    Soft,
    #[default]
    Bright,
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
    /// The background, `#rrggbb` (#161): the content panel exactly, with every other colour
    /// derived from it and the accent. A dark one makes a dark theme, a light one a light
    /// theme.
    pub background_color: String,
    /// The accent, `#rrggbb`.
    pub accent_color: String,
    /// Where the picker's sliders were for each colour. A black or grey colour has no hue
    /// (and black no saturation) of its own, so these keep them for when it gets some back.
    /// Ignored when they no longer give the colour above (it was typed or edited by hand).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_hsb: Option<Hsb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_hsb: Option<Hsb>,
    pub surface: SurfaceStyle,
    pub background_style: BackgroundStyle,
    pub glow_strength: GlowStrength,
    /// Independent slider positions. An absent key means the original midpoint.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub backdrop_tuning: BTreeMap<BackgroundStyle, u8>,
    /// Selected style variation per backdrop (e.g. Aurora's Silk..Noctilucent). Stored per
    /// [`BackgroundStyle`] so variations can be added to other backdrop styles later without
    /// changing the schema.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub backdrop_variant: BTreeMap<BackgroundStyle, u8>,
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
    /// Before #161: light/dark/system, an accent preset and a background tint. Read from old
    /// files and turned into the two colours by [`AppearanceSettings::migrate_colours`].
    #[serde(skip_serializing)]
    pub color_scheme: Option<String>,
    #[serde(skip_serializing)]
    pub accent: Option<String>,
    #[serde(skip_serializing)]
    pub background_tint: Option<String>,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            // seiton_ui's `ThemePreset::DEFAULT` (Midnight).
            background_color: "#000005".to_owned(),
            accent_color: "#9600c1".to_owned(),
            background_hsb: None,
            accent_hsb: None,
            surface: SurfaceStyle::Frosted,
            background_style: BackgroundStyle::LightLeak,
            glow_strength: GlowStrength::Soft,
            backdrop_tuning: BTreeMap::new(),
            backdrop_variant: BTreeMap::new(),
            font_family: String::new(),
            font_size: 16,
            reduced_motion: ReducedMotion::System,
            pause_in_background: true,
            episode_stills: true,
            blur_unwatched_stills: false,
            mpv_thumbnails: false,
            color_scheme: None,
            accent: None,
            background_tint: None,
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
    /// Ask GitHub for a newer release at startup (never downloads anything unless `auto_update`
    /// is also enabled).
    pub check_updates: bool,
    /// Download verified updates in the background and apply on restart (off by default, #362).
    pub auto_update: bool,
}

impl Default for StartupSettings {
    fn default() -> Self {
        Self {
            autostart: false,
            check_updates: true,
            auto_update: false,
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
    /// Torrent notifications: new torrents, automatic downloads, download errors (TOR-06).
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

/// A colour picker's three sliders (#161): oklch hue in degrees (0-360), saturation as a
/// share (0-100) of the most chroma that hue holds at that lightness, and brightness as oklch
/// lightness (0-100). `seiton_ui::theme::hsb_to_rgb` turns them into a colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hsb {
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
}

// JSON has no NaN, and the picker clamps every value it stores.
impl Eq for Hsb {}

impl AppearanceSettings {
    /// Default slider position for `style` when no override is saved.
    pub const fn default_tuning(style: BackgroundStyle) -> u8 {
        match style {
            BackgroundStyle::LightLeak => 40,
            _ => 50,
        }
    }

    pub fn tuning(&self, style: BackgroundStyle) -> u8 {
        self.backdrop_tuning
            .get(&style)
            .copied()
            .unwrap_or_else(|| Self::default_tuning(style))
            .min(100)
    }

    /// Selected variation index for `style` (defaults to 0).
    pub fn variant(&self, style: BackgroundStyle) -> u8 {
        self.backdrop_variant.get(&style).copied().unwrap_or(0)
    }

    pub const MIN_FONT_SIZE: u8 = 12;
    pub const MAX_FONT_SIZE: u8 = 20;

    /// Base size clamped to 12-20.
    pub fn font_size(&self) -> u8 {
        self.font_size
            .clamp(Self::MIN_FONT_SIZE, Self::MAX_FONT_SIZE)
    }

    /// A file from before #161 keeps its look: dark was always the neutral dark theme
    /// (now the Graphite preset), light was the tint's paper tone, and each accent preset
    /// becomes its colour.
    pub fn migrate_colours(&mut self) {
        let scheme = self.color_scheme.take();
        let accent = self.accent.take();
        let tint = self.background_tint.take();
        if scheme.is_none() && accent.is_none() && tint.is_none() {
            return;
        }
        let background = if scheme.as_deref() == Some("light") {
            match tint.as_deref() {
                Some("grey") => "#e6e6e6",
                Some("indigo") => "#e3e5f1",
                Some("orange") => "#f1e3dc",
                Some("amber") => "#ede6d3",
                Some("green") => "#dfe9e1",
                Some("cyan") => "#dce9ec",
                Some("blue") => "#dfe7f1",
                Some("pink") => "#efe2e7",
                _ => "#ebe5dc",
            }
        } else {
            "#060606"
        };
        self.background_color = background.to_owned();
        self.accent_color = match accent.as_deref() {
            Some("orange") => "#f77e35",
            Some("amber") => "#ebaa2d",
            Some("green") => "#3ec873",
            Some("cyan") => "#2ac5df",
            Some("blue") => "#1a6fe1",
            Some("pink") => "#d42789",
            _ => "#5c57fb",
        }
        .to_owned();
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
    /// Modification time (Unix seconds) of the newest crash log already announced (#191).
    #[serde(default)]
    pub crash_seen: u64,
}

/// TOR-05: Torrents page state. Column ids are owned by the app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentsViewState {
    /// Feed table columns (width 0 = default); missing columns use their defaults.
    pub columns: Vec<ColumnState>,
    /// "Show hidden (N)": list items discarded by a "hide" filter.
    pub show_hidden: bool,
    /// Feed quick view (8.11.4): `download`, `skipped`, else all items.
    pub feed_view: String,
    /// The Feed's "Download new episodes automatically" card was closed with "Not now".
    pub automatic_intro_dismissed: bool,
}

// ---- file io ----------------------------------------------------------------------------

/// Read JSON from `path`; a missing file yields `T::default()`. A corrupt file is an error
/// (callers may [`back_up`] it and fall back to defaults).
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(StoreError::io(path, e)),
    }
}

/// Keep a file that could not be loaded, before defaults are saved over it (#372). Returns the
/// backup: `settings.backup.json` for `settings.json`, numbered when that is another one. A
/// start that finds the same file again uses the same backup.
pub fn back_up(path: &Path) -> Result<PathBuf> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    let original = std::fs::read(path).ok();
    for n in 1..100 {
        let number = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let backup = path.with_file_name(format!("{stem}.backup{number}.{ext}"));
        match std::fs::read(&backup) {
            Ok(b) if original.as_ref() == Some(&b) => return Ok(backup),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // What cannot be copied (no read permission, a full disk) may still be renamed.
                return std::fs::copy(path, &backup)
                    .map(|_| ())
                    .or_else(|_| std::fs::rename(path, &backup))
                    .map(|()| backup)
                    .map_err(|e| StoreError::io(path, e));
            }
            _ => {}
        }
    }
    let full = std::io::Error::from(std::io::ErrorKind::AlreadyExists);
    Err(StoreError::io(path, full))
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
        self.appearance.migrate_colours();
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
        assert_eq!(s.appearance.background_color, "#000005");
        assert_eq!(s.appearance.accent_color, "#9600c1");
        assert_eq!(s.appearance.background_style, BackgroundStyle::LightLeak);
        assert_eq!(s.appearance.tuning(BackgroundStyle::LightLeak), 40);
        assert!(!s.startup.auto_update);
        assert!(s.shortcuts.is_empty());
    }

    #[test]
    fn backdrop_tuning_is_independent_and_backwards_compatible() {
        let mut a: AppearanceSettings =
            serde_json::from_str(r#"{"background_style":"lamp"}"#).unwrap();
        assert_eq!(a.tuning(a.background_style), 50);
        a.backdrop_tuning.insert(BackgroundStyle::Stars, 78);
        a.backdrop_tuning.insert(BackgroundStyle::Lamp, 255);
        a.background_style = BackgroundStyle::Aurora;
        a.backdrop_variant.insert(BackgroundStyle::Aurora, 3);
        let saved: AppearanceSettings =
            serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(saved.tuning(BackgroundStyle::Stars), 78);
        assert_eq!(saved.tuning(BackgroundStyle::Lamp), 100);
        assert_eq!(saved.tuning(saved.background_style), 50);
        assert_eq!(saved.variant(BackgroundStyle::Aurora), 3);
    }

    #[test]
    fn a_saved_backdrop_outlives_the_new_default() {
        // The default became Light Leak / Soft; someone who saved no backdrop keeps it.
        let mut s = Settings::default();
        s.appearance.background_style = BackgroundStyle::None;
        s.appearance.glow_strength = GlowStrength::Bright;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.appearance.background_style, BackgroundStyle::None);
        assert_eq!(back.appearance.glow_strength, GlowStrength::Bright);
        // Only a file without the field gets the new default.
        let old: Settings = serde_json::from_str(r#"{"appearance":{"font_size":15}}"#).unwrap();
        assert_eq!(old.appearance.background_style, BackgroundStyle::LightLeak);
        assert_eq!(old.appearance.font_size, 15);
    }

    #[test]
    fn colours_from_before_161_keep_their_look() {
        let load = |json: &str| {
            let mut s: Settings = serde_json::from_str(json).unwrap();
            s.upgrade();
            s.appearance
        };
        let a = load(
            r#"{"version":2,"appearance":{"color_scheme":"dark","accent":"zeron","background_tint":"paper"}}"#,
        );
        assert_eq!(
            (a.background_color.as_str(), a.accent_color.as_str()),
            ("#060606", "#5c57fb")
        );
        let a = load(
            r#"{"version":2,"appearance":{"color_scheme":"light","accent":"pink","background_tint":"cyan"}}"#,
        );
        assert_eq!(
            (a.background_color.as_str(), a.accent_color.as_str()),
            ("#dce9ec", "#d42789")
        );
        // Migrated once: the old fields are gone and never written again.
        assert_eq!(
            (a.color_scheme, a.accent, a.background_tint),
            (None, None, None)
        );
        let mut s = Settings::default();
        s.appearance.background_color = "#123456".to_owned();
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("color_scheme") && !json.contains("background_tint"));
        let mut back: Settings = serde_json::from_str(&json).unwrap();
        back.upgrade();
        assert_eq!(back.appearance.background_color, "#123456");
    }

    #[test]
    fn appearance_and_shortcuts_round_trip() {
        let mut s = Settings::default();
        s.appearance.background_color = "#ffd000".to_owned();
        s.appearance.accent_color = "#ff0000".to_owned();
        s.appearance.surface = SurfaceStyle::Opaque;
        s.appearance.font_size = 18;
        s.appearance.reduced_motion = ReducedMotion::On;
        s.shortcuts
            .insert("seiton::PlayNext".into(), vec!["ctrl-p".into()]);
        s.appearance.background_hsb = Some(Hsb {
            hue: 85.5,
            saturation: 100.0,
            brightness: 0.0,
        });
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"background_color\":\"#ffd000\""));
        assert!(!json.contains("accent_hsb"));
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
