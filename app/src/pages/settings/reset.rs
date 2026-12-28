//! Settings > Reset page (#36): put one page's settings back to their defaults. Data that is
//! not a preference stays: library folders, matching rules, the AniList username, feed
//! sources and keyring passwords, except those of the proxies.

use seiton_store::Settings;
use seiton_store::settings::{LibrarySettings, RecognitionSettings};
use seiton_torrent::TorrentSettings;

use super::SettingsPage;

/// Pages with a Reset button.
pub(crate) fn resettable(page: SettingsPage) -> bool {
    !matches!(page, SettingsPage::Shortcuts | SettingsPage::About)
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
        SettingsPage::Library => {
            let (l, dl) = (&mut s.library, LibrarySettings::default());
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
        filters_migrated: current.filters_migrated,
        // The Schedule's own filter, set there.
        hidden_statuses: current.hidden_statuses.clone(),
        ..Default::default()
    }
}

/// Reset Settings > Torrents.
pub(crate) fn reset_torrents(t: &mut TorrentSettings) {
    *t = TorrentSettings {
        automatic: automatic_defaults(&t.automatic),
        filter: t.filter.clone(),
        ..Default::default()
    }
    .validated();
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
        s.library.min_file_size_mb = 5;
        s.recognition.percent_threshold = 50;
        reset_settings(SettingsPage::Library, &mut s);
        assert_eq!(s.library.folders.len(), 1);
        assert_eq!(s.library.match_rules.len(), 1);
        assert_eq!(
            s.library.min_file_size_mb,
            LibrarySettings::default().min_file_size_mb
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
    fn torrent_reset_keeps_the_migration() {
        let mut t = TorrentSettings::default();
        t.automatic.enabled = true;
        t.automatic.wishes.quality = "720p".into();
        t.automatic.hidden_statuses = vec![seiton_core::ListStatus::Planning];
        t.automatic.migrated = true;
        t.automatic.rules_migrated = true;
        t.automatic.filters_migrated = true;
        t.filter.filters_initialized = true;
        t.discovery.search_source_id = "nyaa".into();
        t.clients.qbittorrent.port = 1;
        t.clients.builtin.proxy.kind = seiton_torrent::settings::BuiltinProxyKind::Socks5;
        t.clients.builtin.proxy.host = "proxy".into();
        t.download.client = seiton_torrent::ClientKind::Transmission;
        t.download.fallback_folder = "/x".into();
        reset_torrents(&mut t);
        assert!(t.automatic.migrated && t.automatic.rules_migrated && t.filter.filters_initialized);
        assert!(t.automatic.filters_migrated && !t.automatic.hidden_statuses.is_empty());
        assert!(t.automatic.wishes.quality.is_empty());
        assert_eq!(t.discovery.search_source_id, "animetosho");
        t.automatic = Default::default();
        t.filter = Default::default();
        let mut expected = TorrentSettings::default().validated();
        expected.automatic = Default::default();
        assert_eq!(t, expected);
    }
}
