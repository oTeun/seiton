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
        SettingsPage::Torrents => !matches!(tab, TorrentTab::Filters | TorrentTab::Cache),
        SettingsPage::Import | SettingsPage::Shortcuts | SettingsPage::About => false,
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
            let (r, dr) = (&mut s.recognition, RecognitionSettings::default());
            r.notify_recognized = dr.notify_recognized;
            r.notify_not_recognized = dr.notify_not_recognized;
            r.show_on_recognized = dr.show_on_recognized;
            r.show_on_not_recognized = dr.show_on_not_recognized;
            r.notify_format = dr.notify_format;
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
            let (r, dr) = (&mut s.recognition, RecognitionSettings::default());
            r.detection_enabled = dr.detection_enabled;
            r.poll_interval_secs = dr.poll_interval_secs;
            r.update_delay_secs = dr.update_delay_secs;
            r.percent_threshold = dr.percent_threshold;
            r.wait_for_close = dr.wait_for_close;
            r.pause_countdown_while_paused = dr.pause_countdown_while_paused;
            r.ask_confirmation = dr.ask_confirmation;
            r.ignore_outside_library = dr.ignore_outside_library;
            r.episode_ahead = dr.episode_ahead;
        }
        SettingsPage::Playback => s.mpv = d.mpv,
        SettingsPage::Network => {
            s.proxy = d.proxy;
            s.history = d.history;
        }
        SettingsPage::Torrents
        | SettingsPage::Import
        | SettingsPage::Shortcuts
        | SettingsPage::About => {}
    }
}

/// Reset one tab of Settings > Torrents.
pub(crate) fn reset_torrents(tab: TorrentTab, t: &mut TorrentSettings) {
    let d = TorrentSettings::default();
    match tab {
        TorrentTab::Discovery => t.discovery = d.discovery,
        TorrentTab::Downloads => {
            t.download = d.download;
            t.filter.archive_limit = d.filter.archive_limit;
        }
        TorrentTab::Clients => t.clients = d.clients,
        TorrentTab::Filters | TorrentTab::Cache => {}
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
        s.recognition.notify_recognized = !s.recognition.notify_recognized;
        reset_settings(SettingsPage::Library, &mut s);
        assert_eq!(s.library.folders.len(), 1);
        assert_eq!(s.library.match_rules.len(), 1);
        assert_eq!(
            s.library.rescan_minutes,
            LibrarySettings::default().rescan_minutes
        );
        assert_eq!(s.recognition.percent_threshold, 85);
        // Notifications belong to General.
        assert_ne!(
            s.recognition.notify_recognized,
            RecognitionSettings::default().notify_recognized
        );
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
        reset_torrents(TorrentTab::Clients, &mut t);
        reset_torrents(TorrentTab::Downloads, &mut t);
        assert_eq!(t.clients, TorrentSettings::default().clients);
        assert_eq!(
            t.filter.archive_limit,
            TorrentSettings::default().filter.archive_limit
        );
        assert_ne!(t.filter.enabled, TorrentSettings::default().filter.enabled);
        assert!(!resettable(SettingsPage::Torrents, TorrentTab::Filters));
        assert!(resettable(SettingsPage::Library, TorrentTab::Filters));
    }
}
