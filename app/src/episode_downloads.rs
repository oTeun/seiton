//! Downloading one episode from its card (#438), on the anime page and the Schedule: how far it
//! is, and what a click does. The release is chosen by the torrent service, the same way as for
//! automatic downloads.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Context, EventEmitter};
use seiton_core::AnimeId;
use seiton_torrent::clients::{ClientError, ClientTorrent, TorrentStatus};
use seiton_torrent::download::{
    CandidateDownload, DownloadIntent, DownloadPlan, DownloadRequest, DownloadState,
    ExistingDownload, plan_download, same_release, short_error,
};
use seiton_torrent::follow::Show;
use seiton_torrent::pick::Want;
use seiton_torrent::search::ProviderTorrent;
use seiton_torrent::{ClientKind, ClientWait, TransferAction};
use seiton_ui::episode::{EpisodeAction, Loading};

use crate::nav::Page;
use crate::state::AppState;

/// No release fits: the user has to pick one. The [`Shell`](crate::shell::Shell) opens the small
/// Releases card at the episode's button when it is still on screen.
pub struct ReleaseNotFound {
    pub id: AnimeId,
    pub episode: u32,
    pub last: Option<u32>,
    /// When true (#400, #401), picking a release also stars its group preference and starts
    /// streaming the episode immediately.
    pub play_on_pick: bool,
}

impl EventEmitter<ReleaseNotFound> for AppState {}

/// Playing an undownloaded episode when no torrent site has been chosen yet (#400, Decision 21).
#[derive(Clone, Copy, Debug)]
pub struct StreamNeedsProvider {
    pub id: AnimeId,
    pub episode: u32,
    pub start: Option<f64>,
}

impl EventEmitter<StreamNeedsProvider> for AppState {}

/// How long after a hand-off a transfer the client does not list is still on its way.
pub(crate) const HANDOFF_SECS: i64 = seiton_torrent::download::HANDOFF_SECS;
const POLL: Duration = Duration::from_secs(5);
const ETA_UNKNOWN: i64 = 8_640_000;

/// Why a queued download is waiting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitReason {
    /// Waiting its turn in the queue, fetching the `.torrent`, choosing files, or just handed off.
    Queued,
    /// Waiting for qBittorrent or Transmission to be started or come online.
    ClientOffline {
        client: ClientKind,
        starting: bool,
        can_start: bool,
    },
    /// Destination drive / folder root is disconnected.
    DriveOffline(PathBuf),
    /// Backing off after a transient error until `next_at` (unix seconds). A click tries `job`
    /// now.
    Retry {
        job: i64,
        reason: Option<String>,
        next_at: i64,
    },
}

/// The download of an episode that has no file yet.
#[derive(Clone, Debug, PartialEq)]
pub enum EpisodeDownload {
    /// Seiton is looking for this episode: `active == true` while an HTTP request runs right now,
    /// `active == false` while it is followed between scheduled checks.
    Searching { active: bool },
    /// In the queue, or just handed to the client.
    Waiting(WaitReason),
    /// On hold until the user starts it (#285): the job.
    Held(i64),
    /// Failed before the client had it: clicking retries from the start (`retry_download`).
    Failed { job: i64, reason: Option<String> },
    /// Failed in the client (partial data kept): clicking goes on (`TransferAction::Resume`).
    TransferFailed {
        progress: f32,
        reason: Option<String>,
        client: ClientKind,
        hash: String,
    },
    /// Handed off to qBittorrent or Transmission, which is currently unreachable.
    ClientOffline {
        client: ClientKind,
        starting: bool,
        can_start: bool,
        progress: Option<f32>,
    },
    Running {
        progress: f32,
        paused: bool,
        download_speed: u64,
        eta: Option<i64>,
        client: ClientKind,
        hash: String,
    },
    /// Finished (100%) outside the library folders.
    Downloaded,
    /// Finished (100%) inside a library folder, waiting for registration/scan.
    Complete,
}

/// What a click on the picture of an episode does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpisodeClick {
    Play,
    /// Seiton found no sure release: open them all.
    Pick,
    /// Start, pause, go on or try again ([`AppState::click_download`]).
    Download,
    /// Not aired yet, or on a disconnected drive.
    Nothing,
}

/// Where an episode stands, for the ring on its picture.
#[derive(Clone, Debug)]
pub struct EpisodeOffer {
    pub action: EpisodeAction,
    pub click: EpisodeClick,
    /// Only without a file.
    pub download: Option<EpisodeDownload>,
    /// How much of it is there, when it can play before all of it is.
    pub loading: Option<Loading>,
}

impl EpisodeOffer {
    fn new(
        file: bool,
        away: bool,
        upcoming: bool,
        download: Option<EpisodeDownload>,
        needs_pick: bool,
        preload: Option<f32>,
    ) -> Self {
        // What is there, or on a disconnected drive, is not downloaded again by a click.
        let download = download.filter(|_| !file && !away);
        let downloading = download.as_ref().is_some_and(EpisodeDownload::is_download);
        let loading = match &download {
            Some(EpisodeDownload::Running {
                client: ClientKind::Builtin,
                progress,
                paused,
                ..
            }) => Some(Loading {
                share: *progress,
                paused: *paused,
            }),
            _ if downloading || file || away => None,
            _ => preload.map(|share| Loading {
                share,
                paused: false,
            }),
        };
        let loading = loading.filter(|_| cfg!(feature = "stream-playback"));
        let click = if file || loading.is_some() {
            EpisodeClick::Play
        } else if away {
            EpisodeClick::Nothing
        } else if needs_pick && !downloading {
            EpisodeClick::Pick
        } else if !upcoming || download.is_some() {
            EpisodeClick::Download
        } else {
            EpisodeClick::Nothing
        };
        let action = match &download {
            _ if file || loading.is_some() => EpisodeAction::Play,
            Some(d) => d.action(),
            None if upcoming => EpisodeAction::NotAired,
            None => EpisodeAction::Download,
        };
        Self {
            action,
            click,
            download,
            loading,
        }
    }

    /// The tooltip of what a click does, when the download does not say it.
    pub fn plays(&self) -> bool {
        self.click == EpisodeClick::Play
    }
}

impl EpisodeDownload {
    /// Whether this represents an actual download job (not merely a search).
    pub fn is_download(&self) -> bool {
        !matches!(self, Self::Searching { .. })
    }

    pub fn action(&self) -> EpisodeAction {
        match self {
            Self::Searching { active: true } => EpisodeAction::Searching,
            Self::Searching { active: false } => EpisodeAction::Download,
            Self::Waiting(_) | Self::Complete | Self::Downloaded | Self::ClientOffline { .. } => {
                EpisodeAction::Wait
            }
            Self::Failed { .. } => EpisodeAction::Retry,
            Self::TransferFailed { .. } => EpisodeAction::Resume,
            Self::Held(_) => EpisodeAction::Held,
            Self::Running { paused: true, .. } => EpisodeAction::Resume,
            Self::Running { .. } => EpisodeAction::Pause,
        }
    }

    /// It is on its way, and can be stopped ([`AppState::stop_download`]).
    pub fn stops(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Waiting(_))
    }

    /// For the bar along the picture; `None`: no bar.
    pub fn progress(&self) -> Option<f32> {
        match self {
            Self::Searching { .. } | Self::Failed { .. } | Self::Held(_) => None,
            Self::Waiting(_) => Some(0.0),
            Self::TransferFailed { progress, .. } => Some(*progress),
            Self::ClientOffline { progress, .. } => *progress,
            Self::Running { progress, .. } => Some(*progress),
            Self::Complete | Self::Downloaded => Some(1.0),
        }
    }

    /// The tooltip of the ring.
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Searching { active: true } => "Searching\u{2026}",
            Self::Searching { active: false } => "Download",
            Self::Waiting(WaitReason::ClientOffline { client, .. })
            | Self::ClientOffline { client, .. } => match client {
                ClientKind::QBittorrent => "qBittorrent offline",
                ClientKind::Transmission => "Transmission offline",
                // Never offline (`wait_reason_of`, `polls_transfers`).
                ClientKind::Builtin | ClientKind::External => "Downloading",
            },
            Self::Waiting(WaitReason::Retry { .. }) => "Retry",
            Self::Waiting(_) | Self::Complete => "Downloading",
            Self::Downloaded => "Downloaded",
            Self::Held(_) => "Start download",
            Self::Failed { .. } => "Retry",
            Self::TransferFailed { .. } | Self::Running { paused: true, .. } => "Resume",
            Self::Running { .. } => "Pause",
        }
    }
}

/// Short state label for a release row in the Releases card and Find torrents drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowDownloadState {
    pub label: String,
    pub danger: bool,
    pub warning: bool,
    pub active: bool,
}

/// Derive the short row label ("62%", "Queued", "On hold", "Failed") for an unfinished download.
/// Returns `None` for cancelled, finished, external, or gone downloads.
pub(crate) fn row_download_state(
    job: &DownloadRequest,
    t: Option<&ClientTorrent>,
    now: i64,
) -> Option<RowDownloadState> {
    match job.state {
        DownloadState::Cancelled | DownloadState::Done => None,
        DownloadState::Held => Some(RowDownloadState {
            label: "On hold".into(),
            danger: false,
            warning: true,
            active: false,
        }),
        DownloadState::Failed => Some(RowDownloadState {
            label: "Failed".into(),
            danger: true,
            warning: false,
            active: false,
        }),
        DownloadState::Queued
        | DownloadState::Fetching
        | DownloadState::Adding
        | DownloadState::AwaitingFiles => Some(RowDownloadState {
            label: "Queued".into(),
            danger: false,
            warning: false,
            active: false,
        }),
        DownloadState::HandedOff => {
            if job.client == ClientKind::External {
                return None;
            }
            match t {
                Some(t) if t.progress >= 1.0 => None,
                Some(t) if t.error.is_some() => Some(RowDownloadState {
                    label: "Failed".into(),
                    danger: true,
                    warning: false,
                    active: false,
                }),
                Some(t) => Some(RowDownloadState {
                    label: format!("{}%", (t.progress * 100.0).floor() as u32),
                    danger: false,
                    warning: false,
                    active: true,
                }),
                None if now - job.updated_at < HANDOFF_SECS => Some(RowDownloadState {
                    label: "Queued".into(),
                    danger: false,
                    warning: false,
                    active: false,
                }),
                None => None,
            }
        }
    }
}

/// Find the newest unfinished Seiton download for the exact episodes `first..=last` of `id`.
/// Returns `None` when there is no download, it is finished, it was not started by Seiton, or
/// only a wider batch covers those episodes.
pub(crate) fn replaceable_download_with<'a>(
    jobs: &'a [DownloadRequest],
    transfers: &impl Fn(ClientKind) -> Transfers<'a>,
    (id, first, last): (AnimeId, u32, u32),
    now: i64,
) -> Option<(&'a DownloadRequest, RowDownloadState)> {
    let target: Vec<u32> = (first..=last).collect();
    let job = jobs
        .iter()
        .filter(|d| {
            d.started_by_seiton()
                && d.media_id == Some(id)
                && d.state != DownloadState::Cancelled
                && d.same_episodes(&target)
        })
        .max_by_key(|d| d.id)?;
    let state = row_download_state(job, transfer(job, transfers), now)?;
    Some((job, state))
}

/// Whether `t` matches an unfinished download, and its short row state.
pub(crate) fn release_row_state_with<'a>(
    jobs: &'a [DownloadRequest],
    transfers: &impl Fn(ClientKind) -> Transfers<'a>,
    hash: Option<&str>,
    link: &str,
    now: i64,
) -> Option<RowDownloadState> {
    let job = jobs
        .iter()
        .filter(|d| d.state != DownloadState::Cancelled)
        .filter(|d| same_release(d.effective_hash().as_deref(), &d.link, hash, link))
        .max_by_key(|d| d.id)?;
    row_download_state(job, transfer(job, transfers), now)
}

/// Whether downloading `candidates` (ticked together) would replace any existing unfinished
/// Seiton download. Torrents ticked together never replace each other.
pub(crate) fn selection_would_replace_with<'a>(
    jobs: &'a [DownloadRequest],
    transfers: &impl Fn(ClientKind) -> Transfers<'a>,
    candidates: &[CandidateDownload],
    on_disk: &[u32],
    queue_held: bool,
    now: i64,
) -> bool {
    if candidates.is_empty() {
        return false;
    }
    let existing: Vec<ExistingDownload> = jobs
        .iter()
        .filter(|d| d.state != DownloadState::Cancelled)
        .map(|d| {
            let list = transfers(d.client);
            let t = transfer(d, transfers);
            ExistingDownload::from_request(d, t, list.is_some(), now)
        })
        .collect();
    let intent = DownloadIntent::UserPick {
        allow_replace: true,
    };
    candidates.iter().any(|c| {
        matches!(
            plan_download(c, &existing, on_disk, intent, queue_held),
            DownloadPlan::Replace(_)
        )
    })
}

/// What a client does now: `None` while that is not known.
pub(crate) type Transfers<'a> = Option<&'a [ClientTorrent]>;

struct EvalContext<'a> {
    selected_client: ClientKind,
    client_waits: &'a [ClientWait],
    out_of_reach: Option<&'a ClientError>,
    builtin_error: Option<&'a str>,
    library_roots: &'a [PathBuf],
    now: i64,
}

fn wait_reason_of(job: &DownloadRequest, ctx: &EvalContext<'_>) -> WaitReason {
    if matches!(
        job.client,
        ClientKind::QBittorrent | ClientKind::Transmission
    ) && let Some(w) = ctx.client_waits.iter().find(|w| w.client == job.client)
    {
        return WaitReason::ClientOffline {
            client: job.client,
            starting: w.starting,
            can_start: w.can_start,
        };
    }
    if job.state == DownloadState::Queued {
        if job.attempts == 0
            && let Some(err) = job.last_error.as_deref()
            && let Some(root) = err.strip_suffix(" is not connected.")
        {
            return WaitReason::DriveOffline(PathBuf::from(root));
        }
        if job.attempts > 0
            && let Some(next_at) = job.next_attempt_at
        {
            return WaitReason::Retry {
                job: job.id,
                reason: job.last_error.as_deref().and_then(short_error),
                next_at,
            };
        }
    }
    WaitReason::Queued
}

fn is_download_inside_library(
    job: &DownloadRequest,
    t: Option<&ClientTorrent>,
    roots: &[PathBuf],
) -> bool {
    if roots.is_empty() {
        return false;
    }
    if let Some(t) = t
        && !t.content_path.is_empty()
        && seiton_library::is_inside_library(Path::new(&t.content_path), roots)
    {
        return true;
    }
    job.destination
        .as_deref()
        .is_some_and(|d| seiton_library::is_inside_library(d, roots))
}

/// The download of episodes `first..=last` of `id`, of the newest job covering the full range.
fn episode_download_with<'a>(
    jobs: &[DownloadRequest],
    transfers: impl Fn(ClientKind) -> Transfers<'a>,
    (id, first, last): (AnimeId, u32, u32),
    ctx: &EvalContext<'_>,
) -> Option<EpisodeDownload> {
    let job = jobs
        .iter()
        .filter(|d| d.media_id == Some(id) && d.state != DownloadState::Cancelled)
        .filter(|d| d.covers_range(first, last))
        .max_by_key(|d| d.id)?;
    let state = match job.state {
        DownloadState::Held => EpisodeDownload::Held(job.id),
        DownloadState::Failed => EpisodeDownload::Failed {
            job: job.id,
            reason: job.last_error.as_deref().and_then(short_error),
        },
        s if s.is_active() => {
            if job.client == ClientKind::Builtin
                && let Some(err) = ctx.builtin_error
            {
                EpisodeDownload::Failed {
                    job: job.id,
                    reason: short_error(err),
                }
            } else {
                EpisodeDownload::Waiting(wait_reason_of(job, ctx))
            }
        }
        _ => {
            let recent = ctx.now - job.updated_at < HANDOFF_SECS;
            // Another application tells nothing about it.
            if job.client == ClientKind::External {
                return None;
            }
            let t = transfer(job, &transfers);
            // Selected API client cannot be reached right now.
            if polls_transfers(job.client)
                && job.client == ctx.selected_client
                && let Some(err) = ctx.out_of_reach
            {
                let progress = t.map(|t| t.progress as f32);
                if t.is_some_and(|t| t.progress >= 1.0) {
                    return Some(if is_download_inside_library(job, t, ctx.library_roots) {
                        EpisodeDownload::Complete
                    } else {
                        EpisodeDownload::Downloaded
                    });
                }
                if err.is_unreachable() {
                    let wait = ctx.client_waits.iter().find(|w| w.client == job.client);
                    return Some(EpisodeDownload::ClientOffline {
                        client: job.client,
                        starting: wait.is_some_and(|w| w.starting),
                        can_start: wait.is_none_or(|w| w.can_start),
                        progress,
                    });
                }
                // Wrong password or client error: failure with its own words, never "offline".
                return Some(EpisodeDownload::TransferFailed {
                    progress: progress.unwrap_or(0.0),
                    reason: short_error(&err.to_string()),
                    client: job.client,
                    hash: t.map(|t| t.hash.clone()).unwrap_or_default(),
                });
            }
            let Some(t) = t else {
                // Removed in the client, or its file was deleted long after.
                return (job.state != DownloadState::Done && recent)
                    .then_some(EpisodeDownload::Waiting(WaitReason::Queued));
            };
            if t.progress >= 1.0 {
                if is_download_inside_library(job, Some(t), ctx.library_roots) {
                    EpisodeDownload::Complete
                } else {
                    EpisodeDownload::Downloaded
                }
            } else if let Some(err) = &t.error {
                EpisodeDownload::TransferFailed {
                    progress: t.progress as f32,
                    reason: short_error(err),
                    client: job.client,
                    hash: t.hash.clone(),
                }
            } else if job.client == ClientKind::Builtin
                && let Some(err) = ctx.builtin_error
            {
                EpisodeDownload::TransferFailed {
                    progress: t.progress as f32,
                    reason: short_error(err),
                    client: job.client,
                    hash: t.hash.clone(),
                }
            } else {
                let eta = (t.eta > 0 && t.eta < ETA_UNKNOWN).then_some(t.eta);
                EpisodeDownload::Running {
                    progress: t.progress as f32,
                    paused: matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped),
                    download_speed: t.download_speed,
                    eta,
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
    let hash = job.effective_hash()?;
    transfers(job.client)?
        .iter()
        .find(|t| t.hash.eq_ignore_ascii_case(&hash))
}

/// Info hash of a search result, from `info_hash` or extracted from its magnet link.
pub(crate) fn provider_torrent_hash(t: &ProviderTorrent) -> Option<String> {
    (!t.info_hash.is_empty())
        .then(|| t.info_hash.clone())
        .or_else(|| {
            t.item
                .magnet
                .as_deref()
                .and_then(seiton_torrent::magnet::extract_info_hash)
        })
        .or_else(|| seiton_torrent::magnet::extract_info_hash(&t.item.link))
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

    /// Unfinished Seiton download for the exact episodes `first..=last` of `id`, if any.
    pub(crate) fn replaceable_download_for(
        &self,
        id: AnimeId,
        first: u32,
        last: u32,
    ) -> Option<(&DownloadRequest, RowDownloadState)> {
        replaceable_download_with(
            &self.torrent.downloads,
            &|c| self.transfers_of(c),
            (id, first, last),
            Self::now(),
        )
    }

    /// Short download state for a search result row matching an unfinished download.
    pub(crate) fn release_row_state(&self, t: &ProviderTorrent) -> Option<RowDownloadState> {
        let hash = provider_torrent_hash(t);
        release_row_state_with(
            &self.torrent.downloads,
            &|c| self.transfers_of(c),
            hash.as_deref(),
            &t.item.link,
            Self::now(),
        )
    }

    /// Whether downloading `candidates` from Find torrents would replace an existing download.
    pub(crate) fn selection_would_replace(
        &self,
        media_id: AnimeId,
        candidates: &[CandidateDownload],
    ) -> bool {
        let on_disk = self.owned_episodes(media_id);
        let queue_held = self.torrent.settings.download.queue_start
            == seiton_torrent::settings::QueueStart::Manual;
        selection_would_replace_with(
            &self.torrent.downloads,
            &|c| self.transfers_of(c),
            candidates,
            &on_disk,
            queue_held,
            Self::now(),
        )
    }

    /// What there is to do with episode `n`: `file` in the library, on a drive that is `away`, not
    /// aired yet (`upcoming`).
    pub fn episode_offer(
        &self,
        id: AnimeId,
        n: u32,
        file: bool,
        away: bool,
        upcoming: bool,
    ) -> EpisodeOffer {
        let (download, pick) = if file || away {
            (None, false)
        } else {
            (self.episode_download(id, n), self.torrent.needs_pick(id, n))
        };
        let preload = self.preload_of(id, n).map(|t| t.progress as f32);
        EpisodeOffer::new(file, away, upcoming, download, pick, preload)
    }

    /// Episode `n` as it is fetched ahead of being asked for (#415).
    pub fn preload_of(&self, id: AnimeId, n: u32) -> Option<&ClientTorrent> {
        let of =
            |t: &&ClientTorrent| (t.preload).is_some_and(|p| (p.media_id, p.episode) == (id, n));
        self.torrent.builtin_transfers.iter().find(of)
    }

    /// The download of an episode without a file, `None` when there is none.
    pub fn episode_download(&self, id: AnimeId, n: u32) -> Option<EpisodeDownload> {
        self.episode_download_range(id, n, n)
    }

    /// The download of `first..=last` of `id`. An existing download always shows before
    /// "Searching". A whole-show card (`first < last`) only matches a download covering the
    /// entire range.
    pub fn episode_download_range(
        &self,
        id: AnimeId,
        first: u32,
        last: u32,
    ) -> Option<EpisodeDownload> {
        let ctx = EvalContext {
            selected_client: self.torrent.settings.download.client,
            client_waits: &self.torrent.client_waits,
            out_of_reach: self.torrent.out_of_reach.as_ref(),
            builtin_error: self.torrent.builtin_error.as_deref(),
            library_roots: &self.settings.library.folders,
            now: Self::now(),
        };
        if let Some(d) = episode_download_with(
            &self.torrent.downloads,
            |c| self.transfers_of(c),
            (id, first, last),
            &ctx,
        ) {
            return Some(d);
        }
        if self.torrent.is_searching_now(id, first, last) {
            return Some(EpisodeDownload::Searching { active: true });
        }
        if self.torrent.is_followed(id, first, last) {
            return Some(EpisodeDownload::Searching { active: false });
        }
        None
    }

    /// Episodes of `id` with a download under way, or done and not in the library yet (#432).
    pub fn episodes_on_their_way(&self, id: AnimeId) -> Vec<u32> {
        let jobs = self
            .torrent
            .downloads
            .iter()
            .filter(|d| d.media_id == Some(id) && d.state != DownloadState::Cancelled);
        let mut episodes: Vec<u32> = jobs.flat_map(DownloadRequest::episodes_list).collect();
        episodes.sort_unstable();
        episodes.dedup();
        episodes.retain(|n| {
            let download = self.episode_download(id, *n);
            download.is_some_and(|d| {
                !matches!(
                    d,
                    EpisodeDownload::Searching { .. }
                        | EpisodeDownload::Failed { .. }
                        | EpisodeDownload::TransferFailed { .. }
                )
            })
        });
        episodes
    }

    /// Download the best release of an episode (`last`: a show that came out at once, up to that
    /// episode), or carry on with its download: what a click on its card does. Never starts
    /// another download when one already exists.
    pub fn click_download(
        &mut self,
        id: AnimeId,
        n: u32,
        last: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let end = last.unwrap_or(n);
        match self.episode_download_range(id, n, end) {
            None | Some(EpisodeDownload::Searching { active: false }) => {
                self.start_episode_download(id, n, last, cx)
            }
            Some(EpisodeDownload::Held(job)) => self.services.torrents.start_download(job),
            Some(
                EpisodeDownload::Failed { job, .. }
                | EpisodeDownload::Waiting(WaitReason::Retry { job, .. }),
            ) => self.services.torrents.retry_download(job),
            Some(EpisodeDownload::TransferFailed { client, hash, .. }) => {
                if !hash.is_empty() {
                    self.act_on_transfers(
                        client,
                        vec![hash],
                        TransferAction::Resume,
                        Vec::new(),
                        cx,
                    );
                }
            }
            Some(
                EpisodeDownload::ClientOffline {
                    client,
                    starting: false,
                    can_start: true,
                    ..
                }
                | EpisodeDownload::Waiting(WaitReason::ClientOffline {
                    client,
                    starting: false,
                    can_start: true,
                }),
            ) => {
                self.start_torrent_client(client);
                cx.notify();
            }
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
                EpisodeDownload::Searching { active: true }
                | EpisodeDownload::Waiting(_)
                | EpisodeDownload::ClientOffline { .. }
                | EpisodeDownload::Downloaded
                | EpisodeDownload::Complete,
            ) => {}
        }
    }

    /// Let go of the download of episode `n`: "Remove" on the Torrents page, which leaves what is
    /// there already on the disk.
    pub fn stop_download(&mut self, id: AnimeId, n: u32, cx: &mut Context<Self>) {
        let jobs = self.torrent.downloads.iter();
        let Some(job) = jobs
            .filter(|d| d.media_id == Some(id) && d.state != DownloadState::Cancelled)
            .filter(|d| d.covers_range(n, n))
            .max_by_key(|d| d.id)
        else {
            return;
        };
        // The client has it, or it is still in the queue.
        let theirs = transfer(job, &|c| self.transfers_of(c)).map(|t| t.hash.clone());
        let theirs = theirs.or_else(|| job.effective_hash());
        let (id, client) = (job.id, job.client);
        match theirs.filter(|_| !job.state.is_active()) {
            Some(hash) => {
                self.act_on_transfers(client, vec![hash], TransferAction::Remove, vec![id], cx)
            }
            None => self.services.torrents.remove_download(id),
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
        let closes = self.stop_watching_transfers(client, &hashes, action, cx);
        let svc = self.services.torrents.clone();
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            if closes {
                tokio::time::sleep(crate::playing::FILE_CLOSES).await;
            }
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

    /// The episode that plays goes with its torrent: stop it first. Whether its player still has
    /// to close the file.
    fn stop_watching_transfers(
        &mut self,
        client: ClientKind,
        hashes: &[String],
        action: TransferAction,
        cx: &mut Context<Self>,
    ) -> bool {
        let with_files = action == TransferAction::RemoveWithFiles;
        if !with_files && action != TransferAction::Remove {
            return false;
        }
        let is_one = |hash: &str| hashes.iter().any(|h| h.eq_ignore_ascii_case(hash));
        let streams = |s: &Self| {
            let stream = s.builtin.stream.as_ref();
            client == ClientKind::Builtin && stream.is_some_and(|st| is_one(&st.hash))
        };
        if streams(self) {
            self.stop_watching(cx);
            return true;
        }
        let paths: Vec<PathBuf> = (self.transfers_of(client).unwrap_or_default().iter())
            .filter(|t| with_files && is_one(&t.hash))
            .map(|t| PathBuf::from(&t.content_path))
            .collect();
        paths.iter().any(|path| self.stop_watching_below(path, cx))
    }

    fn start_episode_download(
        &mut self,
        id: AnimeId,
        n: u32,
        last: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let key = (id, n, last.unwrap_or(n));
        self.torrent.no_match.remove(&(id, n));
        self.torrent.searching.insert(key);
        self.torrent.version += 1;
        cx.notify();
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
                s.torrent.searching.remove(&key);
                s.torrent.downloads = s.services.torrents.downloads();
                s.torrent.version += 1;
                match result {
                    Ok(Ok(true)) => {
                        s.torrent.no_match.remove(&(id, n));
                    }
                    Ok(Ok(false)) => {
                        s.torrent.no_match.insert((id, n));
                        cx.emit(ReleaseNotFound {
                            id,
                            episode: n,
                            last,
                            play_on_pick: false,
                        });
                    }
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
            t.transfers = list.clone();
            t.out_of_reach = out_of_reach.clone();
            t.version += 1;
            cx.notify();
        }
        // Register newly completed qBittorrent / Transmission downloads directly into the library.
        if out_of_reach.is_none()
            && let Some(transfers) = list
        {
            let mut newly_done: Vec<(DownloadRequest, ClientTorrent)> = Vec::new();
            for d in &self.torrent.downloads {
                if d.client != client
                    || !matches!(d.state, DownloadState::HandedOff | DownloadState::Done)
                {
                    continue;
                }
                let Some(id) = d.media_id else {
                    continue;
                };
                let Some(hash) = d.effective_hash() else {
                    continue;
                };
                let key = (client, hash.to_lowercase());
                if self.torrent.completed_transfers.contains(&key) {
                    continue;
                }
                let Some(tr) = transfers
                    .iter()
                    .find(|tr| tr.hash.eq_ignore_ascii_case(&hash))
                else {
                    continue;
                };
                if tr.progress < 1.0 || tr.error.is_some() {
                    continue;
                }
                let eps = d.episodes_list();
                let all_in_lib = !eps.is_empty()
                    && self
                        .library()
                        .is_some_and(|l| eps.iter().all(|e| l.episodes(id).contains(e)));
                if all_in_lib {
                    self.torrent.completed_transfers.insert(key);
                    continue;
                }
                self.torrent.completed_transfers.insert(key);
                newly_done.push((d.clone(), tr.clone()));
            }
            for (job, tr) in newly_done {
                self.on_transfer_completed(client, job, tr, cx);
            }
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
                    Page::Schedule | Page::Anime(_) | Page::NowPlaying => s.has_running_transfer(),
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

    /// Read again what shows have of their own, which episodes need a choice, and what Seiton
    /// is following / searching right now.
    pub fn refresh_automatic(&mut self, cx: &mut Context<Self>) {
        let shows = self.torrent_job(|svc| {
            (
                svc.shows(),
                svc.needs_choice(),
                svc.followed_episodes(),
                svc.searching_now(),
                svc.released_episode_hints(),
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok((shows, choices, followed, auto_searching, released)) = shows.recv().await
            else {
                return;
            };
            let _ = this.update(cx, |s, cx| {
                let choices = choices.into_iter().collect();
                let followed = followed.into_iter().collect();
                let t = &s.torrent;
                if t.shows != shows
                    || t.choices != choices
                    || t.followed != followed
                    || t.auto_searching != auto_searching
                    || t.released != released
                {
                    s.torrent.shows = shows;
                    s.torrent.choices = choices;
                    s.torrent.followed = followed;
                    s.torrent.auto_searching = auto_searching;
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
            preload: None,
        }]
    }

    fn default_ctx<'a>(roots: &'a [PathBuf]) -> EvalContext<'a> {
        EvalContext {
            selected_client: ClientKind::QBittorrent,
            client_waits: &[],
            out_of_reach: None,
            builtin_error: None,
            library_roots: roots,
            now: NOW,
        }
    }

    #[test]
    fn a_click_on_an_episode_does_what_its_ring_says() {
        let searching = Some(EpisodeDownload::Searching { active: false });
        let held = Some(EpisodeDownload::Held(1));
        let offer = |file, away, upcoming, download, pick| {
            let o = EpisodeOffer::new(file, away, upcoming, download, pick, None);
            (o.action, o.click)
        };
        use {EpisodeAction as A, EpisodeClick as C};
        assert_eq!(offer(true, false, false, None, false), (A::Play, C::Play));
        assert_eq!(
            offer(false, false, false, None, false),
            (A::Download, C::Download)
        );
        // Not aired: nothing, unless it is on its way already.
        assert_eq!(
            offer(false, false, true, None, false),
            (A::NotAired, C::Nothing)
        );
        assert_eq!(
            offer(false, false, true, held.clone(), false),
            (A::Held, C::Download)
        );
        // No sure release: the user picks, but not once a download runs.
        assert_eq!(offer(false, false, false, searching, true).1, C::Pick);
        assert_eq!(offer(false, false, false, held, true).1, C::Download);
        // On a disconnected drive.
        assert_eq!(offer(false, true, false, None, false).1, C::Nothing);
    }

    /// Only the built-in client can play what is not complete.
    #[cfg(feature = "stream-playback")]
    #[test]
    fn what_comes_in_plays() {
        let running = |client, paused| {
            Some(EpisodeDownload::Running {
                progress: 0.4,
                paused,
                download_speed: 0,
                eta: None,
                client,
                hash: "ab".into(),
            })
        };
        let offer = |file, download, preload| {
            let o = EpisodeOffer::new(file, false, false, download, false, preload);
            (o.click, o.loading.map(|l| (l.share, l.paused)))
        };
        use {ClientKind as K, EpisodeClick as C};
        for paused in [false, true] {
            let builtin = running(K::Builtin, paused);
            assert_eq!(offer(false, builtin, None), (C::Play, Some((0.4, paused))));
            let other = running(K::QBittorrent, paused);
            assert_eq!(offer(false, other, None), (C::Download, None));
        }
        // Fetched ahead; its own download says more.
        assert_eq!(offer(false, None, Some(0.5)), (C::Play, Some((0.5, false))));
        let builtin = running(K::Builtin, false);
        assert_eq!(
            offer(false, builtin, Some(0.5)),
            (C::Play, Some((0.4, false)))
        );
        assert_eq!(offer(true, None, Some(0.5)), (C::Play, None));
    }

    #[test]
    fn an_episode_follows_its_newest_download() {
        let lib = vec![PathBuf::from("/anime")];
        let ctx = default_ctx(&lib);
        let of = |jobs: &[DownloadRequest], t: Transfers, n| {
            episode_download_with(jobs, |_| t, (A, n, n), &ctx)
        };
        use DownloadState::*;
        assert_eq!(of(&[], None, 1), None);
        let queued = [job(1, (1, 1), Failed), job(2, (1, 3), Queued)];
        assert_eq!(
            of(&queued, None, 1),
            Some(EpisodeDownload::Waiting(WaitReason::Queued))
        );
        assert_eq!(
            of(&queued, None, 3),
            Some(EpisodeDownload::Waiting(WaitReason::Queued))
        );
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

        let mut sent = [job(1, (1, 1), HandedOff)];
        sent[0].destination = Some(PathBuf::from("/anime/Show"));
        let run = at(0.4, TorrentStatus::Downloading);
        let action = |t: &[ClientTorrent]| of(&sent, Some(t), 1).map(|d| d.action());
        assert_eq!(action(&run), Some(EpisodeAction::Pause));
        let paused = at(0.4, TorrentStatus::Paused);
        assert_eq!(action(&paused), Some(EpisodeAction::Resume));
        // Client failure is its own TransferFailed variant, not folded into paused, and still resumes.
        let mut broken = at(0.62, TorrentStatus::Other);
        broken[0].error = Some("The disk is full.".into());
        assert_eq!(
            of(&sent, Some(&broken), 1),
            Some(EpisodeDownload::TransferFailed {
                progress: 0.62,
                reason: Some("Disk full".into()),
                client: ClientKind::QBittorrent,
                hash: "ab1".into(),
            })
        );
        assert_eq!(action(&broken), Some(EpisodeAction::Resume));
        assert_eq!(
            of(&sent, Some(&at(1.0, TorrentStatus::Seeding)), 1),
            Some(EpisodeDownload::Complete)
        );
        // Outside library -> Downloaded, not Complete ("Scanning").
        let mut outside = sent.clone();
        outside[0].destination = Some(PathBuf::from("/downloads/Show"));
        assert_eq!(
            of(&outside, Some(&at(1.0, TorrentStatus::Seeding)), 1),
            Some(EpisodeDownload::Downloaded)
        );
        // 7b point 11: magnet-only job (no info_hash) still matches transfer via effective_hash().
        let mut mag = job(1, (1, 1), HandedOff);
        mag.info_hash = None;
        mag.magnet = Some(format!("magnet:?xt=urn:btih:{}", "ab".repeat(20)));
        let mut mag_t = at(0.5, TorrentStatus::Downloading);
        mag_t[0].hash = "ab".repeat(20);
        assert!(matches!(
            of(&[mag], Some(&mag_t), 1),
            Some(EpisodeDownload::Running { progress, .. }) if (progress - 0.5).abs() < 0.01
        ));

        // Removed in the client: it can be downloaded again. Just sent: it is not there yet.
        assert_eq!(of(&sent, Some(&[]), 1), None);
        // 7b point 7: an old Done row without a transfer returns None so it can be downloaded again.
        let mut done_row = [job(1, (1, 1), Done)];
        done_row[0].destination = Some(PathBuf::from("/anime/Show"));
        assert_eq!(of(&done_row, Some(&[]), 1), None);
        assert_eq!(of(&done_row, None, 1), None);
        let mut fresh = sent.clone();
        fresh[0].updated_at = NOW - 2;
        assert_eq!(
            of(&fresh, Some(&[]), 1),
            Some(EpisodeDownload::Waiting(WaitReason::Queued))
        );
        // Another application says nothing.
        fresh[0].client = ClientKind::External;
        assert_eq!(of(&fresh, None, 1), None);
    }

    #[test]
    fn wait_reasons_client_offline_and_whole_show_range() {
        let lib = vec![PathBuf::from("/anime")];
        // Drive offline.
        let mut drive = job(1, (1, 1), DownloadState::Queued);
        drive.last_error = Some("/mnt/anime is not connected.".into());
        let ctx = default_ctx(&lib);
        assert_eq!(
            episode_download_with(&[drive], |_| None, (A, 1, 1), &ctx),
            Some(EpisodeDownload::Waiting(WaitReason::DriveOffline(
                PathBuf::from("/mnt/anime")
            )))
        );
        // Transient retry.
        let mut retry = job(2, (1, 1), DownloadState::Queued);
        retry.attempts = 2;
        retry.last_error = Some("Server returned HTTP 503.".into());
        retry.next_attempt_at = Some(NOW + 120);
        assert_eq!(
            episode_download_with(&[retry], |_| None, (A, 1, 1), &ctx),
            Some(EpisodeDownload::Waiting(WaitReason::Retry {
                job: 2,
                reason: Some("Server returned HTTP 503".into()),
                next_at: NOW + 120,
            }))
        );
        // Built-in and another application are never "offline", even when listed as waiting.
        for client in [ClientKind::Builtin, ClientKind::External] {
            let waits = [ClientWait {
                client,
                starting: false,
                jobs: 1,
                can_start: false,
            }];
            let ctx_down = EvalContext {
                selected_client: client,
                client_waits: &waits,
                out_of_reach: Some(&ClientError::Unreachable("gone".into())),
                ..default_ctx(&lib)
            };
            let mut queued = job(3, (1, 1), DownloadState::Queued);
            queued.client = client;
            assert_eq!(
                episode_download_with(&[queued], |_| None, (A, 1, 1), &ctx_down),
                Some(EpisodeDownload::Waiting(WaitReason::Queued))
            );
            let mut sent = job(4, (1, 1), DownloadState::HandedOff);
            sent.client = client;
            assert!(!matches!(
                episode_download_with(&[sent], |_| Some(&[]), (A, 1, 1), &ctx_down),
                Some(EpisodeDownload::ClientOffline { .. })
            ));
        }
        // Client offline for qBittorrent (unreachable vs wrong password).
        let sent = [job(1, (1, 1), DownloadState::HandedOff)];
        let offline = ClientError::Unreachable("connection refused".into());
        let ctx_off = EvalContext {
            out_of_reach: Some(&offline),
            ..default_ctx(&lib)
        };
        assert!(matches!(
            episode_download_with(&sent, |_| Some(&[]), (A, 1, 1), &ctx_off),
            Some(EpisodeDownload::ClientOffline {
                client: ClientKind::QBittorrent,
                ..
            })
        ));
        let auth = ClientError::Auth;
        let ctx_auth = EvalContext {
            out_of_reach: Some(&auth),
            ..default_ctx(&lib)
        };
        assert_eq!(
            episode_download_with(&sent, |_| Some(&[]), (A, 1, 1), &ctx_auth),
            Some(EpisodeDownload::TransferFailed {
                progress: 0.0,
                reason: Some("Invalid username or password".into()),
                client: ClientKind::QBittorrent,
                hash: String::new(),
            })
        );
        // Whole-show card (1..=10) does NOT match a single-episode download (1..=1).
        let ep1 = [job(1, (1, 1), DownloadState::Queued)];
        assert_eq!(
            episode_download_with(&ep1, |_| None, (A, 1, 10), &ctx),
            None
        );
        let full = [job(2, (1, 10), DownloadState::Queued)];
        assert_eq!(
            episode_download_with(&full, |_| None, (A, 1, 10), &ctx),
            Some(EpisodeDownload::Waiting(WaitReason::Queued))
        );
    }

    #[test]
    fn row_states_and_replace_detection_for_releases_and_find() {
        let downloading = [job(1, (5, 5), DownloadState::HandedOff)];
        let t = at(0.629, TorrentStatus::Downloading);
        let (found, st) =
            replaceable_download_with(&downloading, &|_| Some(&t), (A, 5, 5), NOW).unwrap();
        assert_eq!(found.id, 1);
        assert_eq!(st.label, "62%");
        assert!(st.active && !st.danger && !st.warning);

        // Finished (100%): no longer downloading/replaceable.
        let done_t = at(1.0, TorrentStatus::Seeding);
        assert!(
            replaceable_download_with(&downloading, &|_| Some(&done_t), (A, 5, 5), NOW).is_none()
        );

        // Batch covering 1..=12 does NOT trigger replace for episode 5.
        let batch = [job(2, (1, 12), DownloadState::Queued)];
        assert!(replaceable_download_with(&batch, &|_| None, (A, 5, 5), NOW).is_none());

        // Adopted (not started by Seiton) does NOT trigger replace.
        let mut adopted = job(3, (5, 5), DownloadState::Queued);
        adopted.origin = seiton_torrent::download::DownloadOrigin::Adopted;
        assert!(replaceable_download_with(&[adopted], &|_| None, (A, 5, 5), NOW).is_none());

        // Queued / Held / Failed row labels.
        assert_eq!(
            row_download_state(&job(1, (5, 5), DownloadState::Queued), None, NOW)
                .unwrap()
                .label,
            "Queued"
        );
        assert_eq!(
            row_download_state(&job(1, (5, 5), DownloadState::Held), None, NOW)
                .unwrap()
                .label,
            "On hold"
        );
        assert_eq!(
            row_download_state(&job(1, (5, 5), DownloadState::Failed), None, NOW)
                .unwrap()
                .label,
            "Failed"
        );

        // Find torrents: matching release shows state; ticking another release for ep 5 says
        // Replace; ticking two new releases for ep 9 together does NOT say Replace.
        assert_eq!(
            release_row_state_with(&downloading, &|_| Some(&t), Some("ab1"), "", NOW)
                .unwrap()
                .label,
            "62%"
        );
        let cand_other = CandidateDownload {
            media_id: Some(A),
            episodes: vec![5],
            info_hash: Some("other".into()),
            link: "magnet:?xt=urn:btih:other".into(),
        };
        assert!(selection_would_replace_with(
            &downloading,
            &|_| Some(&t),
            &[cand_other],
            &[],
            false,
            NOW,
        ));
        let ep9_a = CandidateDownload {
            media_id: Some(A),
            episodes: vec![9],
            info_hash: Some("h9a".into()),
            link: "magnet:?xt=urn:btih:h9a".into(),
        };
        let ep9_b = CandidateDownload {
            media_id: Some(A),
            episodes: vec![9],
            info_hash: Some("h9b".into()),
            link: "magnet:?xt=urn:btih:h9b".into(),
        };
        assert!(!selection_would_replace_with(
            &downloading,
            &|_| Some(&t),
            &[ep9_a, ep9_b],
            &[],
            false,
            NOW,
        ));
    }
}
