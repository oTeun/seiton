//! Torrent settings (spec 4.2). Defaults are normative; owner decisions: default feed Nyaa
//! (D-2), auto-downloader off with `download_automatically` on (U-5). Passwords are never
//! stored here (the app keeps them in the OS keyring and hands them to the service).
//!
//! Persisted by the service as JSON in the store's `kv` table (`torrent.settings`): the store
//! cannot depend on this crate, so the section does not live in `settings.json`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewAction {
    #[default]
    Notify,
    Download,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverySettings {
    /// Source used for "Check new torrents".
    pub source_id: String,
    /// Search source (`search_url` of this source).
    pub search_source_id: String,
    /// Custom search URL with `%title%`; wins when non-empty.
    pub search_url_override: String,
    pub auto_check: bool,
    /// Minutes, 10..=3600.
    pub check_interval_min: u32,
    pub new_action: NewAction,
}

impl Default for DiscoverySettings {
    fn default() -> Self {
        DiscoverySettings {
            source_id: "nyaa".into(),
            search_source_id: "nyaa".into(),
            search_url_override: String::new(),
            auto_check: true,
            check_interval_min: 60,
            new_action: NewAction::Notify,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// OS default handler or a custom application.
    External,
    /// Default (#35): the Web API adds torrents straight into the anime folder without
    /// qBittorrent's "Add torrent" dialog.
    #[default]
    QBittorrent,
    Transmission,
}

impl ClientKind {
    /// Order of the client picker: the recommended client first, the OS handler last.
    pub const ALL: [ClientKind; 3] = [
        ClientKind::QBittorrent,
        ClientKind::Transmission,
        ClientKind::External,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ClientKind::External => "external",
            ClientKind::QBittorrent => "qbittorrent",
            ClientKind::Transmission => "transmission",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "qbittorrent" => ClientKind::QBittorrent,
            "transmission" => ClientKind::Transmission,
            _ => ClientKind::External,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ClientKind::External => "Default application / custom application",
            ClientKind::QBittorrent => "qBittorrent",
            ClientKind::Transmission => "Transmission",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    EpisodeNumber,
    ReleaseDate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalMode {
    /// OS handler for `.torrent` files and `magnet:` links.
    #[default]
    Default,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalSettings {
    /// "Open downloaded .torrent files".
    pub open: bool,
    pub mode: ExternalMode,
    /// Custom executable (D-3: no default).
    pub path: String,
    /// Inserted before the file argument (shell-style split).
    pub extra_args: String,
}

impl Default for ExternalSettings {
    fn default() -> Self {
        ExternalSettings {
            open: true,
            mode: ExternalMode::Default,
            path: String::new(),
            extra_args: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub client: ClientKind,
    pub sort_by: SortBy,
    pub sort_order: SortOrder,
    pub use_anime_folder: bool,
    pub fallback_on_folder: bool,
    pub fallback_folder: String,
    pub create_subfolder: bool,
    /// Advanced: prefer magnets for the external client.
    pub use_magnet: bool,
    /// Advanced: where `.torrent` files go; empty = `<data>/torrents/<source>/`.
    pub torrent_file_dir: String,
    pub subfolder_template: String,
    /// Extra trackers for generated magnets (empty = built-in list).
    pub trackers: Vec<String>,
    pub external: ExternalSettings,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        DownloadSettings {
            client: ClientKind::QBittorrent,
            sort_by: SortBy::EpisodeNumber,
            sort_order: SortOrder::Ascending,
            use_anime_folder: true,
            fallback_on_folder: false,
            fallback_folder: String::new(),
            create_subfolder: false,
            use_magnet: false,
            torrent_file_dir: String::new(),
            subfolder_template: "%romaji%".into(),
            trackers: Vec::new(),
            external: ExternalSettings::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    pub enabled: bool,
    /// 0 = memory-only archive.
    pub archive_limit: u32,
    /// D-23: defaults were installed once.
    pub filters_initialized: bool,
    /// Record decision traces for every item.
    pub debug_trace: bool,
}

impl Default for FilterSettings {
    fn default() -> Self {
        FilterSettings {
            enabled: true,
            archive_limit: 1000,
            filters_initialized: false,
            debug_trace: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentifySettings {
    /// Also identify against cached airing anime not in the list (7.3).
    pub include_cached_airing: bool,
}

impl Default for IdentifySettings {
    fn default() -> Self {
        IdentifySettings {
            include_cached_airing: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QBittorrentSettings {
    /// May include `http://`/`https://`.
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Executable started when the Web API is unreachable (empty = assume running).
    pub path: String,
    pub category: String,
    /// Comma-separated.
    pub tags: String,
    pub add_paused: bool,
    pub auto_tmm: bool,
    pub sequential: bool,
}

impl Default for QBittorrentSettings {
    fn default() -> Self {
        QBittorrentSettings {
            host: "127.0.0.1".into(),
            port: 8080,
            username: String::new(),
            path: String::new(),
            category: String::new(),
            tags: String::new(),
            add_paused: false,
            auto_tmm: false,
            sequential: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransmissionSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub path: String,
    pub tls: bool,
}

impl Default for TransmissionSettings {
    fn default() -> Self {
        TransmissionSettings {
            host: "127.0.0.1".into(),
            port: 9091,
            username: String::new(),
            path: String::new(),
            tls: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSettings {
    pub qbittorrent: QBittorrentSettings,
    pub transmission: TransmissionSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoDlSettings {
    pub enabled: bool,
    /// Minutes, >= 15.
    pub interval_min: u32,
    /// false = items go to the manual queue.
    pub download_automatically: bool,
    pub strict_season_check: bool,
    /// Default provider ids (first = default).
    pub sources: Vec<String>,
    pub notify: bool,
}

impl Default for AutoDlSettings {
    fn default() -> Self {
        AutoDlSettings {
            enabled: false,
            interval_min: 20,
            download_automatically: true,
            strict_season_check: true,
            sources: vec!["nyaa".into()],
            notify: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentSettings {
    pub discovery: DiscoverySettings,
    pub download: DownloadSettings,
    pub filter: FilterSettings,
    pub identify: IdentifySettings,
    pub clients: ClientSettings,
    pub autodl: AutoDlSettings,
}

impl TorrentSettings {
    /// Clamp values to their valid ranges (4.2).
    pub fn validated(mut self) -> Self {
        self.discovery.check_interval_min = self.discovery.check_interval_min.clamp(10, 3600);
        self.autodl.interval_min = self.autodl.interval_min.clamp(15, 10080);
        self.filter.archive_limit = self.filter.archive_limit.min(100_000);
        if self.discovery.source_id.is_empty() {
            self.discovery.source_id = "nyaa".into();
        }
        if self.discovery.search_source_id.is_empty() {
            self.discovery.search_source_id = "nyaa".into();
        }
        self
    }
}

/// Passwords for the API clients (from the OS keyring; never persisted by this crate).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientSecrets {
    pub qbittorrent_password: String,
    pub transmission_password: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamps() {
        let s = TorrentSettings::default();
        assert_eq!(s.discovery.source_id, "nyaa");
        assert_eq!(s.download.client, ClientKind::QBittorrent);
        assert_eq!(s.clients.qbittorrent.host, "127.0.0.1");
        assert_eq!(s.clients.qbittorrent.port, 8080);
        assert!(!s.autodl.enabled && s.autodl.download_automatically);
        let parsed: TorrentSettings = serde_json::from_str(
            r#"{"discovery":{"check_interval_min":1},"autodl":{"interval_min":3}}"#,
        )
        .unwrap();
        let v = parsed.validated();
        assert_eq!(v.discovery.check_interval_min, 10);
        assert_eq!(v.autodl.interval_min, 15);
        assert!(v.discovery.auto_check);
    }

    #[test]
    fn saved_external_client_is_kept() {
        // Existing installs saved their full settings on first start, so they keep the client
        // they had; only new installs get qBittorrent (#35).
        let parsed: TorrentSettings =
            serde_json::from_str(r#"{"download":{"client":"external"}}"#).unwrap();
        assert_eq!(parsed.download.client, ClientKind::External);
        let parsed: TorrentSettings = serde_json::from_str(r#"{"download":{}}"#).unwrap();
        assert_eq!(parsed.download.client, ClientKind::QBittorrent);
    }
}
