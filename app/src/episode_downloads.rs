//! Downloading one episode from its card (#438), on the anime page and the Schedule: how far it
//! is, and what a click does. The release is chosen by the torrent service, the same way as for
//! automatic downloads.

use gpui::{Context, EventEmitter};
use seiton_core::AnimeId;
use seiton_torrent::clients::{ClientError, ClientTorrent, TorrentStatus};
use seiton_torrent::download::{DownloadRequest, DownloadState};
use seiton_torrent::follow::Show;
use seiton_torrent::pick::Want;
use seiton_torrent::{ClientKind, TransferAction};
use seiton_ui::episode::EpisodeAction;
use std::time::Duration;

use crate::nav::Page;
use crate::state::AppState;

/// No release fits: the user has to look for one. The [`Shell`](crate::shell::Shell) opens the
/// Find torrents drawer.
pub struct ReleaseNotFound {
    pub id: AnimeId,
    pub episode: u32,
}

impl EventEmitter<ReleaseNotFound> for AppState {}

/// How long after a hand-off a transfer the client does not list is still on its way.
pub(crate) const HANDOFF_SECS: i64 = 20;
const POLL: Duration = Duration::from_secs(5);

/// The download of an episode that has no file yet.
#[derive(Clone, Debug, PartialEq)]
pub enum EpisodeDownload {
    Searching,
    /// In the queue, or just handed to the client.
    Waiting,
    /// On hold until the user starts it (#285): the job.
    Held(i64),
    Failed(i64),
    Running {
        progress: f32,
        paused: bool,
        client: ClientKind,
        hash: String,
    },
    /// All there; the library scan will find it.
    Complete,
}

impl EpisodeDownload {
    pub fn action(&self) -> EpisodeAction {
        match self {
            Self::Searching => EpisodeAction::Searching,
            Self::Waiting | Self::Complete => EpisodeAction::Wait,
            Self::Failed(_) => EpisodeAction::Retry,
            Self::Held(_) => EpisodeAction::Held,
            Self::Running { paused: true, .. } => EpisodeAction::Resume,
            Self::Running { .. } => EpisodeAction::Pause,
        }
    }

    /// For the bar along the picture; `None`: no bar.
    pub fn progress(&self) -> Option<f32> {
        match self {
            Self::Searching | Self::Failed(_) | Self::Held(_) => None,
            Self::Waiting => Some(0.0),
            Self::Running { progress, .. } => Some(*progress),
            Self::Complete => Some(1.0),
        }
    }

    /// The tooltip of the ring.
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Searching => "Searching\u{2026}",
            Self::Waiting | Self::Complete => "Downloading",
            Self::Held(_) => "Start download",
            Self::Failed(_) => "Retry",
            Self::Running { paused: true, .. } => "Resume",
            Self::Running { .. } => "Pause",
        }
    }
}

/// What a client does now: `None` while that is not known.
pub(crate) type Transfers<'a> = Option<&'a [ClientTorrent]>;

/// The download of episode `n` of `id`, of the newest job that has it.
fn episode_download<'a>(
    jobs: &[DownloadRequest],
    transfers: impl Fn(ClientKind) -> Transfers<'a>,
    (id, n): (AnimeId, u32),
    now: i64,
) -> Option<EpisodeDownload> {
    let job = jobs
        .iter()
        .filter(|d| d.media_id == Some(id) && d.state != DownloadState::Cancelled)
        .filter(|d| d.episode.is_some_and(|(a, b)| (a..=b).contains(&n)))
        .max_by_key(|d| d.id)?;
    let state = match job.state {
        DownloadState::Held => EpisodeDownload::Held(job.id),
        DownloadState::Failed => EpisodeDownload::Failed(job.id),
        s if s.is_active() => EpisodeDownload::Waiting,
        _ => {
            let recent = now - job.updated_at < HANDOFF_SECS;
            // Another application tells nothing about it.
            if job.client == ClientKind::External {
                return None;
            }
            let Some(t) = transfer(job, &transfers) else {
                // Removed in the client, or its file was deleted long after.
                return recent.then_some(EpisodeDownload::Waiting);
            };
            if t.progress >= 1.0 {
                EpisodeDownload::Complete
            } else {
                EpisodeDownload::Running {
                    progress: t.progress as f32,
                    // One that stopped with an error goes on the same way.
                    paused: t.error.is_some()
                        || matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped),
                    client: job.client,
                    hash: t.hash.clone(),
                }
            }
        }
    };
    Some(state)
}

/// What the client of a job that was handed to it says about it.
pub(crate) fn transfer<'a>(
    job: &DownloadRequest,
    transfers: &impl Fn(ClientKind) -> Transfers<'a>,
) -> Option<&'a ClientTorrent> {
    let hash = job.info_hash.as_deref()?;
    transfers(job.client)?
        .iter()
        .find(|t| t.hash.eq_ignore_ascii_case(hash))
}

impl AppState {
    /// What `client` said last, `None` when it was not asked.
    pub(crate) fn transfers_of(&self, client: ClientKind) -> Transfers<'_> {
        let t = &self.torrent;
        if client == ClientKind::Builtin {
            return Some(&t.builtin_transfers);
        }
        // Only the selected client is asked.
        let known = t.transfers.as_deref();
        known.filter(|_| client == t.settings.download.client)
    }

    /// The download of an episode without a file, `None` when there is none.
    pub fn episode_download(&self, id: AnimeId, n: u32) -> Option<EpisodeDownload> {
        if self.torrent.searching.contains(&(id, n)) {
            return Some(EpisodeDownload::Searching);
        }
        let jobs = &self.torrent.downloads;
        episode_download(jobs, |c| self.transfers_of(c), (id, n), Self::now())
    }

    /// Episodes of `id` with a download under way, or done and not in the library yet (#432).
    pub fn episodes_on_their_way(&self, id: AnimeId) -> Vec<u32> {
        let jobs = self.torrent.downloads.iter();
        let jobs = jobs.filter(|d| d.media_id == Some(id));
        let mut episodes: Vec<u32> = jobs
            .filter_map(|d| d.episode)
            .flat_map(|(first, last)| first..=last)
            .collect();
        episodes.sort_unstable();
        episodes.dedup();
        episodes.retain(|n| {
            let download = self.episode_download(id, *n);
            download.is_some_and(|d| !matches!(d, EpisodeDownload::Failed(_)))
        });
        episodes
    }

    /// Download the best release of an episode (`last`: a show that came out at once, up to that
    /// episode), or carry on with its download: what a click on its card does.
    pub fn click_download(
        &mut self,
        id: AnimeId,
        n: u32,
        last: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        match self.episode_download(id, n) {
            None => self.start_episode_download(id, n, last, cx),
            Some(EpisodeDownload::Held(job)) => self.services.torrents.start_download(job),
            Some(EpisodeDownload::Failed(job)) => self.services.torrents.retry_download(job),
            Some(EpisodeDownload::Running {
                paused,
                client,
                hash,
                ..
            }) => {
                let action = if paused {
                    TransferAction::Resume
                } else {
                    TransferAction::Pause
                };
                self.act_on_transfers(client, vec![hash], action, Vec::new(), cx);
            }
            Some(
                EpisodeDownload::Searching | EpisodeDownload::Waiting | EpisodeDownload::Complete,
            ) => {}
        }
    }

    /// Do `action` with transfers of `client`, and ask it at once what came of it. The downloads
    /// `forget` go once it did.
    pub fn act_on_transfers(
        &mut self,
        client: ClientKind,
        hashes: Vec<String>,
        action: TransferAction,
        forget: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let svc = self.services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            svc.transfer_action(client, hashes, action).await?;
            forget.into_iter().for_each(|id| svc.remove_download(id));
            svc.transfers(client).await.map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(Some(list))) => s.set_transfers(client, Ok(list), cx),
                    Ok(Err(e)) => {
                        s.flash(e, true);
                        cx.notify();
                    }
                    _ => {}
                }
                if action == TransferAction::RemoveWithFiles {
                    s.scan_library(false, false, cx);
                }
            });
        })
        .detach();
    }

    fn start_episode_download(
        &mut self,
        id: AnimeId,
        n: u32,
        last: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.torrent.searching.insert((id, n));
        self.torrent.version += 1;
        cx.notify();
        let page = self.page();
        let svc = self.services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            let want = match last {
                Some(last) => Want::Show(last),
                None => svc.want_episode(id, n),
            };
            svc.download_episode(id, want).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.torrent.searching.remove(&(id, n));
                s.torrent.downloads = s.services.torrents.downloads();
                s.torrent.version += 1;
                match result {
                    Ok(Ok(true)) => {}
                    // Elsewhere by now: the drawer would come out of nowhere.
                    Ok(Ok(false)) if s.page() != page => {
                        let title = s.display_title(id);
                        s.flash(format!("No release found for {title} \u{b7} {n}"), true);
                    }
                    Ok(Ok(false)) => cx.emit(ReleaseNotFound { id, episode: n }),
                    Ok(Err(e)) => s.flash(e, true),
                    Err(e) => s.flash(e.to_string(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Take in what a client says about its transfers.
    fn set_transfers(
        &mut self,
        client: ClientKind,
        list: Result<Vec<ClientTorrent>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        // The built-in client sends its own, and another one can be selected by now.
        if client != self.torrent.settings.download.client || !polls_transfers(client) {
            return;
        }
        // Out of reach: what it said last stays on screen.
        let (list, out_of_reach) = match list {
            Ok(list) => (Some(list), None),
            Err(e) => (self.torrent.transfers.clone(), Some(e)),
        };
        let t = &mut self.torrent;
        if t.transfers != list || t.out_of_reach != out_of_reach {
            t.transfers = list;
            t.out_of_reach = out_of_reach;
            t.version += 1;
            cx.notify();
        }
    }

    /// Whether something handed to the selected client is still coming in.
    fn has_running_transfer(&self) -> bool {
        let client = self.torrent.settings.download.client;
        let now = Self::now();
        self.torrent.downloads.iter().any(|d| {
            d.client == client
                && match d.state {
                    DownloadState::HandedOff => {
                        now - d.updated_at < HANDOFF_SECS
                            || self.torrent.transfers.is_none()
                            || transfer(d, &|c| self.transfers_of(c))
                                .is_some_and(|t| t.progress < 1.0)
                    }
                    s => s.is_active(),
                }
        })
    }

    /// Ask the selected client for its transfers every 5 s, while a page that shows them is open
    /// and, except on the Torrents page, something is coming in (15.4). Called when such a page
    /// draws. Not for an external application, which has none, nor for the built-in client.
    pub fn poll_transfers(&mut self, cx: &mut Context<Self>) {
        let wanted = |s: &Self| {
            polls_transfers(s.torrent.settings.download.client)
                && match s.page() {
                    Page::Torrents => true,
                    Page::Schedule | Page::Anime(_) => s.has_running_transfer(),
                    _ => false,
                }
        };
        if self.torrent.polling || !wanted(self) {
            return;
        }
        self.torrent.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some((client, task))) = this.update(cx, |s, cx| {
                    s.torrent.polling = wanted(s);
                    s.torrent.polling.then(|| {
                        let client = s.torrent.settings.download.client;
                        let svc = s.services.torrents.clone();
                        let task =
                            gpui_tokio::Tokio::spawn(
                                cx,
                                async move { svc.transfers(client).await },
                            );
                        (client, task)
                    })
                }) else {
                    return;
                };
                let list = match task.await {
                    Ok(Ok(list)) => Ok(list.unwrap_or_default()),
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(ClientError::Other(e.to_string())),
                };
                let _ = this.update(cx, |s, cx| s.set_transfers(client, list, cx));
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }

    /// Ask the selected client now, not at the next round of the poll.
    pub fn ask_client(&mut self, cx: &mut Context<Self>) {
        let client = self.torrent.settings.download.client;
        if !polls_transfers(client) {
            return;
        }
        let svc = self.services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.transfers(client).await });
        cx.spawn(async move |this, cx| {
            if let Ok(list) = task.await {
                let list = list.map(Option::unwrap_or_default);
                let _ = this.update(cx, |s, cx| s.set_transfers(client, list, cx));
            }
        })
        .detach();
    }

    /// Whether the selected client got downloads, but has not said yet what became of them.
    pub fn waits_for_transfers(&self) -> bool {
        let t = &self.torrent;
        let client = t.settings.download.client;
        let sent = |d: &DownloadRequest| {
            d.client == client && matches!(d.state, DownloadState::HandedOff | DownloadState::Done)
        };
        polls_transfers(client)
            && t.transfers.is_none()
            && t.out_of_reach.is_none()
            && t.downloads.iter().any(sent)
    }

    /// Read again what shows have of their own, and which episodes need a choice.
    pub fn refresh_automatic(&mut self, cx: &mut Context<Self>) {
        let shows = self.torrent_job(|svc| {
            (
                svc.shows(),
                svc.needs_choice(),
                svc.released_episode_hints(),
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok((shows, choices, released)) = shows.recv().await else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                let choices = choices.into_iter().collect();
                let t = &s.torrent;
                if t.shows != shows || t.choices != choices || t.released != released {
                    s.torrent.shows = shows;
                    s.torrent.choices = choices;
                    s.torrent.released = released;
                    s.torrent.version += 1;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Change what a show has of its own.
    pub fn edit_show(&mut self, id: AnimeId, f: impl FnOnce(&mut Show), cx: &mut Context<Self>) {
        self.services.torrents.edit_show(id, f);
        self.show_changed(cx);
    }

    /// Show an edit at once, not when the service says so.
    pub fn show_changed(&mut self, cx: &mut Context<Self>) {
        self.torrent.shows = self.services.torrents.shows();
        self.torrent.version += 1;
        cx.notify();
    }

    /// Whether new episodes of an anime on the Schedule are left alone: only for that show, not
    /// when nothing downloads by itself.
    pub fn downloads_off(&self, id: AnimeId) -> bool {
        self.torrent.settings.automatic.enabled
            && self.torrent.shows.get(&id).is_some_and(|s| !s.downloads)
    }
}

/// The clients that have to be asked for their transfers.
pub fn polls_transfers(client: ClientKind) -> bool {
    matches!(client, ClientKind::QBittorrent | ClientKind::Transmission)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: AnimeId = AnimeId(1);
    const NOW: i64 = 1_000_000;

    fn job(id: i64, episodes: (u32, u32), state: DownloadState) -> DownloadRequest {
        DownloadRequest {
            id,
            media_id: Some(A),
            episode: Some(episodes),
            state,
            client: ClientKind::QBittorrent,
            info_hash: Some(format!("AB{id}")),
            updated_at: NOW - 3600,
            ..Default::default()
        }
    }

    fn at(progress: f64, status: TorrentStatus) -> Vec<ClientTorrent> {
        vec![ClientTorrent {
            name: String::new(),
            hash: "ab1".into(),
            size: 1,
            progress,
            download_speed: 0,
            upload_speed: 0,
            eta: 0,
            seeds: 0,
            status,
            error: None,
            content_path: String::new(),
        }]
    }

    #[test]
    fn an_episode_follows_its_newest_download() {
        let of =
            |jobs: &[DownloadRequest], t: Transfers, n| episode_download(jobs, |_| t, (A, n), NOW);
        use DownloadState::*;
        assert_eq!(of(&[], None, 1), None);
        let queued = [job(1, (1, 1), Failed), job(2, (1, 3), Queued)];
        assert_eq!(of(&queued, None, 1), Some(EpisodeDownload::Waiting));
        assert_eq!(of(&queued, None, 3), Some(EpisodeDownload::Waiting));
        assert_eq!(of(&queued, None, 4), None);
        assert_eq!(
            of(&[job(1, (1, 1), Held)], None, 1),
            Some(EpisodeDownload::Held(1))
        );
        // Its own icon, and no bar: nothing is on its way.
        let held = EpisodeDownload::Held(1);
        assert_eq!(
            (held.action(), held.progress()),
            (EpisodeAction::Held, None)
        );
        assert_eq!(of(&[job(1, (1, 1), Cancelled)], None, 1), None);

        let sent = [job(1, (1, 1), HandedOff)];
        let run = at(0.4, TorrentStatus::Downloading);
        let action = |t: &[ClientTorrent]| of(&sent, Some(t), 1).map(|d| d.action());
        assert_eq!(action(&run), Some(EpisodeAction::Pause));
        let paused = at(0.4, TorrentStatus::Paused);
        assert_eq!(action(&paused), Some(EpisodeAction::Resume));
        let mut broken = at(0.4, TorrentStatus::Other);
        broken[0].error = Some("Files missing".into());
        assert_eq!(action(&broken), Some(EpisodeAction::Resume));
        assert_eq!(
            of(&sent, Some(&at(1.0, TorrentStatus::Seeding)), 1),
            Some(EpisodeDownload::Complete)
        );
        // Removed in the client: it can be downloaded again. Just sent: it is not there yet.
        assert_eq!(of(&sent, Some(&[]), 1), None);
        let mut fresh = sent.clone();
        fresh[0].updated_at = NOW - 2;
        assert_eq!(of(&fresh, Some(&[]), 1), Some(EpisodeDownload::Waiting));
        // Another application says nothing.
        fresh[0].client = ClientKind::External;
        assert_eq!(of(&fresh, None, 1), None);
    }
}
