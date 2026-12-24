//! Settings > Reset page (#36): put one page's settings back to their defaults. Data that is
//! not a preference stays: library folders, matching rules, the AniList username, feed
//! sources, filters (they have their own reset) and keyring passwords.

use seiton_store::Settings;
use seiton_store::settings::{LibrarySettings, RecognitionSettings};
use seiton_torrent::TorrentSettings;

use super::{SettingsPage, TorrentTab};

/// Pages (and torrent tabs) with a Reset button.
pub(crate) fn resettable(page: SettingsPage, tab: TorrentTab) -> bool {
    match page {
        SettingsPage::Torrents => tab != TorrentTab::Filters,
        SettingsPage::Shortcuts | SettingsPage::About => false,
        _ => true,
    }
}

/// Reset `page` in `s`. Appearance and torrents live elsewhere; see [`reset_torrents`].
pub(crate) fn reset_settings(page: SettingsPage, s: &mut Settings) {
    let d = Settings::default();
    match page {
        SettingsPage::General => {
            s.app = d.app;
            s.startup = d.startup;
            s.notifications = d.notifications;
            s.content = d.content;
        }
        SettingsPage::Account => {
            s.account.sync_enabled = d.account.sync_enabled;
            s.account.sync_at_startup = d.account.sync_at_startup;
        }
        SettingsPage::Appearance => s.appearance = d.appearance,
        SettingsPage::List => {
            s.list = d.list;
            let (l, dl) = (&mut s.library, LibrarySettings::default());
            l.highlight_available = dl.highlight_available;
            l.float_available = dl.float_available;
            l.progress_available = dl.progress_available;
            l.progress_aired = dl.progress_aired;
        }
        SettingsPage::Library => {
            let (l, dl) = (&mut s.library, LibrarySettings::default());
            l.scan_at_startup = dl.scan_at_startup;
            l.rescan_minutes = dl.rescan_minutes;
            l.watch_folders = dl.watch_folders;
            l.min_file_size_mb = dl.min_file_size_mb;
        }
        // Recognition and its notifications moved here from Library and General.
        SettingsPage::Playback => {
            s.mpv = d.mpv;
            s.recognition = RecognitionSettings::default();
        }
        SettingsPage::Network => {
            s.proxy = d.proxy;
            s.history = d.history;
        }
        SettingsPage::Torrents | SettingsPage::Shortcuts | SettingsPage::About => {}
    }
}

/// Default automatic download settings, keeping the one-time migration marks so a reset does
/// not fold "Download immediately" or the auto-downloader's rules in again.
pub(crate) fn automatic_defaults(
    current: &seiton_torrent::settings::AutomaticSettings,
) -> seiton_torrent::settings::AutomaticSettings {
    seiton_torrent::settings::AutomaticSettings {
        migrated: current.migrated,
        rules_migrated: current.rules_migrated,
        ..Default::default()
    }
}

/// Reset one tab of Settings > Torrents.
pub(crate) fn reset_torrents(tab: TorrentTab, t: &mut TorrentSettings) {
    let d = TorrentSettings::default();
    match tab {
        TorrentTab::Automatic => {
            t.automatic = automatic_defaults(&t.automatic);
            t.discovery.auto_check = d.discovery.auto_check;
            t.discovery.check_interval_min = d.discovery.check_interval_min;
        }
        TorrentTab::Discovery => {
            t.discovery.source_id = d.discovery.source_id;
            t.discovery.search_source_id = d.discovery.search_source_id;
            t.discovery.search_url_override = d.discovery.search_url_override;
        }
        TorrentTab::Downloads => {
            // The client is on its own tab.
            let mut download = d.download;
            download.client = t.download.client;
            download.start_client = t.download.start_client;
            download.external = std::mem::take(&mut t.download.external);
            t.download = download;
            t.filter.archive_limit = d.filter.archive_limit;
        }
        TorrentTab::Clients => {
            t.clients = d.clients;
            t.download.client = d.download.client;
            t.download.start_client = d.download.start_client;
            t.download.external = d.download.external;
        }
        TorrentTab::Filters => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn library_reset_keeps_folders_and_rules() {
        let mut s = Settings::default();
        s.library.folders.push(PathBuf::from("/anime"));
        s.library.match_rules.push(Default::default());
        s.library.rescan_minutes = 5;
        s.recognition.percent_threshold = 50;
        reset_settings(SettingsPage::Library, &mut s);
        assert_eq!(s.library.folders.len(), 1);
        assert_eq!(s.library.match_rules.len(), 1);
        assert_eq!(
            s.library.rescan_minutes,
            LibrarySettings::default().rescan_minutes
        );
        // Recognition belongs to Playback.
        assert_eq!(s.recognition.percent_threshold, 50);
    }

    #[test]
    fn playback_reset_covers_recognition_and_its_notifications() {
        let mut s = Settings::default();
        s.recognition.percent_threshold = 50;
        s.recognition.notify_recognized = !s.recognition.notify_recognized;
        reset_settings(SettingsPage::General, &mut s);
        assert_eq!(s.recognition.percent_threshold, 50);
        reset_settings(SettingsPage::Playback, &mut s);
        assert_eq!(s.recognition, RecognitionSettings::default());
    }

    #[test]
    fn every_page_reset_is_scoped() {
        let mut s = Settings::default();
        s.account.username = "me".into();
        s.proxy.host = "proxy".into();
        s.mpv.ipc_name = "x".into();
        for page in SettingsPage::ALL {
            if page != SettingsPage::Network && page != SettingsPage::Playback {
                reset_settings(page, &mut s);
            }
        }
        assert_eq!(s.account.username, "me");
        assert_eq!(s.proxy.host, "proxy");
        assert_eq!(s.mpv.ipc_name, "x");
        reset_settings(SettingsPage::Network, &mut s);
        reset_settings(SettingsPage::Playback, &mut s);
        assert_eq!(s, {
            let mut d = Settings::default();
            d.account.username = "me".into();
            d
        });
    }

    #[test]
    fn torrent_tabs() {
        let mut t = TorrentSettings::default();
        t.clients.qbittorrent.port = 1;
        t.filter.archive_limit = 7;
        t.filter.enabled = !t.filter.enabled;
        t.download.client = seiton_torrent::ClientKind::Transmission;
        t.download.fallback_folder = "/x".into();
        reset_torrents(TorrentTab::Downloads, &mut t);
        assert_eq!(t.download.fallback_folder, "");
        assert_eq!(
            t.download.client,
            seiton_torrent::ClientKind::Transmission,
            "on the Clients tab"
        );
        reset_torrents(TorrentTab::Clients, &mut t);
        assert_eq!(t.download, TorrentSettings::default().download);
        assert_eq!(t.clients, TorrentSettings::default().clients);
        assert_eq!(
            t.filter.archive_limit,
            TorrentSettings::default().filter.archive_limit
        );
        assert_ne!(t.filter.enabled, TorrentSettings::default().filter.enabled);
        assert!(!resettable(SettingsPage::Torrents, TorrentTab::Filters));
        assert!(resettable(SettingsPage::Library, TorrentTab::Filters));
    }

    #[test]
    fn automatic_tab_reset_keeps_the_feeds_and_the_migration() {
        let mut t = TorrentSettings::default();
        t.automatic.enabled = true;
        t.automatic.wait_minutes = 30;
        t.automatic.migrated = true;
        t.automatic.rules_migrated = true;
        t.discovery.check_interval_min = 15;
        t.discovery.source_id = "animetosho".into();
        reset_torrents(TorrentTab::Automatic, &mut t);
        assert!(!t.automatic.enabled && t.automatic.migrated && t.automatic.rules_migrated);
        assert_eq!(t.automatic.wait_minutes, 0);
        assert_eq!(t.discovery.check_interval_min, 60);
        assert_eq!(t.discovery.source_id, "animetosho");
        reset_torrents(TorrentTab::Discovery, &mut t);
        assert_eq!(t.discovery.source_id, "");
    }
}
