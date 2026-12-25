//! Torrent settings (spec 4.2). Defaults are normative; owner decisions: default feed Nyaa
//! (D-2), automatic downloads off for new installs (#165). Passwords are never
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
    /// Source used for "Check new torrents". Empty until the user chooses one: Seiton contacts
    /// no torrent site on its own (Decisions 21).
    pub source_id: String,
    /// Search source (`search_url` of this source). Empty: the source above.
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
            source_id: String::new(),
            search_source_id: String::new(),
            search_url_override: String::new(),
            auto_check: true,
            check_interval_min: 60,
            new_action: NewAction::Notify,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// OS default handler or a custom application.
    External,
    /// The Web API adds torrents straight into the anime folder without qBittorrent's
    /// "Add torrent" dialog (#35).
    QBittorrent,
    Transmission,
    /// The engine inside Seiton (15.6, #361), the default.
    Builtin,
}

impl Default for ClientKind {
    fn default() -> Self {
        ClientKind::ALL[0]
    }
}

impl ClientKind {
    /// Order of the client picker: the recommended client first, the OS handler last.
    pub const ALL: &'static [ClientKind] = &[
        #[cfg(feature = "builtin-client")]
        ClientKind::Builtin,
        ClientKind::QBittorrent,
        ClientKind::Transmission,
        ClientKind::External,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ClientKind::External => "external",
            ClientKind::QBittorrent => "qbittorrent",
            ClientKind::Transmission => "transmission",
            ClientKind::Builtin => "builtin",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "qbittorrent" => ClientKind::QBittorrent,
            "transmission" => ClientKind::Transmission,
            "builtin" => ClientKind::Builtin,
            _ => ClientKind::External,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ClientKind::External => "External app",
            ClientKind::QBittorrent => "qBittorrent",
            ClientKind::Transmission => "Transmission",
            ClientKind::Builtin => "Built-in",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalMode {
    /// OS handler for `.torrent` files and `magnet:` links.
    #[default]
    Default,
    Custom,
}

/// How the download queue starts (#285). Every download goes through the one queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueStart {
    /// "Right away": new downloads are queued and sent at once.
    #[default]
    Immediately,
    /// "When I press Start": new downloads, automatic ones too, are stored on hold.
    Manual,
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
    pub use_anime_folder: bool,
    /// Where anime without a folder download to; empty = the first library folder (#172).
    pub fallback_folder: String,
    /// Put each anime in its own subfolder of `fallback_folder` (always on for the library).
    pub create_subfolder: bool,
    /// Advanced: prefer magnets for the external client.
    pub use_magnet: bool,
    /// Advanced: where `.torrent` files go; empty = `<data>/torrents/<source>/`.
    pub torrent_file_dir: String,
    pub subfolder_template: String,
    /// Extra trackers for generated magnets (empty = built-in list).
    pub trackers: Vec<String>,
    pub external: ExternalSettings,
    /// "Start downloads" (#285): right away, or only when the user presses Start.
    pub queue_start: QueueStart,
    /// Start the API client when a download finds it closed (#285), with the executable from
    /// Settings > Torrents > Clients or the one found on this computer.
    pub start_client: bool,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        DownloadSettings {
            client: ClientKind::default(),
            use_anime_folder: true,
            fallback_folder: String::new(),
            create_subfolder: true,
            use_magnet: false,
            torrent_file_dir: String::new(),
            subfolder_template: "%romaji%".into(),
            trackers: Vec::new(),
            external: ExternalSettings::default(),
            queue_start: QueueStart::Immediately,
            start_client: true,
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

/// The built-in client (15.6, #361).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuiltinSettings {
    /// 0 = a random port, picked once and remembered.
    pub listen_port: u16,
    /// Off: with it the port can be reached from the internet, and downloads work without.
    pub upnp: bool,
    /// KiB/s, at least [`MIN_LIMIT_KIB`](Self::MIN_LIMIT_KIB); 0 = unlimited.
    pub down_limit_kib: u32,
    pub up_limit_kib: u32,
    /// Stop seeding at this share of the size, in percent. 0 = do not seed; `None` = no limit.
    pub seed_ratio_percent: Option<u32>,
    /// Also stop once the episode is watched.
    pub seed_until_watched: bool,
    /// Per torrent, 1..=1000.
    pub max_peers: u32,
}

impl BuiltinSettings {
    /// Peers exchange blocks of 16 KiB, and librqbit refuses a block that is larger than one
    /// second's worth: below this nothing is transferred.
    pub const MIN_LIMIT_KIB: u32 = 16;
}

impl Default for BuiltinSettings {
    fn default() -> Self {
        BuiltinSettings {
            listen_port: 0,
            upnp: false,
            down_limit_kib: 0,
            up_limit_kib: 0,
            seed_ratio_percent: Some(100),
            seed_until_watched: false,
            max_peers: 100,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSettings {
    pub qbittorrent: QBittorrentSettings,
    pub transmission: TransmissionSettings,
    pub builtin: BuiltinSettings,
}

/// The removed auto-downloader's settings (13), read once when its rules become Torrent
/// preferences (#165) and never written back.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LegacyAutoDlSettings {
    pub enabled: bool,
    /// false = items went to a manual-approval queue.
    pub download_automatically: bool,
}

impl Default for LegacyAutoDlSettings {
    fn default() -> Self {
        LegacyAutoDlSettings {
            enabled: false,
            download_automatically: true,
        }
    }
}

/// Automatic downloads (8.11, #165): the filter path downloads what the filters select, without a
/// click. Replaces Taiga's `new_action = download` and, later, the Seanime auto-downloader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomaticSettings {
    /// Off for new installs; on after migration for `new_action = download`.
    pub enabled: bool,
    /// Wait this many minutes after an episode's first release, then take the best one found.
    /// 0 = download at once. 0..=1440.
    pub wait_minutes: u32,
    /// Also search the feed for release groups named in filters (8.11.3).
    pub group_searches: bool,
    /// `discovery.new_action` was folded into `enabled`.
    pub migrated: bool,
    /// The auto-downloader's rules became Torrent preferences (#165).
    pub rules_migrated: bool,
}

impl Default for AutomaticSettings {
    fn default() -> Self {
        AutomaticSettings {
            enabled: false,
            wait_minutes: 0,
            group_searches: true,
            migrated: false,
            rules_migrated: false,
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
    /// Read for the migration only.
    #[serde(skip_serializing)]
    pub autodl: LegacyAutoDlSettings,
    pub automatic: AutomaticSettings,
}

impl TorrentSettings {
    /// Clamp values to their valid ranges (4.2) and fold old keys into new ones once.
    pub fn validated(mut self) -> Self {
        if !self.automatic.migrated {
            // "When there are new torrents: Download immediately" is now the switch (#165).
            self.automatic.enabled |= self.discovery.new_action == NewAction::Download;
            self.discovery.new_action = NewAction::Notify;
            self.automatic.migrated = true;
        }
        self.automatic.wait_minutes = self.automatic.wait_minutes.min(1440);
        self.discovery.check_interval_min = self.discovery.check_interval_min.clamp(10, 3600);
        self.filter.archive_limit = self.filter.archive_limit.min(100_000);
        let builtin = &mut self.clients.builtin;
        builtin.max_peers = builtin.max_peers.clamp(1, 1000);
        for limit in [&mut builtin.down_limit_kib, &mut builtin.up_limit_kib] {
            if *limit > 0 {
                *limit = (*limit).max(BuiltinSettings::MIN_LIMIT_KIB);
            }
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
        assert_eq!(s.discovery.source_id, "");
        assert_eq!(s.discovery.search_source_id, "");
        assert_eq!(s.clone().validated().discovery.source_id, "");
        assert_eq!(s.download.client, ClientKind::default());
        assert_eq!(s.clients.qbittorrent.host, "127.0.0.1");
        assert_eq!(s.clients.qbittorrent.port, 8080);
        let parsed: TorrentSettings =
            serde_json::from_str(r#"{"discovery":{"check_interval_min":1}}"#).unwrap();
        let v = parsed.validated();
        assert_eq!(v.discovery.check_interval_min, 10);
        assert!(v.discovery.auto_check);
    }

    /// The queue order and the notification switch are gone; settings that have them still load.
    #[test]
    fn removed_settings_are_ignored() {
        let old: TorrentSettings = serde_json::from_str(
            r#"{"download":{"sort_by":"release_date","sort_order":"descending","use_magnet":true},
                "automatic":{"notify":false,"wait_minutes":30}}"#,
        )
        .unwrap();
        assert!(old.download.use_magnet);
        assert_eq!(old.automatic.wait_minutes, 30);
        let saved = serde_json::to_string(&old).unwrap();
        assert!(!saved.contains("sort_by") && !saved.contains("\"notify\":"));
    }

    #[test]
    fn saved_feed_choice_is_kept() {
        // Existing installs saved their full settings on first start, so they keep their feed.
        let parsed: TorrentSettings =
            serde_json::from_str(r#"{"discovery":{"source_id":"nyaa","search_source_id":"nyaa"}}"#)
                .unwrap();
        let v = parsed.validated();
        assert_eq!(v.discovery.source_id, "nyaa");
        assert_eq!(v.discovery.search_source_id, "nyaa");
    }

    #[test]
    fn saved_client_is_kept() {
        // Existing installs saved their full settings on first start, so they keep the client
        // they had; only new installs get the built-in one (#361).
        for (name, client) in [
            ("external", ClientKind::External),
            // As saved since #35, unlike `as_str`.
            ("q_bittorrent", ClientKind::QBittorrent),
            ("transmission", ClientKind::Transmission),
        ] {
            let json = format!(r#"{{"download":{{"client":"{name}"}}}}"#);
            let parsed: TorrentSettings = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed.validated().download.client, client);
        }
        let parsed: TorrentSettings = serde_json::from_str(r#"{"download":{}}"#).unwrap();
        assert_eq!(parsed.download.client, ClientKind::default());
        // #285: settings saved before the switch existed start the client too.
        assert!(parsed.download.start_client);
        assert_eq!(parsed.download.queue_start, QueueStart::Immediately);
        let manual: TorrentSettings =
            serde_json::from_str(r#"{"download":{"queue_start":"manual"}}"#).unwrap();
        assert_eq!(manual.download.queue_start, QueueStart::Manual);
    }

    // #361: the default of a new install; settings saved before it existed get its defaults.
    #[test]
    fn the_built_in_client_is_stored_and_the_default() {
        #[cfg(feature = "builtin-client")]
        assert_eq!(
            TorrentSettings::default().download.client,
            ClientKind::Builtin
        );
        assert_eq!(ClientKind::parse("builtin"), ClientKind::Builtin);
        let old: TorrentSettings =
            serde_json::from_str(r#"{"clients":{"qbittorrent":{"port":9000}}}"#).unwrap();
        assert_eq!(old.clients.builtin, BuiltinSettings::default());
        assert!(!old.clients.builtin.upnp, "opens a port only when asked");
        let mut s = old;
        s.download.client = ClientKind::Builtin;
        s.clients.builtin.seed_ratio_percent = None;
        s.clients.builtin.max_peers = 0;
        let back: TorrentSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.validated().clients.builtin.max_peers, 1);
        for (saved, used) in [(0, 0), (1, 16), (15, 16), (16, 16), (1024, 1024)] {
            let mut s = TorrentSettings::default();
            s.clients.builtin.down_limit_kib = saved;
            s.clients.builtin.up_limit_kib = saved;
            let v = s.validated().clients.builtin;
            assert_eq!((v.down_limit_kib, v.up_limit_kib), (used, used));
        }
        for k in ClientKind::ALL {
            assert_eq!(ClientKind::parse(k.as_str()), *k);
        }
    }

    #[test]
    fn download_immediately_becomes_automatic_downloads() {
        let fresh = TorrentSettings::default().validated();
        assert!(!fresh.automatic.enabled && fresh.automatic.migrated);
        assert!(fresh.automatic.group_searches);
        assert_eq!(fresh.automatic.wait_minutes, 0);

        let old: TorrentSettings =
            serde_json::from_str(r#"{"discovery":{"new_action":"download"}}"#).unwrap();
        let v = old.validated();
        assert!(v.automatic.enabled && v.automatic.migrated);
        assert_eq!(v.discovery.new_action, NewAction::Notify);

        // Once migrated, turning the switch off sticks.
        let mut off = v.clone();
        off.automatic.enabled = false;
        assert!(!off.validated().automatic.enabled);

        let long: TorrentSettings =
            serde_json::from_str(r#"{"automatic":{"wait_minutes":99999}}"#).unwrap();
        assert_eq!(long.validated().automatic.wait_minutes, 1440);
    }

    #[test]
    fn the_auto_downloader_section_is_read_but_not_written() {
        let old: TorrentSettings = serde_json::from_str(
            r#"{"autodl":{"enabled":true,"download_automatically":false,"interval_min":20}}"#,
        )
        .unwrap();
        assert!(old.autodl.enabled && !old.autodl.download_automatically);
        let saved = serde_json::to_string(&old).unwrap();
        assert!(!saved.contains("autodl"));
        assert!(!TorrentSettings::default().autodl.enabled);
    }
}
