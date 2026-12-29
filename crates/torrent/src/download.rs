//! Download pipeline, pure part (TOR-07/08, section 14): queue rows, ordering, destinations,
//! `.torrent` validation, retry schedule and external client command lines.

use crate::format::{FieldMap, replace};
use crate::magnet::{TorrentMeta, parse_torrent};
use crate::model::{AnimeView, MediaId, TorrentItem};
use crate::settings::{DownloadSettings, ExternalMode};
use crate::util::sanitize_file_name;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Who asked for a download.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadOrigin {
    #[default]
    Manual,
    Search,
    FilterAuto,
    /// The removed auto-downloader (13); only rows from before #165.
    Rule,
    /// Adopted from the built-in client without a download row; never replaced automatically.
    Adopted,
}

impl DownloadOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadOrigin::Manual => "manual",
            DownloadOrigin::Search => "search",
            DownloadOrigin::FilterAuto => "filter_auto",
            DownloadOrigin::Rule => "rule",
            DownloadOrigin::Adopted => "adopted",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "search" => DownloadOrigin::Search,
            "filter_auto" => DownloadOrigin::FilterAuto,
            "rule" => DownloadOrigin::Rule,
            "adopted" => DownloadOrigin::Adopted,
            _ => DownloadOrigin::Manual,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    #[default]
    Queued,
    /// On hold (#285): new downloads when the queue starts on a button; kept until the user
    /// starts it, never picked up by the queue.
    Held,
    Fetching,
    Adding,
    /// Added to the client; waiting for its file list to apply the file selection (14.8).
    /// Checked again on later passes of the service loop instead of blocking it (#256).
    AwaitingFiles,
    HandedOff,
    /// Completely downloaded. Only the built-in client reports this (#361).
    Done,
    Failed,
    Cancelled,
}

impl DownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadState::Queued => "queued",
            DownloadState::Held => "held",
            DownloadState::Fetching => "fetching",
            DownloadState::Adding => "adding",
            DownloadState::AwaitingFiles => "awaiting_files",
            DownloadState::HandedOff => "handed_off",
            DownloadState::Done => "done",
            DownloadState::Failed => "failed",
            DownloadState::Cancelled => "cancelled",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "held" => DownloadState::Held,
            "fetching" => DownloadState::Fetching,
            "adding" => DownloadState::Adding,
            "awaiting_files" => DownloadState::AwaitingFiles,
            "handed_off" => DownloadState::HandedOff,
            "done" => DownloadState::Done,
            "failed" => DownloadState::Failed,
            "cancelled" => DownloadState::Cancelled,
            _ => DownloadState::Queued,
        }
    }
    /// Not finished: counts as "already queued" for duplicates and the automatic planner. A
    /// held download is active too (#285), so the same release is never queued twice.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            DownloadState::Queued
                | DownloadState::Held
                | DownloadState::Fetching
                | DownloadState::Adding
                | DownloadState::AwaitingFiles
        )
    }
}

/// Batch file selection for API clients (14.8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileSelection {
    /// Smart select: keep the files of these episodes.
    Episodes(Vec<u32>),
    /// Deselect these file indices.
    Deselect(Vec<u32>),
}

/// One row of the persistent download queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub id: i64,
    pub origin: DownloadOrigin,
    pub title: String,
    pub link: String,
    pub magnet: Option<String>,
    pub info_hash: Option<String>,
    pub info_link: Option<String>,
    pub source_id: String,
    pub media_id: Option<MediaId>,
    pub episode: Option<(u32, u32)>,
    /// Exact sorted, deduplicated episode numbers when they have holes (e.g. `[1, 5, 6]`).
    /// Empty when `episode` already represents a contiguous range or episodes are unknown.
    #[serde(default)]
    pub episodes: Vec<u32>,
    pub destination: Option<PathBuf>,
    pub file_selection: Option<FileSelection>,
    pub client: crate::settings::ClientKind,
    pub state: DownloadState,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub next_attempt_at: Option<i64>,
    pub torrent_file: Option<PathBuf>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Assign the destination as the anime's folder after success (D-37).
    pub assign_folder: bool,
    /// Add `media_id` to the list as Planning after success (14.6, D-38). Stored with the job
    /// so a restart before the download finishes keeps it (#8).
    pub add_to_list: bool,
    /// Whether Seiton itself added this torrent to its client (`AddOutcome::Added`).
    /// `false` for pre-existing client torrents, external apps, or rows from before migration 008;
    /// a replaced job is removed from the client only when this is `true`.
    #[serde(default)]
    pub added_by_seiton: bool,
}

impl DownloadRequest {
    pub fn from_item(
        item: &TorrentItem,
        media_id: Option<MediaId>,
        episode: Option<(u32, u32)>,
        origin: DownloadOrigin,
    ) -> Self {
        DownloadRequest {
            origin,
            title: item.title.clone(),
            link: item.link.clone(),
            magnet: item.magnet.clone(),
            info_hash: item.info_hash.clone(),
            info_link: item.info_link.clone(),
            source_id: item.source_id.clone(),
            media_id,
            episode,
            ..Default::default()
        }
    }

    /// Whether Seiton itself started this download (as opposed to an adopted torrent).
    pub fn started_by_seiton(&self) -> bool {
        self.origin != DownloadOrigin::Adopted
    }

    /// The info hash known for this job, from `info_hash` or extracted from `magnet` / `link`.
    pub fn effective_hash(&self) -> Option<String> {
        self.info_hash
            .as_deref()
            .filter(|h| !h.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.magnet
                    .as_deref()
                    .and_then(crate::magnet::extract_info_hash)
            })
            .or_else(|| crate::magnet::extract_info_hash(&self.link))
    }

    /// Whether this download knows which episodes it brings.
    pub fn has_known_episodes(&self) -> bool {
        !self.episodes.is_empty() || self.episode.is_some()
    }

    /// Exact sorted, deduplicated episodes this download brings.
    pub fn episodes_list(&self) -> Vec<u32> {
        if !self.episodes.is_empty() {
            let mut eps = self.episodes.clone();
            eps.sort_unstable();
            eps.dedup();
            eps
        } else if let Some((lo, hi)) = self.episode {
            if lo <= hi {
                (lo..=hi).collect()
            } else {
                (hi..=lo).collect()
            }
        } else {
            Vec::new()
        }
    }

    /// Store the exact episodes this download brings. Contiguous ranges stay in `episode` only;
    /// sets with holes also populate `episodes`.
    pub fn set_episodes(&mut self, mut eps: Vec<u32>) {
        eps.sort_unstable();
        eps.dedup();
        let Some(&lo) = eps.first() else {
            self.episode = None;
            self.episodes.clear();
            return;
        };
        let hi = *eps.last().unwrap_or(&lo);
        self.episode = Some((lo, hi));
        if eps.len() == (hi - lo) as usize + 1 {
            self.episodes.clear();
        } else {
            self.episodes = eps;
        }
    }

    /// Whether this download brings episode `n`.
    pub fn covers_episode(&self, n: u32) -> bool {
        if !self.episodes.is_empty() {
            self.episodes.contains(&n)
        } else {
            self.episode.is_some_and(|(a, b)| (a..=b).contains(&n))
        }
    }

    /// Whether this download brings every episode in `first..=last`.
    pub fn covers_range(&self, first: u32, last: u32) -> bool {
        if first > last {
            return false;
        }
        (first..=last).all(|e| self.covers_episode(e))
    }

    /// Whether this download brings the exact same set of episodes as `other`.
    pub fn same_episodes(&self, other: &[u32]) -> bool {
        let mut target = other.to_vec();
        target.sort_unstable();
        target.dedup();
        !target.is_empty() && self.episodes_list() == target
    }
}

/// How long after a hand-off a transfer not yet listed by the client counts as waiting.
pub const HANDOFF_SECS: i64 = 20;

/// Whether two releases refer to the same torrent (case-insensitive info hash, else exact link).
pub fn same_release(
    a_hash: Option<&str>,
    a_link: &str,
    b_hash: Option<&str>,
    b_link: &str,
) -> bool {
    if let (Some(ah), Some(bh)) = (
        a_hash.filter(|s| !s.is_empty()),
        b_hash.filter(|s| !s.is_empty()),
    ) && ah.eq_ignore_ascii_case(bh)
    {
        return true;
    }
    !a_link.is_empty() && a_link == b_link
}

/// State of an existing download row for deciding what a new download does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingStatus {
    /// Queued, Fetching, Adding, or AwaitingFiles.
    Waiting,
    /// On hold until started by the user.
    Held,
    /// Failed before the client had it.
    Failed,
    /// Handed off to a tracked client and still unfinished (progress < 1.0, including paused/error).
    Downloading,
    /// Completed (`Done`, or `HandedOff` with progress >= 1.0).
    Finished,
    /// External app or unreachable client with unknown progress: never replaced.
    Unknown,
    /// Handed off, client answered, and the torrent is no longer there (past `HANDOFF_SECS`).
    Gone,
}

impl ExistingStatus {
    /// Whether an existing download in this state can be replaced when the user picks another
    /// release for the exact same episodes.
    pub fn is_replaceable(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Held | Self::Failed | Self::Downloading
        )
    }

    /// Whether an existing download in this state counts as covering its episodes for automatic
    /// or click searches.
    pub fn covers(self) -> bool {
        self != Self::Gone
    }
}

/// Derive the [`ExistingStatus`] of a non-cancelled [`DownloadRequest`].
pub fn existing_status(
    d: &DownloadRequest,
    transfer: Option<&crate::clients::ClientTorrent>,
    asked: bool,
    now: i64,
) -> ExistingStatus {
    match d.state {
        DownloadState::Cancelled => ExistingStatus::Gone,
        DownloadState::Done => ExistingStatus::Finished,
        DownloadState::Held => ExistingStatus::Held,
        DownloadState::Failed => ExistingStatus::Failed,
        DownloadState::Queued
        | DownloadState::Fetching
        | DownloadState::Adding
        | DownloadState::AwaitingFiles => ExistingStatus::Waiting,
        DownloadState::HandedOff => {
            if d.client == crate::settings::ClientKind::External {
                return ExistingStatus::Unknown;
            }
            match transfer {
                Some(t) if t.progress >= 1.0 => ExistingStatus::Finished,
                Some(_) => ExistingStatus::Downloading,
                None if now - d.updated_at < HANDOFF_SECS => ExistingStatus::Waiting,
                None if asked => ExistingStatus::Gone,
                None => ExistingStatus::Unknown,
            }
        }
    }
}

/// What to do with a pending client removal given the client's current transfer report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemovalAction {
    /// Certainly unfinished (downloading, waiting to download, or stopped as a download):
    /// remove from the client with its files, then drop the pending removal.
    Remove,
    /// Already gone from the client or certainly finished: keep files and drop the pending removal.
    Drop,
    /// Checking, verifying, moving, or in an error state: do not remove now; check again later.
    Defer,
}

/// Whether a client error says the torrent's files or folder are missing (which can happen for a
/// finished torrent whose drive was disconnected).
pub(crate) fn is_missing_files_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("files missing")
        || lower.contains("moved or deleted")
        || lower.contains("no such file or directory")
        || lower.contains("no data found")
        || lower.contains("folder not found")
        || lower.contains("is not connected")
}

/// Decide whether a pending removal can safely delete `transfer` from the client.
///
/// Only torrents the client explicitly reports as downloading, waiting to download, stopped as
/// a download, or errored below 100% (other than missing files) are certainly unfinished.
pub fn pending_removal_action(transfer: Option<&crate::clients::ClientTorrent>) -> RemovalAction {
    use crate::clients::TorrentStatus;
    let Some(t) = transfer else {
        return RemovalAction::Drop;
    };
    if let Some(err) = t.error.as_deref() {
        return if t.progress < 1.0 && !is_missing_files_error(err) {
            RemovalAction::Remove
        } else {
            RemovalAction::Defer
        };
    }
    if t.status == TorrentStatus::Other {
        return RemovalAction::Defer;
    }
    if t.progress >= 1.0 || matches!(t.status, TorrentStatus::Seeding | TorrentStatus::Stopped) {
        return RemovalAction::Drop;
    }
    RemovalAction::Remove
}

/// Decide whether a pending removal can safely delete a built-in torrent `t`.
///
/// An error with `done_at` empty and `have < size` is unfinished unless its files are missing or
/// its drive is disconnected (`drive_offline`).
pub fn builtin_pending_removal_action(
    t: Option<&crate::repo::BuiltinTorrent>,
    drive_offline: bool,
) -> RemovalAction {
    let Some(t) = t else {
        return RemovalAction::Drop;
    };
    if t.done_at.is_some() {
        return RemovalAction::Drop;
    }
    if t.size > 0 && t.have >= t.size {
        return RemovalAction::Defer;
    }
    if let Some(err) = t.error.as_deref() {
        return if !drive_offline && !is_missing_files_error(err) {
            RemovalAction::Remove
        } else {
            RemovalAction::Defer
        };
    }
    RemovalAction::Remove
}

/// Summary of an existing download passed to [`plan_download`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingDownload {
    pub id: i64,
    pub media_id: Option<MediaId>,
    pub episodes: Vec<u32>,
    pub info_hash: Option<String>,
    pub link: String,
    pub client: crate::settings::ClientKind,
    pub status: ExistingStatus,
    pub started_by_seiton: bool,
}

impl ExistingDownload {
    pub fn from_request(
        d: &DownloadRequest,
        transfer: Option<&crate::clients::ClientTorrent>,
        asked: bool,
        now: i64,
    ) -> Self {
        ExistingDownload {
            id: d.id,
            media_id: d.media_id,
            episodes: d.episodes_list(),
            info_hash: d.effective_hash(),
            link: d.link.clone(),
            client: d.client,
            status: existing_status(d, transfer, asked, now),
            started_by_seiton: d.started_by_seiton(),
        }
    }
}

/// The new download being considered by [`plan_download`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateDownload {
    pub media_id: Option<MediaId>,
    pub episodes: Vec<u32>,
    pub info_hash: Option<String>,
    pub link: String,
}

/// How the download was initiated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadIntent {
    /// Automatic background download: never replaces, skips if covered or on disk.
    Automatic,
    /// Click-search on an episode card: skips if actively downloading, on disk, or if a newer
    /// job (`id > after_id`) arrived while the search was running. Old `Unknown`/`Finished` rows
    /// from before the click do not block it when the card offered Download.
    ClickSearch { after_id: i64 },
    /// Explicit user pick (Releases card or Find torrents).
    UserPick {
        /// `false` when the UI showed "Download" (not "Replace"), so a download that started in
        /// the meantime is never replaced by accident.
        allow_replace: bool,
    },
}

/// What a new download should do given the downloads already there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadPlan {
    /// Save the new download without touching existing ones.
    Add,
    /// Save the new download first, then cancel/remove these existing job ids.
    Replace(Vec<i64>),
    /// The exact same release is already on hold: start it instead of adding a duplicate.
    StartHeld(i64),
    /// Already covered, duplicate, or on disk: add nothing.
    Skip,
    /// Would replace these existing job ids, but the user did not click "Replace": do nothing
    /// and let the UI show the new state.
    NeedsConfirmReplace(Vec<i64>),
}

/// Pure rule for one-episode-one-download: decides what `candidate` does to `existing`.
///
/// Every download path (click-search, Releases, Find torrents, automatic) goes through this.
pub fn plan_download(
    candidate: &CandidateDownload,
    existing: &[ExistingDownload],
    on_disk: &[u32],
    intent: DownloadIntent,
    queue_held: bool,
) -> DownloadPlan {
    let mut eps = candidate.episodes.clone();
    eps.sort_unstable();
    eps.dedup();

    let is_same = |e: &ExistingDownload| {
        same_release(
            candidate.info_hash.as_deref(),
            &candidate.link,
            e.info_hash.as_deref(),
            &e.link,
        )
    };

    match intent {
        DownloadIntent::Automatic => {
            if let Some(id) = candidate.media_id
                && !eps.is_empty()
            {
                let covered = eps.iter().all(|ep| {
                    on_disk.contains(ep)
                        || existing.iter().any(|e| {
                            e.media_id == Some(id) && e.status.covers() && e.episodes.contains(ep)
                        })
                });
                if covered {
                    return DownloadPlan::Skip;
                }
            }
            let same_active = existing.iter().any(|e| {
                is_same(e)
                    && matches!(
                        e.status,
                        ExistingStatus::Waiting
                            | ExistingStatus::Held
                            | ExistingStatus::Downloading
                    )
            });
            if same_active {
                DownloadPlan::Skip
            } else {
                DownloadPlan::Add
            }
        }
        DownloadIntent::ClickSearch { after_id } => {
            if let Some(id) = candidate.media_id
                && !eps.is_empty()
            {
                let covered = eps.iter().all(|ep| {
                    on_disk.contains(ep)
                        || existing.iter().any(|e| {
                            e.media_id == Some(id)
                                && e.episodes.contains(ep)
                                && (e.status.is_replaceable()
                                    || (e.id > after_id && e.status.covers()))
                        })
                });
                if covered {
                    return DownloadPlan::Skip;
                }
            }
            let same_active = existing.iter().any(|e| {
                is_same(e)
                    && matches!(
                        e.status,
                        ExistingStatus::Waiting
                            | ExistingStatus::Held
                            | ExistingStatus::Downloading
                    )
            });
            if same_active {
                DownloadPlan::Skip
            } else {
                DownloadPlan::Add
            }
        }
        DownloadIntent::UserPick { allow_replace } => {
            let same_scope =
                |e: &ExistingDownload| e.episodes == eps || eps.is_empty() || e.episodes.is_empty();
            // Same release already on hold / waiting / downloading for the same scope.
            if let Some(held) = existing
                .iter()
                .find(|e| is_same(e) && same_scope(e) && e.status == ExistingStatus::Held)
            {
                return if queue_held {
                    DownloadPlan::Skip
                } else {
                    DownloadPlan::StartHeld(held.id)
                };
            }
            if existing.iter().any(|e| {
                is_same(e)
                    && same_scope(e)
                    && matches!(
                        e.status,
                        ExistingStatus::Waiting | ExistingStatus::Downloading
                    )
            }) {
                return DownloadPlan::Skip;
            }

            // Another release (or a failed attempt) for the exact same episodes.
            if let Some(id) = candidate.media_id
                && !eps.is_empty()
            {
                let replace: Vec<i64> = existing
                    .iter()
                    .filter(|e| {
                        e.started_by_seiton
                            && e.media_id == Some(id)
                            && e.status.is_replaceable()
                            && e.episodes == eps
                    })
                    .map(|e| e.id)
                    .collect();
                if !replace.is_empty() {
                    return if allow_replace {
                        DownloadPlan::Replace(replace)
                    } else {
                        DownloadPlan::NeedsConfirmReplace(replace)
                    };
                }
            }

            DownloadPlan::Add
        }
    }
}

/// Short, readable failure reason for a row or card; `None` when nothing specific is known.
pub fn short_error(raw: &str) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = first.to_ascii_lowercase();
    if lower == "error" {
        return None;
    }
    let mapped = if lower.contains("disk is full")
        || lower.contains("no space left")
        || lower.contains("not enough space")
    {
        "Disk full"
    } else if lower.contains("permission denied") || lower.contains("access is denied") {
        "Permission denied"
    } else if lower.contains("moved or deleted") || lower.contains("no such file or directory") {
        "Files missing"
    } else if lower.starts_with("invalid destination:") {
        "Invalid destination"
    } else if lower.starts_with("invalid torrent file:") {
        "Invalid torrent file"
    } else if lower.starts_with("invalid file name:") {
        "Invalid file name"
    } else if lower.starts_with("duplicate file:") {
        "Duplicate file"
    } else if lower.contains("404 not found")
        || lower.contains("status 404")
        || lower.contains("http 404")
    {
        "Torrent file not found"
    } else {
        return Some(first.trim_end_matches('.').to_owned());
    };
    Some(mapped.to_owned())
}

/// Magnet or `.torrent` for the external client (14.2).
pub fn is_magnet(req: &DownloadRequest, s: &DownloadSettings) -> bool {
    (s.use_magnet && req.magnet.is_some()) || req.link.starts_with("magnet")
}

/// Subfolder name from the template (14.3.1).
pub fn subfolder_name(media: Option<&AnimeView>, parsed_title: &str, template: &str) -> String {
    let Some(m) = media else {
        return sanitize_file_name(parsed_title);
    };
    let mut f = FieldMap::new();
    let romaji = if m.romaji_title.is_empty() {
        m.preferred_title.clone()
    } else {
        m.romaji_title.clone()
    };
    let or = |s: &str| {
        if s.is_empty() {
            romaji.clone()
        } else {
            s.to_string()
        }
    };
    f.insert("title".into(), Some(m.preferred_title.clone()));
    f.insert("romaji".into(), Some(romaji.clone()));
    f.insert("english".into(), Some(or(&m.english_title)));
    f.insert("native".into(), Some(or(&m.native_title)));
    f.insert(
        "year".into(),
        Some(if m.date_start.year > 0 {
            m.date_start.year.to_string()
        } else {
            String::new()
        }),
    );
    let t = if template.trim().is_empty() {
        "%romaji%"
    } else {
        template
    };
    let name = sanitize_file_name(&replace(t, &f));
    if name.is_empty() {
        sanitize_file_name(&romaji)
    } else {
        name
    }
}

/// "Download to" (11.2): where an anime without a folder downloads. Stored in
/// `use_anime_folder` and `fallback_folder`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadTarget {
    /// A library folder: always a subfolder per anime.
    Library(PathBuf),
    /// Any other folder, with a subfolder per anime when `create_subfolder` is on.
    Folder(PathBuf),
    /// The client decides, for an anime with a folder too.
    ClientDefault,
}

impl DownloadTarget {
    /// The saved choice. Without one it is the first library folder, if there is any.
    pub fn of(s: &DownloadSettings, library_roots: &[PathBuf]) -> Self {
        let saved = Path::new(s.fallback_folder.trim());
        if !s.use_anime_folder {
            DownloadTarget::ClientDefault
        } else if saved.as_os_str().is_empty() {
            library_roots
                .first()
                .map_or(DownloadTarget::ClientDefault, |r| {
                    DownloadTarget::Library(r.clone())
                })
        } else if let Some(r) = library_roots.iter().find(|r| same_folder(r, saved)) {
            DownloadTarget::Library(r.clone())
        } else {
            DownloadTarget::Folder(saved.to_path_buf())
        }
    }

    pub fn save(self, s: &mut DownloadSettings) {
        s.use_anime_folder = self != DownloadTarget::ClientDefault;
        s.fallback_folder = match self {
            DownloadTarget::Library(p) | DownloadTarget::Folder(p) => {
                p.to_string_lossy().into_owned()
            }
            DownloadTarget::ClientDefault => String::new(),
        };
    }
}

/// `folder` left the library: downloads that went there go to the first library folder again.
pub fn library_folder_removed(s: &mut DownloadSettings, folder: &Path) {
    if same_folder(Path::new(s.fallback_folder.trim()), folder) {
        s.fallback_folder.clear();
    }
}

/// Library folders are told apart without case, and `Path` ignores a trailing separator.
fn same_folder(a: &Path, b: &Path) -> bool {
    let key = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    key(a) == key(b)
}

/// Destination of a download, from the feed and the Find torrents drawer alike
/// (`GetTorrentDownloadPath`, 14.3). Returns the path and whether it should become the anime's
/// folder after success (D-37); `None` leaves it to the client's default folder.
///
/// Order: the anime's folder (set by hand, else found by the library scan), then `found`, where
/// the library has its files when that folder was moved or renamed, then the folder picked in
/// "Download to" ([`DownloadTarget`]).
pub fn download_path(
    media: Option<&AnimeView>,
    parsed_title: &str,
    s: &DownloadSettings,
    library_roots: &[PathBuf],
    found: Option<&Path>,
) -> Option<(PathBuf, bool)> {
    if !s.use_anime_folder {
        return None;
    }
    if let Some(f) = media.and_then(|m| m.folder.as_deref()) {
        let found = found.filter(|p| p.is_dir());
        let folder = match missing_root(f, s, library_roots) {
            _ if f.is_dir() => Some(f),
            // Waits for the drive, except for one that is no part of the library any more.
            Some(root) if library_roots.contains(&root) => Some(f),
            Some(_) => found.or(Some(f)),
            None => found,
        };
        if let Some(folder) = folder {
            return Some((strip_trailing_separator(folder), false));
        }
    }
    let (root, subfolder) = match DownloadTarget::of(s, library_roots) {
        DownloadTarget::Library(root) => (root, true),
        DownloadTarget::Folder(root) => (root, s.create_subfolder),
        DownloadTarget::ClientDefault => return None,
    };
    if !subfolder {
        return Some((strip_trailing_separator(&root), false));
    }
    let p = root.join(subfolder_name(media, parsed_title, &s.subfolder_template));
    Some((strip_trailing_separator(&p), media.is_some()))
}

/// The library folder ("Download to" folder, drive) that holds `p`, when it is not there: its
/// drive is disconnected. Downloads wait for it instead of filling another disk.
pub fn missing_root(p: &Path, s: &DownloadSettings, library_roots: &[PathBuf]) -> Option<PathBuf> {
    let picked = PathBuf::from(s.fallback_folder.trim());
    library_roots
        .iter()
        .map(PathBuf::as_path)
        .chain([picked.as_path()])
        .chain(p.ancestors().last())
        .filter(|root| !root.as_os_str().is_empty() && p.starts_with(root))
        // The innermost: a library folder can be in another one.
        .max_by_key(|root| root.components().count())
        .filter(|root| !root.is_dir())
        .map(Path::to_path_buf)
}

fn strip_trailing_separator(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    let t = s.trim_end_matches(['\\', '/']);
    if t.is_empty() || t.ends_with(':') {
        p.to_path_buf()
    } else {
        PathBuf::from(t)
    }
}

/// Refuse destinations inside system directories (15.5).
pub fn is_forbidden_destination(p: &Path) -> bool {
    let s = p.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    ["c:/windows", "/etc", "/usr", "/bin", "/sbin", "/system"]
        .iter()
        .any(|d| s == *d || s.starts_with(&format!("{d}/")))
}

/// Why a job failed: transient errors are retried, permanent ones fail the job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    Transient(String),
    Permanent(String),
}

impl JobError {
    pub fn message(&self) -> &str {
        match self {
            JobError::Transient(m) | JobError::Permanent(m) => m,
        }
    }
}

/// Retry delay after `attempts` transient failures (14.7); `None` = give up.
pub fn retry_delay(attempts: u32) -> Option<i64> {
    if attempts >= 8 {
        return None;
    }
    const D: [i64; 4] = [30, 120, 600, 3600];
    Some(D[(attempts.max(1) as usize - 1).min(3)])
}

/// Validate a `.torrent` download (`ValidateFeedDownload`, 14.4 + D-33).
pub fn validate_torrent_response(
    url: &str,
    status: u16,
    content_type: Option<&str>,
    has_disposition: bool,
    body: &[u8],
) -> Result<TorrentMeta, JobError> {
    if status >= 400 {
        tracing::warn!("Torrent download failed (HTTP {status}) from {url}");
        let msg = if status == 404 {
            "Torrent file not found.".to_string()
        } else {
            format!("Server returned HTTP {status}.")
        };
        return Err(
            if status == 404 || (400..500).contains(&status) && status != 429 {
                JobError::Permanent(msg)
            } else {
                JobError::Transient(msg)
            },
        );
    }
    if body.starts_with(b"<!DOCTYPE html>") || body.starts_with(b"<!doctype html>") {
        tracing::warn!("Torrent response was HTML instead of a torrent file from {url}");
        return Err(JobError::Permanent(
            "Server did not return a torrent file.".into(),
        ));
    }
    if let Some(ct) = content_type {
        let ct = ct.to_ascii_lowercase();
        let base = ct.split(';').next().unwrap_or("").trim().to_string();
        let ok = [
            "application/x-bittorrent",
            "application/force-download",
            "application/octet-stream",
            "application/torrent",
            "application/x-torrent",
        ]
        .contains(&base.as_str());
        if !ok && !has_disposition {
            tracing::warn!("Unexpected torrent content type ({ct}) from {url}");
            return Err(JobError::Permanent(
                "Server did not return a torrent file.".into(),
            ));
        }
    }
    parse_torrent(body).ok_or_else(|| {
        tracing::warn!("Could not parse torrent bencode from {url}");
        JobError::Permanent("Invalid torrent file.".into())
    })
}

/// File name for a stored `.torrent` (title truncated to 200 chars).
pub fn torrent_file_name(title: &str) -> String {
    let t: String = sanitize_file_name(title).chars().take(200).collect();
    format!(
        "{}.torrent",
        if t.is_empty() { "torrent".into() } else { t }
    )
}

/// Program + argv for a custom external client (15.3). Returns `(argv, hidden_window)`.
pub fn external_command(
    app_path: &str,
    file: &str,
    destination: Option<&Path>,
    extra_args: &str,
) -> (Vec<String>, bool) {
    let name = Path::new(app_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let extra: Vec<String> = shlex::split(extra_args).unwrap_or_default();
    let dest = destination.map(|d| strip_trailing_separator(d).to_string_lossy().into_owned());
    let mut hidden = false;
    let (mut before, after): (Vec<String>, Vec<String>) = match dest {
        Some(p) if name.contains("aria2c") => (vec![format!("--dir={p}")], vec![]),
        Some(p) if name.contains("deluge-console") => {
            hidden = true;
            (vec!["add".into(), "-p".into(), p], vec![])
        }
        Some(p) if name.contains("picotorrent") => {
            (vec![format!("--save-path={p}"), "--silent".into()], vec![])
        }
        Some(p) if name.contains("qbittorrent") => (
            vec![format!("--save-path={p}"), "--skip-dialog=true".into()],
            vec![],
        ),
        Some(p) if name.contains("transmission-remote") => {
            hidden = true;
            return (
                [
                    vec!["-a".to_string()],
                    extra,
                    vec![file.to_string(), "-w".into(), p],
                ]
                .concat(),
                hidden,
            );
        }
        Some(p) if name.contains("utorrent") => (vec!["/directory".into(), p], vec![]),
        _ => (vec![], vec![]),
    };
    before.extend(extra);
    before.push(file.to_string());
    before.extend(after);
    (before, hidden)
}

/// Whether the external mode runs a custom program (else the OS handler).
pub fn uses_custom_app(s: &DownloadSettings) -> bool {
    s.external.mode == ExternalMode::Custom && !s.external.path.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_args() {
        let d = Some(Path::new("D:\\Anime\\Show\\"));
        let c = |app: &str| external_command(app, "f.torrent", d, "");
        assert_eq!(
            c("C:\\Tools\\aria2c.exe").0,
            ["--dir=D:\\Anime\\Show", "f.torrent"]
        );
        assert_eq!(
            c("deluge-console").0,
            ["add", "-p", "D:\\Anime\\Show", "f.torrent"]
        );
        assert!(c("deluge-console").1);
        assert_eq!(
            c("PicoTorrent.exe").0,
            ["--save-path=D:\\Anime\\Show", "--silent", "f.torrent"]
        );
        assert_eq!(
            c("C:\\Tools\\QBITTORRENT.exe").0,
            [
                "--save-path=D:\\Anime\\Show",
                "--skip-dialog=true",
                "f.torrent"
            ]
        );
        assert_eq!(
            c("transmission-remote").0,
            ["-a", "f.torrent", "-w", "D:\\Anime\\Show"]
        );
        assert_eq!(
            c("uTorrent.exe").0,
            ["/directory", "D:\\Anime\\Show", "f.torrent"]
        );
        assert_eq!(c("other.exe").0, ["f.torrent"]);
        assert_eq!(
            external_command("x.exe", "f", None, "--a \"b c\"").0,
            ["--a", "b c", "f"]
        );
    }

    #[test]
    fn held_downloads_are_stored_and_count_as_active() {
        for s in [
            DownloadState::Queued,
            DownloadState::Held,
            DownloadState::Fetching,
            DownloadState::Adding,
            DownloadState::AwaitingFiles,
            DownloadState::HandedOff,
            DownloadState::Done,
            DownloadState::Failed,
            DownloadState::Cancelled,
        ] {
            assert_eq!(DownloadState::parse(s.as_str()), s);
        }
        assert_eq!(DownloadState::Held.as_str(), "held");
        assert!(DownloadState::Held.is_active());
        assert!(!DownloadState::Failed.is_active());
    }

    #[test]
    fn validation() {
        let ok = b"d4:infod4:name1:a6:lengthi1eee";
        assert!(
            validate_torrent_response("u", 200, Some("application/x-bittorrent"), false, ok)
                .is_ok()
        );
        assert!(validate_torrent_response("u", 200, None, false, ok).is_ok());
        assert_eq!(
            validate_torrent_response("u", 404, None, false, b""),
            Err(JobError::Permanent("Torrent file not found.".into()))
        );
        assert!(matches!(
            validate_torrent_response("u", 500, None, false, b""),
            Err(JobError::Transient(_))
        ));
        assert!(matches!(
            validate_torrent_response("u", 200, None, false, b"<!DOCTYPE html>x"),
            Err(JobError::Permanent(_))
        ));
        assert!(validate_torrent_response("u", 200, Some("text/html"), true, ok).is_ok());
        assert!(validate_torrent_response("u", 200, Some("text/html"), false, ok).is_err());
        assert!(validate_torrent_response("u", 200, None, false, b"not bencode").is_err());
    }

    #[test]
    fn retries_and_paths() {
        assert_eq!(retry_delay(1), Some(30));
        assert_eq!(retry_delay(2), Some(120));
        assert_eq!(retry_delay(4), Some(3600));
        assert_eq!(retry_delay(7), Some(3600));
        assert_eq!(retry_delay(8), None);
        assert!(is_forbidden_destination(Path::new("C:\\Windows\\System32")));
        assert!(!is_forbidden_destination(Path::new("D:\\Anime")));
        assert_eq!(torrent_file_name("a:b"), "ab.torrent");
        let s = DownloadSettings {
            fallback_folder: "D:/Downloads/".into(),
            create_subfolder: true,
            ..Default::default()
        };
        let m = AnimeView {
            romaji_title: "Re:Zero".into(),
            ..Default::default()
        };
        let lib = [PathBuf::from("E:/Anime")];
        let (p, assign) = download_path(Some(&m), "x", &s, &lib, None).unwrap();
        assert_eq!(p, PathBuf::from("D:/Downloads/").join("ReZero"));
        assert!(assign);
        let flat = DownloadSettings {
            create_subfolder: false,
            ..s.clone()
        };
        assert_eq!(
            download_path(Some(&m), "x", &flat, &lib, None),
            Some((PathBuf::from("D:/Downloads"), false))
        );
        // No download folder: a subfolder of the first library folder, whatever the switch.
        let none = DownloadSettings::default();
        assert_eq!(
            download_path(Some(&m), "x", &none, &lib, None),
            Some((PathBuf::from("E:/Anime").join("ReZero"), true))
        );
        assert_eq!(
            download_path(None, "Show", &none, &lib, None),
            Some((PathBuf::from("E:/Anime").join("Show"), false))
        );
        assert!(download_path(Some(&m), "x", &none, &[], None).is_none());
        // Any library folder can be picked, and always gets a subfolder.
        let two = [PathBuf::from("E:/Anime"), PathBuf::from("F:/More")];
        let mut second = flat.clone();
        DownloadTarget::Library(two[1].clone()).save(&mut second);
        assert_eq!(
            download_path(Some(&m), "x", &second, &two, None),
            Some((PathBuf::from("F:/More").join("ReZero"), true))
        );
        // The anime's own folder wins when it exists.
        let dir = std::env::temp_dir();
        let own = AnimeView {
            folder: Some(dir.clone()),
            ..m.clone()
        };
        assert_eq!(
            download_path(Some(&own), "x", &s, &lib, None),
            Some((strip_trailing_separator(&dir), false))
        );
        let gone = AnimeView {
            folder: Some(dir.join("seiton-no-such-folder")),
            ..m.clone()
        };
        assert!(
            download_path(Some(&gone), "x", &none, &lib, None)
                .unwrap()
                .1
        );
        let off = DownloadSettings {
            use_anime_folder: false,
            ..Default::default()
        };
        assert!(download_path(Some(&m), "x", &off, &lib, None).is_none());
    }

    #[test]
    fn download_target_is_stored_in_the_old_settings() {
        use DownloadTarget::*;
        let (a, b) = (PathBuf::from("/anime"), PathBuf::from("/more"));
        let roots = [a.clone(), b.clone()];
        let mut s = DownloadSettings::default();
        assert_eq!(DownloadTarget::of(&s, &roots), Library(a.clone()));
        assert_eq!(DownloadTarget::of(&s, &[]), ClientDefault);
        for target in [
            Library(b.clone()),
            Folder("/elsewhere".into()),
            ClientDefault,
        ] {
            target.clone().save(&mut s);
            assert_eq!(DownloadTarget::of(&s, &roots), target);
        }
        // Typed by hand in an older version: still that library folder.
        s.use_anime_folder = true;
        s.fallback_folder = " /More/ ".into();
        assert_eq!(DownloadTarget::of(&s, &roots), Library(b.clone()));

        library_folder_removed(&mut s, &a);
        assert_eq!(DownloadTarget::of(&s, &roots[1..]), Library(b.clone()));
        library_folder_removed(&mut s, &b);
        assert_eq!(DownloadTarget::of(&s, &roots[..1]), Library(a.clone()));
        Folder("/elsewhere".into()).save(&mut s);
        library_folder_removed(&mut s, &a);
        assert_eq!(DownloadTarget::of(&s, &[]), Folder("/elsewhere".into()));
    }

    #[test]
    fn non_contiguous_episodes_never_pretend_to_be_a_range() {
        let mut req = DownloadRequest::default();
        req.set_episodes(vec![6, 1, 5, 5]);
        assert_eq!(req.episode, Some((1, 6)));
        assert_eq!(req.episodes, vec![1, 5, 6]);
        assert_eq!(req.episodes_list(), vec![1, 5, 6]);
        assert!(req.covers_episode(1));
        assert!(!req.covers_episode(2));
        assert!(req.covers_episode(5));
        assert!(!req.covers_range(1, 6));
        assert!(req.covers_range(5, 6));
        assert!(req.same_episodes(&[1, 5, 6]));
        assert!(!req.same_episodes(&[1, 2, 3, 4, 5, 6]));

        // Contiguous range clears the `episodes` Vec.
        req.set_episodes(vec![3, 1, 2]);
        assert_eq!(req.episode, Some((1, 3)));
        assert!(req.episodes.is_empty());
        assert_eq!(req.episodes_list(), vec![1, 2, 3]);
        assert!(req.covers_range(1, 3));
    }

    #[test]
    fn plan_download_rules_for_replace_safety_batches_and_intents() {
        let a = MediaId(10);
        let existing = |id: i64, eps: &[u32], hash: &str, status: ExistingStatus, owned: bool| {
            ExistingDownload {
                id,
                media_id: Some(a),
                episodes: eps.to_vec(),
                info_hash: Some(hash.into()),
                link: format!("https://example/{hash}"),
                client: crate::settings::ClientKind::QBittorrent,
                status,
                started_by_seiton: owned,
            }
        };
        let cand = |eps: &[u32], hash: &str| CandidateDownload {
            media_id: Some(a),
            episodes: eps.to_vec(),
            info_hash: Some(hash.into()),
            link: format!("https://example/{hash}"),
        };

        // ClickSearch and Automatic skip when covered, on disk, or mixed, and never replace.
        for intent in [
            DownloadIntent::Automatic,
            DownloadIntent::ClickSearch { after_id: 0 },
        ] {
            assert_eq!(
                plan_download(&cand(&[5], "new"), &[], &[5], intent, false),
                DownloadPlan::Skip
            );
            assert_eq!(
                plan_download(
                    &cand(&[5], "new"),
                    &[existing(1, &[5], "old", ExistingStatus::Failed, true)],
                    &[],
                    intent,
                    false
                ),
                DownloadPlan::Skip
            );
            assert_eq!(
                plan_download(
                    &cand(&[1, 2], "new"),
                    &[existing(1, &[2], "old", ExistingStatus::Downloading, true)],
                    &[1],
                    intent,
                    false
                ),
                DownloadPlan::Skip
            );
        }

        // ClickSearch allows downloading over older Unknown/Finished rows (e.g. external app or
        // deleted finished file), but skips when such a row arrived *during* the search.
        for status in [ExistingStatus::Unknown, ExistingStatus::Finished] {
            assert_eq!(
                plan_download(
                    &cand(&[5], "new"),
                    &[existing(3, &[5], "old", status, true)],
                    &[],
                    DownloadIntent::ClickSearch { after_id: 3 },
                    false
                ),
                DownloadPlan::Add
            );
            assert_eq!(
                plan_download(
                    &cand(&[5], "new"),
                    &[existing(4, &[5], "new_during", status, true)],
                    &[],
                    DownloadIntent::ClickSearch { after_id: 3 },
                    false
                ),
                DownloadPlan::Skip
            );
        }

        // UserPick replaces waiting, held, failed, or downloading for exact same episodes.
        for status in [
            ExistingStatus::Waiting,
            ExistingStatus::Held,
            ExistingStatus::Failed,
            ExistingStatus::Downloading,
        ] {
            let ex = [existing(7, &[5], "old", status, true)];
            assert_eq!(
                plan_download(
                    &cand(&[5], "new"),
                    &ex,
                    &[],
                    DownloadIntent::UserPick {
                        allow_replace: true
                    },
                    false
                ),
                DownloadPlan::Replace(vec![7]),
                "status {status:?}"
            );
            // Without allow_replace, never replaces silently.
            assert_eq!(
                plan_download(
                    &cand(&[5], "new"),
                    &ex,
                    &[],
                    DownloadIntent::UserPick {
                        allow_replace: false
                    },
                    false
                ),
                DownloadPlan::NeedsConfirmReplace(vec![7]),
                "status {status:?}"
            );
        }

        // NEVER replace: finished, batch covering other episodes, adopted (not started by Seiton),
        // or unknown (external / unreachable client with unknown progress).
        let pick = DownloadIntent::UserPick {
            allow_replace: true,
        };
        assert_eq!(
            plan_download(
                &cand(&[5], "new"),
                &[existing(1, &[5], "old", ExistingStatus::Finished, true)],
                &[],
                pick,
                false
            ),
            DownloadPlan::Add
        );
        assert_eq!(
            plan_download(
                &cand(&[5], "new"),
                &[existing(
                    1,
                    &[1, 2, 3, 4, 5],
                    "batch",
                    ExistingStatus::Downloading,
                    true
                )],
                &[],
                pick,
                false
            ),
            DownloadPlan::Add
        );
        assert_eq!(
            plan_download(
                &cand(&[5], "new"),
                &[existing(1, &[5], "old", ExistingStatus::Downloading, false)],
                &[],
                pick,
                false
            ),
            DownloadPlan::Add
        );
        assert_eq!(
            plan_download(
                &cand(&[5], "new"),
                &[existing(1, &[5], "old", ExistingStatus::Unknown, true)],
                &[],
                pick,
                false
            ),
            DownloadPlan::Add
        );

        // Same release on hold starts when queue starts automatically, skips when manual.
        let held = [existing(9, &[5], "same", ExistingStatus::Held, true)];
        assert_eq!(
            plan_download(&cand(&[5], "SAME"), &held, &[], pick, false),
            DownloadPlan::StartHeld(9)
        );
        assert_eq!(
            plan_download(&cand(&[5], "SAME"), &held, &[], pick, true),
            DownloadPlan::Skip
        );

        // Same batch torrent for DIFFERENT episodes is allowed to add.
        let batch_ep1 = [existing(
            3,
            &[1],
            "batch",
            ExistingStatus::Downloading,
            true,
        )];
        assert_eq!(
            plan_download(&cand(&[2], "batch"), &batch_ep1, &[], pick, false),
            DownloadPlan::Add
        );
    }

    #[test]
    fn pending_removal_action_only_removes_certainly_unfinished_torrents() {
        use crate::clients::{ClientTorrent, TorrentStatus, qbit_status, transmission_status};
        let mk = |status: TorrentStatus, progress: f64, error: Option<&str>| ClientTorrent {
            name: "T".into(),
            hash: "abc".into(),
            size: 100,
            progress,
            download_speed: 0,
            upload_speed: 0,
            eta: 0,
            seeds: 0,
            status,
            error: error.map(str::to_string),
            content_path: String::new(),
            preload: None,
        };

        assert_eq!(pending_removal_action(None), RemovalAction::Drop);

        // Certainly unfinished: downloading, waiting to download, or stopped as a download.
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("downloading"), 0.5, None))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("queuedDL"), 0.0, None))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("pausedDL"), 0.4, None))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(3, false), 0.1, None))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(0, false), 0.4, None))),
            RemovalAction::Remove
        );

        // Checking / verifying / moving / error: defer (never delete).
        for st in ["checkingUP", "checkingDL", "checkingResumeData", "moving"] {
            assert_eq!(
                pending_removal_action(Some(&mk(qbit_status(st), 0.4, None))),
                RemovalAction::Defer,
                "qBit {st} must defer"
            );
        }
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(1, false), 0.4, None))),
            RemovalAction::Defer
        );
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(2, false), 0.4, None))),
            RemovalAction::Defer
        );
        // Missing files can be a finished torrent on a disconnected drive: defer.
        assert_eq!(
            pending_removal_action(Some(&mk(TorrentStatus::Paused, 0.4, Some("Files missing")))),
            RemovalAction::Defer
        );
        assert_eq!(
            pending_removal_action(Some(&mk(
                qbit_status("missingFiles"),
                0.62,
                Some("Files missing")
            ))),
            RemovalAction::Defer
        );
        assert_eq!(
            pending_removal_action(Some(&mk(
                TorrentStatus::Paused,
                0.62,
                Some("No data found! Ensure your drives are connected")
            ))),
            RemovalAction::Defer
        );

        // Other errors below 100% are certainly unfinished: remove.
        assert_eq!(
            pending_removal_action(Some(&mk(
                qbit_status("error"),
                0.62,
                Some("No space left on device")
            ))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("error"), 0.0, Some("Error")))),
            RemovalAction::Remove
        );
        assert_eq!(
            pending_removal_action(Some(&mk(
                transmission_status(0, false),
                0.62,
                Some("Disk full")
            ))),
            RemovalAction::Remove
        );
        // An errored torrent at 100% is not unfinished: defer.
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("error"), 1.0, Some("Disk full")))),
            RemovalAction::Defer
        );

        // Finished / seeding / stopped complete: drop (never delete).
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("stalledUP"), 1.0, None))),
            RemovalAction::Drop
        );
        assert_eq!(
            pending_removal_action(Some(&mk(qbit_status("pausedUP"), 1.0, None))),
            RemovalAction::Drop
        );
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(0, false), 1.0, None))),
            RemovalAction::Drop
        );
        assert_eq!(
            pending_removal_action(Some(&mk(transmission_status(0, true), 1.0, None))),
            RemovalAction::Drop
        );
    }

    #[test]
    fn builtin_pending_removal_action_handles_errors_and_missing_files() {
        use crate::repo::BuiltinTorrent;
        let mk = |have: u64, size: u64, done_at: Option<i64>, error: Option<&str>| BuiltinTorrent {
            hash: "abc".into(),
            have,
            size,
            done_at,
            error: error.map(str::to_string),
            ..Default::default()
        };

        assert_eq!(
            builtin_pending_removal_action(None, false),
            RemovalAction::Drop
        );
        assert_eq!(
            builtin_pending_removal_action(Some(&mk(100, 100, Some(10), Some("Disk full"))), false),
            RemovalAction::Drop
        );
        // Unfinished error (disk full at 62%): remove.
        assert_eq!(
            builtin_pending_removal_action(
                Some(&mk(62, 100, None, Some("No space left on device"))),
                false
            ),
            RemovalAction::Remove
        );
        // Unfinished error at 0% before metadata: remove.
        assert_eq!(
            builtin_pending_removal_action(Some(&mk(0, 0, None, Some("Permission denied"))), false),
            RemovalAction::Remove
        );
        // Files missing or folder missing or drive away: defer.
        assert_eq!(
            builtin_pending_removal_action(
                Some(&mk(62, 100, None, Some("The files were moved or deleted."))),
                false
            ),
            RemovalAction::Defer
        );
        assert_eq!(
            builtin_pending_removal_action(
                Some(&mk(62, 100, None, Some("Folder not found: /mnt/usb/Show"))),
                false
            ),
            RemovalAction::Defer
        );
        assert_eq!(
            builtin_pending_removal_action(Some(&mk(62, 100, None, Some("I/O error"))), true),
            RemovalAction::Defer
        );
        // Already has all bytes (have >= size) without done_at: defer.
        assert_eq!(
            builtin_pending_removal_action(Some(&mk(100, 100, None, Some("Disk full"))), false),
            RemovalAction::Defer
        );
    }
}
