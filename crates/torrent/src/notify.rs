//! Notification decisions and texts (section 18). The app shows them with
//! `seiton_platform::shell::notify`.

use crate::model::{AnimeLookup, ExaminedItem, ItemState};
use crate::util::limit_text;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotificationKind {
    /// Click: focus the window and open the Torrents page.
    NewTorrents,
    AutoDownloader,
    DownloadError,
    ClientOffline,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
}

/// 18.1: "New torrents available" for selected items (`items` are already the not yet
/// notified ones). `None` when nothing is selected.
pub fn new_torrents(items: &[&ExaminedItem], lookup: &dyn AnimeLookup) -> Option<Notification> {
    let mut found: BTreeMap<String, Vec<(u32, u32)>> = BTreeMap::new();
    for it in items.iter().filter(|i| i.state == ItemState::Selected) {
        let anime = it.media_id.and_then(|id| lookup.anime(id));
        let title = anime.map_or_else(|| it.parsed.title.clone(), |a| a.preferred_title.clone());
        let (mut low, high) = it.episode_range();
        if let Some(a) = anime {
            low = low.max(a.last_watched + 1);
        }
        let e = found.entry(title).or_default();
        if !e.contains(&(low, high)) {
            e.push((low, high));
        }
    }
    if found.is_empty() {
        return None;
    }
    let mut body = String::new();
    for (title, mut eps) in found {
        eps.sort();
        body.push_str("» ");
        body.push_str(&limit_text(&title, 32));
        for (low, high) in eps {
            if high == 0 {
                continue;
            }
            if low < high {
                body.push_str(&format!(" #{low}-{high}"));
            } else {
                body.push_str(&format!(" #{high}"));
            }
        }
        body.push('\n');
    }
    body.push_str("Click to see all.");
    Some(Notification {
        kind: NotificationKind::NewTorrents,
        title: "New torrents available".into(),
        body: limit_text(&body, 255),
    })
}

/// 18.3 (#165): episodes that automatic downloads sent to the client. Clicking opens the
/// Torrents page.
pub fn automatic_downloads(titles: &[String]) -> Option<Notification> {
    let n = titles.len();
    if n == 0 {
        return None;
    }
    let title = if n == 1 {
        "New episode downloading".to_string()
    } else {
        format!("{n} new episodes downloading")
    };
    Some(Notification {
        kind: NotificationKind::NewTorrents,
        title,
        body: limit_text(&titles.join("\n"), 255),
    })
}

/// 18.2: auto-downloader summary.
pub fn auto_downloader(n: usize, downloaded: bool) -> Option<Notification> {
    if n == 0 {
        return None;
    }
    let (ep, has) = if n == 1 {
        ("episode", "has")
    } else {
        ("episodes", "have")
    };
    let what = if downloaded {
        "been downloaded"
    } else {
        "been added to the queue"
    };
    Some(Notification {
        kind: NotificationKind::AutoDownloader,
        title: "Auto Downloader".into(),
        body: format!("{n} {ep} {has} {what}."),
    })
}

pub fn download_error(message: &str) -> Notification {
    Notification {
        kind: NotificationKind::DownloadError,
        title: "Seiton".into(),
        body: format!("Torrent download error: {message}"),
    }
}

pub fn client_offline(client: &str) -> Notification {
    Notification {
        kind: NotificationKind::ClientOffline,
        title: "Seiton".into(),
        body: if client == "qBittorrent" {
            "Cannot reach qBittorrent; downloads are queued. Start it and turn on its Web UI \
             (Tools > Options > Web UI)."
                .into()
        } else {
            format!("Cannot reach {client}; downloads are queued.")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_download_texts() {
        assert_eq!(automatic_downloads(&[]), None);
        let one = automatic_downloads(&["Dandadan · 19".into()]).unwrap();
        assert_eq!(one.title, "New episode downloading");
        assert_eq!(one.body, "Dandadan · 19");
        assert_eq!(one.kind, NotificationKind::NewTorrents);
        let two = automatic_downloads(&["A · 1".into(), "B · 2".into()]).unwrap();
        assert_eq!(two.title, "2 new episodes downloading");
        assert_eq!(two.body, "A · 1\nB · 2");
    }

    #[test]
    fn texts() {
        assert_eq!(
            auto_downloader(1, true).unwrap().body,
            "1 episode has been downloaded."
        );
        assert_eq!(
            auto_downloader(3, false).unwrap().body,
            "3 episodes have been added to the queue."
        );
        assert!(auto_downloader(0, true).is_none());
    }
}
