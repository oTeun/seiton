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

/// 18.3 (#165): episodes that automatic downloads sent to the client, or put in the queue on
/// hold when it starts on a button (`held`, #285). Clicking opens the Torrents page.
pub fn automatic_downloads(titles: &[String], held: bool) -> Option<Notification> {
    let n = titles.len();
    if n == 0 {
        return None;
    }
    let title = match (n, held) {
        (1, false) => "New episode downloading".to_string(),
        (n, false) => format!("{n} new episodes downloading"),
        (1, true) => "New episode added to the queue".to_string(),
        (n, true) => format!("{n} new episodes added to the queue"),
    };
    Some(Notification {
        kind: NotificationKind::NewTorrents,
        title,
        body: limit_text(&titles.join("\n"), 255),
    })
}

pub fn download_error(message: &str) -> Notification {
    Notification {
        kind: NotificationKind::DownloadError,
        title: "Seiton".into(),
        body: format!("Torrent download error: {message}"),
    }
}

/// Downloads wait for a closed API client (#285, 18.3). Once per wait; the app adds a
/// "Start {client}" button when an executable is known.
pub fn client_offline(client: &str, jobs: usize) -> Notification {
    Notification {
        kind: NotificationKind::ClientOffline,
        title: if jobs == 1 {
            format!("1 download is waiting for {client}")
        } else {
            format!("{jobs} downloads are waiting for {client}")
        },
        body: if client == "qBittorrent" {
            "They go on by themselves when qBittorrent runs with its Web UI on (Tools > Options \
             > Web UI)."
                .into()
        } else {
            format!("They go on by themselves when {client} runs.")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_the_client_says_how_many() {
        let one = client_offline("qBittorrent", 1);
        assert_eq!(one.kind, NotificationKind::ClientOffline);
        assert_eq!(one.title, "1 download is waiting for qBittorrent");
        assert!(one.body.contains("Web UI"));
        let three = client_offline("Transmission", 3);
        assert_eq!(three.title, "3 downloads are waiting for Transmission");
        assert_eq!(
            three.body,
            "They go on by themselves when Transmission runs."
        );
    }

    #[test]
    fn automatic_download_texts() {
        assert_eq!(automatic_downloads(&[], false), None);
        let one = automatic_downloads(&["Dandadan · 19".into()], false).unwrap();
        assert_eq!(one.title, "New episode downloading");
        assert_eq!(one.body, "Dandadan · 19");
        assert_eq!(one.kind, NotificationKind::NewTorrents);
        let two = automatic_downloads(&["A · 1".into(), "B · 2".into()], false).unwrap();
        assert_eq!(two.title, "2 new episodes downloading");
        assert_eq!(two.body, "A · 1\nB · 2");
        // #285: a queue that starts on a button does not download yet.
        let held = automatic_downloads(&["A · 1".into(), "B · 2".into()], true).unwrap();
        assert_eq!(held.title, "2 new episodes added to the queue");
        let one = automatic_downloads(&["A · 1".into()], true).unwrap();
        assert_eq!(one.title, "New episode added to the queue");
    }
}
