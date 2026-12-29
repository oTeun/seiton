//! The rows of the Torrents page (#438): Seiton's own downloads, with what their client says
//! about them. Torrents somebody else added to the client are not here.

use std::cmp::Ordering;
use std::collections::HashMap;

use seiton_core::AnimeId;
use seiton_torrent::ClientKind;
use seiton_torrent::clients::{ClientTorrent, TorrentStatus};
use seiton_torrent::download::{DownloadRequest, DownloadState};
use seiton_ui::icons::Icon;

use crate::episode_downloads::{HANDOFF_SECS, Transfers, transfer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Group {
    Failed,
    OnHold,
    Downloading,
    Seeding,
    Paused,
    Finished,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::Failed,
        Group::OnHold,
        Group::Downloading,
        Group::Seeding,
        Group::Paused,
        Group::Finished,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Failed => "Failed",
            Group::OnHold => "On hold",
            Group::Downloading => "Downloading",
            Group::Seeding => "Seeding",
            Group::Paused => "Paused",
            Group::Finished => "Finished",
        }
    }

    /// What the buttons of a row, and of the whole group, do.
    pub fn actions(self) -> &'static [Action] {
        match self {
            Group::Failed => &[Action::Retry],
            Group::OnHold => &[Action::Start, Action::Remove],
            Group::Downloading => &[Action::Pause],
            Group::Seeding => &[Action::Stop],
            Group::Paused => &[Action::Resume],
            Group::Finished => &[Action::Remove],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Retry,
    Start,
    Pause,
    Stop,
    Resume,
    Remove,
    RemoveWithFiles,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Retry => "Retry",
            Action::Start => "Start",
            Action::Pause => "Pause",
            Action::Stop => "Stop seeding",
            Action::Resume => "Resume",
            Action::Remove => "Remove",
            Action::RemoveWithFiles => "Remove with files\u{2026}",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Action::Retry => Icon::Sync,
            Action::Start | Action::Resume => Icon::Download,
            Action::Pause => Icon::Pause,
            Action::Stop => Icon::Stop,
            Action::Remove | Action::RemoveWithFiles => Icon::Trash,
        }
    }
}

/// One torrent.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    /// The newest download of this torrent; a batch can have several.
    pub id: i64,
    pub ids: Vec<i64>,
    pub group: Group,
    pub media_id: Option<AnimeId>,
    pub episodes: Option<(u32, u32)>,
    /// The release name.
    pub release: String,
    /// The torrent's own page.
    pub link: Option<String>,
    pub client: ClientKind,
    /// In the queue, where it can still be held.
    pub queued: bool,
    /// Why it failed, or why it is tried again later.
    pub error: Option<String>,
    pub destination: Option<std::path::PathBuf>,
    pub transfer: Option<ClientTorrent>,
}

impl Row {
    /// For the bar: nothing for a torrent that is complete, or that never started.
    pub fn progress(&self) -> Option<f32> {
        let at = self.transfer.as_ref().map(|t| t.progress as f32);
        match self.group {
            Group::Downloading => Some(at.unwrap_or(0.0)),
            Group::Failed | Group::Paused => at,
            Group::OnHold | Group::Seeding | Group::Finished => None,
        }
    }

    pub fn down(&self) -> u64 {
        self.transfer.as_ref().map_or(0, |t| t.download_speed)
    }

    pub fn up(&self) -> u64 {
        self.transfer.as_ref().map_or(0, |t| t.upload_speed)
    }

    pub fn size(&self) -> u64 {
        self.transfer.as_ref().map_or(0, |t| t.size)
    }

    pub fn seeds(&self) -> Option<i64> {
        self.transfer.as_ref().map(|t| t.seeds)
    }

    /// Seconds left, while it comes in and the client knows.
    pub fn left(&self) -> Option<i64> {
        let eta = self.transfer.as_ref()?.eta;
        // qBittorrent says 100 days when it does not know.
        (self.group == Group::Downloading && eta > 0 && eta < 8_640_000).then_some(eta)
    }

    /// Whether `action` does something here.
    pub fn takes(&self, action: Action) -> bool {
        match action {
            Action::Pause if self.group == Group::Downloading => {
                self.queued || self.transfer.is_some()
            }
            Action::Remove => true,
            Action::RemoveWithFiles => self.transfer.is_some(),
            action => self.group != Group::Finished && self.group.actions().contains(&action),
        }
    }

    /// Where its files are, or will be.
    pub fn folder(&self) -> Option<std::path::PathBuf> {
        self.destination.clone().or_else(|| {
            let path = std::path::Path::new(&self.transfer.as_ref()?.content_path);
            path.parent().map(Into::into)
        })
    }
}

/// The group of a download, `None` when it is not (or no longer) in Seiton's care.
fn group_of(
    d: &DownloadRequest,
    t: Option<&ClientTorrent>,
    asked: bool,
    now: i64,
) -> Option<Group> {
    Some(match d.state {
        DownloadState::Cancelled => return None,
        DownloadState::Failed => Group::Failed,
        DownloadState::Held => Group::OnHold,
        s if s.is_active() => Group::Downloading,
        // Another application tells nothing about it.
        _ if d.client == ClientKind::External => Group::Finished,
        _ => match t {
            Some(t) if t.error.is_some() => Group::Failed,
            Some(t) if t.status == TorrentStatus::Seeding => Group::Seeding,
            Some(t) if t.progress >= 1.0 => Group::Finished,
            Some(t) if matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped) => {
                Group::Paused
            }
            Some(_) => Group::Downloading,
            // Just sent, and not in the client's list yet.
            None if asked && now - d.updated_at < HANDOFF_SECS => Group::Downloading,
            // Removed in the client, or the client was not asked yet.
            None => return None,
        },
    })
}

/// The downloads as rows, one for each torrent.
pub(super) fn rows<'a>(
    jobs: &[DownloadRequest],
    transfers: impl Fn(ClientKind) -> Transfers<'a>,
    now: i64,
) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut seen: HashMap<(ClientKind, String), usize> = HashMap::new();
    for d in jobs {
        let t = transfer(d, &transfers).filter(|_| !d.state.is_active());
        let Some(group) = group_of(d, t, transfers(d.client).is_some(), now) else {
            continue;
        };
        if let Some(t) = t {
            // Episodes of one batch are downloads of the same torrent.
            let key = (d.client, t.hash.to_lowercase());
            if let Some(&at) = seen.get(&key) {
                let row = &mut out[at];
                row.ids.push(d.id);
                row.id = d.id;
                row.episodes = match (row.episodes, d.episode) {
                    (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                    (a, b) => a.or(b),
                };
                continue;
            }
            seen.insert(key, out.len());
        }
        out.push(Row {
            id: d.id,
            ids: vec![d.id],
            group,
            media_id: d.media_id,
            episodes: d.episode,
            release: d.title.clone(),
            link: d.info_link.clone().filter(|l| l.starts_with("http")),
            client: d.client,
            queued: d.state == DownloadState::Queued,
            error: match t {
                Some(t) => t.error.clone(),
                None => d.last_error.clone(),
            },
            destination: d.destination.clone(),
            transfer: t.cloned(),
        });
    }
    let ahead = transfers(ClientKind::Builtin).unwrap_or_default();
    out.extend(ahead.iter().filter_map(preload_row));
    out
}

/// The next episode, fetched while the one before it plays (#415). It has no [`DownloadRequest`]
/// yet, but is a download like any other to the user.
fn preload_row(t: &ClientTorrent) -> Option<Row> {
    let of = t.preload?;
    // Downloads count up from 1.
    let id = -1 - i64::from_str_radix(t.hash.get(..15)?, 16).ok()?;
    Some(Row {
        id,
        ids: Vec::new(),
        group: match t.status {
            _ if t.error.is_some() => Group::Failed,
            TorrentStatus::Paused | TorrentStatus::Stopped => Group::Paused,
            _ => Group::Downloading,
        },
        media_id: Some(of.media_id),
        episodes: Some((of.episode, of.episode)),
        release: t.name.clone(),
        link: None,
        client: ClientKind::Builtin,
        queued: false,
        error: t.error.clone(),
        destination: None,
        transfer: Some(t.clone()),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Column {
    #[default]
    Title,
    Progress,
    Speed,
    Left,
    Size,
    Seeds,
}

/// Order within a group: by `by`, what is not known last either way, then by title and episode.
pub(super) fn compare(a: (&Row, &str), b: (&Row, &str), by: Column, ascending: bool) -> Ordering {
    let key = |r: &Row| -> Option<i64> {
        match by {
            Column::Title => None,
            Column::Progress => r.progress().map(|p| (p * 10_000.0) as i64),
            Column::Speed => r.transfer.as_ref().map(|_| (r.down() + r.up()) as i64),
            Column::Left => r.left(),
            Column::Size => r.transfer.as_ref().map(|t| t.size as i64),
            Column::Seeds => r.seeds(),
        }
    };
    let titles = || {
        let by_title = a.1.to_lowercase().cmp(&b.1.to_lowercase());
        by_title.then(a.0.episodes.cmp(&b.0.episodes))
    };
    let turn = |o: Ordering| if ascending { o } else { o.reverse() };
    match (key(a.0), key(b.0)) {
        _ if by == Column::Title => turn(titles()),
        (Some(x), Some(y)) => turn(x.cmp(&y)).then_with(titles),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => titles(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_torrent::clients::PreloadOf;

    const NOW: i64 = 1_000_000;

    fn job(id: i64, state: DownloadState, hash: &str, episode: u32) -> DownloadRequest {
        DownloadRequest {
            id,
            state,
            info_hash: Some(hash.to_uppercase()),
            media_id: Some(AnimeId(1)),
            episode: Some((episode, episode)),
            client: ClientKind::QBittorrent,
            updated_at: NOW - 3600,
            ..Default::default()
        }
    }

    fn at(hash: &str, progress: f64, status: TorrentStatus) -> ClientTorrent {
        ClientTorrent {
            name: String::new(),
            hash: hash.into(),
            size: 10,
            progress,
            download_speed: 5,
            upload_speed: 3,
            eta: 8_640_000,
            seeds: 4,
            status,
            error: None,
            content_path: "/anime/Show/Show - 01.mkv".into(),
            preload: None,
        }
    }

    fn group(d: &DownloadRequest, t: Transfers) -> Option<Group> {
        rows(std::slice::from_ref(d), |_| t, NOW)
            .first()
            .map(|r| r.group)
    }

    #[test]
    fn downloads_are_grouped_by_what_happens_to_them() {
        use DownloadState::*;
        use TorrentStatus as T;
        let of = |state| group(&job(1, state, "a", 1), Some(&[]));
        assert_eq!(of(Failed), Some(Group::Failed));
        assert_eq!(of(Held), Some(Group::OnHold));
        assert_eq!(of(Queued), Some(Group::Downloading));
        assert_eq!(of(AwaitingFiles), Some(Group::Downloading));
        assert_eq!(of(Cancelled), None);

        let sent = job(1, HandedOff, "a", 1);
        let says = |p, status| group(&sent, Some(&[at("a", p, status)]));
        assert_eq!(says(0.4, T::Downloading), Some(Group::Downloading));
        assert_eq!(says(0.4, T::Other), Some(Group::Downloading));
        assert_eq!(says(0.4, T::Paused), Some(Group::Paused));
        assert_eq!(says(1.0, T::Seeding), Some(Group::Seeding));
        assert_eq!(says(1.0, T::Stopped), Some(Group::Finished));
        let refused = ClientTorrent {
            error: Some("no".into()),
            ..at("a", 0.4, T::Other)
        };
        assert_eq!(group(&sent, Some(&[refused])), Some(Group::Failed));
    }

    #[test]
    fn a_torrent_the_client_does_not_have_is_gone() {
        let mut sent = job(1, DownloadState::HandedOff, "a", 1);
        assert_eq!(group(&sent, Some(&[])), None);
        sent.updated_at = NOW - 2;
        assert_eq!(group(&sent, Some(&[])), Some(Group::Downloading));
        // Not asked yet: nothing is known.
        assert_eq!(group(&sent, None), None);
        // Another application never says anything.
        sent.client = ClientKind::External;
        assert_eq!(group(&sent, None), Some(Group::Finished));
    }

    #[test]
    fn a_preload_is_a_row_like_any_other() {
        let hash = "f".repeat(40);
        let t = ClientTorrent {
            name: "[Group] Show - 04".into(),
            preload: Some(PreloadOf {
                media_id: AnimeId(1),
                episode: 4,
            }),
            ..at(&hash, 0.5, TorrentStatus::Downloading)
        };
        let row = |t: &ClientTorrent| {
            let mut rows = rows(&[], |_| Some(std::slice::from_ref(t)), NOW);
            assert_eq!(rows.len(), 1);
            rows.remove(0)
        };
        let runs = row(&t);
        assert!(runs.id < 0 && runs.ids.is_empty());
        assert_eq!(
            (runs.group, runs.episodes),
            (Group::Downloading, Some((4, 4)))
        );
        assert_eq!(runs.progress(), Some(0.5));
        assert!(runs.takes(Action::Pause) && runs.takes(Action::RemoveWithFiles));
        let waits = row(&ClientTorrent {
            status: TorrentStatus::Paused,
            ..t
        });
        assert_eq!(waits.group, Group::Paused);
        assert!(waits.takes(Action::Resume));
    }

    #[test]
    fn a_batch_is_one_row() {
        let jobs = [
            job(1, DownloadState::Done, "a", 3),
            job(2, DownloadState::Done, "b", 9),
            job(5, DownloadState::Done, "a", 1),
        ];
        let list = [
            at("a", 1.0, TorrentStatus::Seeding),
            at("b", 1.0, TorrentStatus::Seeding),
            // Not Seiton's.
            at("c", 1.0, TorrentStatus::Seeding),
        ];
        let rows = rows(&jobs, |_| Some(&list), NOW);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].id, &rows[0].ids[..]), (5, &[1, 5][..]));
        assert_eq!(rows[0].episodes, Some((1, 3)));
        assert_eq!(rows[0].folder(), Some("/anime/Show".into()));
        assert_eq!(rows[0].left(), None);
    }

    #[test]
    fn a_row_only_takes_what_works() {
        let row =
            |state, t: &[ClientTorrent]| rows(&[job(1, state, "a", 1)], |_| Some(t), NOW).remove(0);
        let queued = row(DownloadState::Queued, &[]);
        assert!(queued.takes(Action::Pause) && queued.takes(Action::Remove));
        assert!(!queued.takes(Action::RemoveWithFiles) && !queued.takes(Action::Resume));
        // On its way to the client: too late to hold.
        assert!(!row(DownloadState::Adding, &[]).takes(Action::Pause));
        let seeding = [at("a", 1.0, TorrentStatus::Seeding)];
        let seeding = row(DownloadState::Done, &seeding);
        assert!(seeding.takes(Action::Stop) && seeding.takes(Action::RemoveWithFiles));
        assert!(!seeding.takes(Action::Pause));
        assert_eq!(seeding.progress(), None);

        let held = row(DownloadState::Held, &[]);
        assert_eq!(Group::OnHold.actions(), [Action::Start, Action::Remove]);
        assert!(held.takes(Action::Start) && held.takes(Action::Remove));
        assert!(!held.takes(Action::RemoveWithFiles));
        assert_eq!(Group::Failed.actions(), [Action::Retry]);
        assert_eq!(Group::Downloading.actions(), [Action::Pause]);
        assert_eq!(Group::Seeding.actions(), [Action::Stop]);
        assert_eq!(Group::Paused.actions(), [Action::Resume]);
        assert_eq!(Group::Finished.actions(), [Action::Remove]);
    }

    #[test]
    fn unknown_values_sort_last() {
        let list = [
            at("a", 0.2, TorrentStatus::Downloading),
            at("b", 0.7, TorrentStatus::Downloading),
        ];
        let jobs = [
            job(1, DownloadState::HandedOff, "a", 1),
            job(2, DownloadState::HandedOff, "b", 2),
            job(3, DownloadState::Queued, "c", 3),
        ];
        let rows = rows(&jobs, |_| Some(&list), NOW);
        let order = |by, ascending| {
            let mut v: Vec<&Row> = rows.iter().collect();
            v.sort_by(|a, b| compare((a, "Show"), (b, "Show"), by, ascending));
            v.iter().map(|r| r.id).collect::<Vec<_>>()
        };
        assert_eq!(order(Column::Title, true), [1, 2, 3]);
        assert_eq!(order(Column::Title, false), [3, 2, 1]);
        assert_eq!(order(Column::Size, false), [1, 2, 3]);
        assert_eq!(order(Column::Progress, true), [3, 1, 2]);
        assert_eq!(order(Column::Progress, false), [2, 1, 3]);
    }
}
