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
}

impl DownloadOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadOrigin::Manual => "manual",
            DownloadOrigin::Search => "search",
            DownloadOrigin::FilterAuto => "filter_auto",
            DownloadOrigin::Rule => "rule",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "search" => DownloadOrigin::Search,
            "filter_auto" => DownloadOrigin::FilterAuto,
            "rule" => DownloadOrigin::Rule,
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
}
