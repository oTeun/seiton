//! Incremental library scans over the persistent index (LIBR-05, LIBR-10, MATCH-16..18).
//!
//! A scan walks the folders, then [`plan_scan`] compares what it found with the stored rows:
//! unchanged matched files (same size and mtime) are kept without parsing, locked and ignored
//! files are kept as the user left them, files the scan could not look for (an unavailable or
//! suddenly empty library folder, a read error) are shelved (kept, not deleted), and only new,
//! changed or still unmatched files are parsed and matched.
//! [`prepare_scan`] parses and matches (applying the user's matching rules and folder
//! assignments); the caller may then fetch [`crate::missing_data`] for
//! [`PreparedScan::files`]; [`finish_scan`] hydrates, applies the episode rules and returns
//! the rows to store plus the new index.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use seiton_core::AnimeId;
use seiton_matching::{
    EpisodeData, FileKind, Hydrator, LocalFile, MatchReason, Matcher, MediaContainer,
    normalize_path, value_contains_ignored_keywords,
};
use seiton_store::{LocalDirRow, LocalFileRow};

use crate::rules::CompiledRules;
use crate::{LibraryIndex, ScanOptions};

/// A video file found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    /// The library folder it was found under.
    pub root: PathBuf,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
}

/// What a walk over the library folders saw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    pub files: Vec<DiscoveredFile>,
    /// Files and folders that are not there or gave a read error: nothing is known about what
    /// is below them.
    pub unread: Vec<PathBuf>,
    /// Library folders with a read error that does not say where.
    pub unread_within: Vec<PathBuf>,
    /// Library folders with nothing visible in them, like the mount point of an unmounted drive.
    pub empty: Vec<PathBuf>,
}

/// Every video file under the folders with its size and mtime (LIBR-02 filters).
pub fn discover_files<P: AsRef<Path>>(folders: &[P], opts: &ScanOptions) -> Discovery {
    let mut out = Discovery::default();
    let mut seen = HashSet::new();
    for root in folders {
        let root = root.as_ref();
        if !root.is_dir() {
            out.unread.push(root.to_path_buf());
            continue;
        }
        let walker = walkdir::WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0 || !name.starts_with('.')
            });
        let mut empty = true;
        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("library scan: {e}");
                    empty = false;
                    match e.path() {
                        Some(p) => out.unread.push(p.to_path_buf()),
                        None => out.unread_within.push(root.to_path_buf()),
                    }
                    continue;
                }
            };
            empty &= entry.depth() == 0;
            if entry.file_type().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy();
            if name.starts_with("._") || !seiton_matching::is_video_file(&name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                out.unread.push(entry.into_path());
                continue;
            };
            if meta.len() < opts.min_file_size {
                continue;
            }
            let path = entry.into_path();
            if !seen.insert(normalize_path(&path.to_string_lossy())) {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            out.files.push(DiscoveredFile {
                path,
                root: root.to_path_buf(),
                size: meta.len(),
                mtime,
            });
        }
        if !root.is_dir() {
            // The drive went away during the walk.
            out.unread.push(root.to_path_buf());
        } else if empty {
            out.empty.push(root.to_path_buf());
        }
    }
    out.files.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// What a scan does with each file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScanPlan {
    /// Stored rows that stay as they are (refreshed size/mtime/root).
    pub keep: Vec<LocalFileRow>,
    /// Files to parse and match.
    pub parse: Vec<DiscoveredFile>,
    /// Stored paths to delete (gone from disk, or their library folder was removed).
    pub remove: Vec<String>,
    /// How many of `remove` are files kept under another path.
    pub moved: usize,
    /// Rows kept while the scan cannot look for their files.
    pub shelve: Vec<LocalFileRow>,
}

fn key(p: &str) -> String {
    normalize_path(p).trim_end_matches('/').to_string()
}

fn keys(paths: &[PathBuf]) -> HashSet<String> {
    paths.iter().map(|p| key(&p.to_string_lossy())).collect()
}

/// Whether `path` (a [`key`]) is one of `folders` or below one.
fn within(path: &str, folders: &HashSet<String>) -> bool {
    !folders.is_empty()
        && (folders.contains(path)
            || path
                .match_indices('/')
                .any(|(i, _)| folders.contains(&path[..i])))
}

/// Whether a stored file, by its key or its library folder, belongs to one of `folders`.
fn stored_in(k: &str, r: &LocalFileRow, folders: &HashSet<String>) -> bool {
    within(k, folders) || folders.contains(&key(&r.root))
}

/// Locked and ignored files that were renamed or moved outside Seiton (#241): stored key by
/// the key of the new path. A rename keeps the size and the mtime, so nothing is read from the
/// files. Only a pair that is unique on both sides counts; rows in an `unread` place stay
/// shelved.
fn moved_files(
    stored: &HashMap<String, LocalFileRow>,
    discovered: &[DiscoveredFile],
    unread: &HashSet<String>,
) -> HashMap<String, String> {
    let on_disk: HashSet<String> = discovered
        .iter()
        .map(|d| key(&d.path.to_string_lossy()))
        .collect();
    let mut gone: HashMap<(u64, i64), Vec<&String>> = HashMap::new();
    for (k, r) in stored {
        if (r.locked || r.ignored)
            && r.mtime != 0
            && !on_disk.contains(k)
            && !stored_in(k, r, unread)
        {
            gone.entry((r.size, r.mtime)).or_default().push(k);
        }
    }
    if gone.is_empty() {
        return HashMap::new();
    }
    let mut new: HashMap<(u64, i64), Vec<String>> = HashMap::new();
    for d in discovered {
        let k = key(&d.path.to_string_lossy());
        if gone.contains_key(&(d.size, d.mtime)) && !stored.contains_key(&k) {
            new.entry((d.size, d.mtime)).or_default().push(k);
        }
    }
    new.into_iter()
        .filter_map(|(id, to)| match (to.as_slice(), gone[&id].as_slice()) {
            ([to], [from]) => Some((to.clone(), (*from).clone())),
            _ => None,
        })
        .collect()
}

/// Compare stored rows with what the walk saw. `roots` are the configured library folders.
/// `force` parses every file that is not locked or ignored (a full rescan).
pub fn plan_scan(
    existing: Vec<LocalFileRow>,
    disk: Discovery,
    roots: &[PathBuf],
    force: bool,
) -> ScanPlan {
    let mut stored: HashMap<String, LocalFileRow> =
        existing.into_iter().map(|r| (key(&r.path), r)).collect();
    let (roots, unread, empty) = (keys(roots), keys(&disk.unread), keys(&disk.empty));
    let moved = moved_files(&stored, &disk.files, &unread);
    // Library folders whose shelved files are back.
    let mut back: HashSet<String> = HashSet::new();
    let mut plan = ScanPlan::default();
    for d in disk.files {
        let path = d.path.to_string_lossy().into_owned();
        let root = d.root.to_string_lossy().into_owned();
        let at = key(&path);
        match stored.remove(moved.get(&at).unwrap_or(&at)) {
            Some(row) => {
                let unchanged = row.size == d.size && row.mtime == d.mtime;
                // Not a new download of the same file.
                if row.shelved && unchanged && key(&row.path) == at {
                    back.insert(key(&row.root));
                }
                if row.path != path {
                    plan.remove.push(row.path.clone());
                    plan.moved += 1;
                }
                let keep = row.locked
                    || row.ignored
                    || (!force && unchanged && row.media_id.is_some() && !row.kind.is_empty());
                if keep {
                    plan.keep.push(LocalFileRow {
                        path,
                        root,
                        size: d.size,
                        mtime: d.mtime,
                        shelved: false,
                        ..row
                    });
                } else {
                    plan.parse.push(d);
                }
            }
            None => plan.parse.push(d),
        }
    }
    let mut rest: Vec<(String, LocalFileRow)> = stored.into_iter().collect();
    rest.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    for (k, row) in rest {
        let root = key(&row.root);
        // A locked file under `min_file_size` was skipped by discovery: keep it while it still
        // exists on disk under a configured library folder.
        if row.locked && roots.contains(&root) && Path::new(&row.path).is_file() {
            plan.keep.push(LocalFileRow {
                shelved: false,
                ..row
            });
            continue;
        }
        // Not seen, but not known to be gone either: keep the file until it comes back. A new
        // download can land in the mount point of a drive that is still away, so what the user
        // did by hand also outlives an empty folder that fills up, until one of its files is
        // back.
        let away = stored_in(&k, &row, &unread)
            || stored_in(&k, &row, &empty)
            || (row.shelved && (row.locked || row.ignored) && !back.contains(&root));
        if away && roots.contains(&root) {
            plan.shelve.push(LocalFileRow {
                shelved: true,
                ..row
            });
        } else {
            plan.remove.push(row.path);
        }
    }
    plan
}

/// Scan stages for progress reporting (MATCH-16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanStage {
    Discovering,
    Matching,
    Fetching,
    Hydrating,
    Saving,
    Done,
}

impl ScanStage {
    pub fn label(self) -> &'static str {
        match self {
            ScanStage::Discovering => "Looking for files",
            ScanStage::Matching => "Matching files",
            ScanStage::Fetching => "Fetching episode data",
            ScanStage::Hydrating => "Assigning episodes",
            ScanStage::Saving => "Saving",
            ScanStage::Done => "Done",
        }
    }

    /// Rough overall percentage at the start of the stage.
    pub fn percent(self) -> u8 {
        match self {
            ScanStage::Discovering => 0,
            ScanStage::Matching => 30,
            ScanStage::Fetching => 60,
            ScanStage::Hydrating => 75,
            ScanStage::Saving => 90,
            ScanStage::Done => 100,
        }
    }
}

/// What a scan did (MATCH-16 scan summary).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanSummary {
    /// Video files found on disk.
    pub found: usize,
    /// Files parsed and matched this time.
    pub parsed: usize,
    /// Files kept without parsing.
    pub unchanged: usize,
    pub removed: usize,
    pub shelved: usize,
    /// Recognized files in the index (after the scan).
    pub recognized: usize,
    pub unrecognized: usize,
    pub locked: usize,
    pub ignored: usize,
    /// Folders identified as an anime.
    pub folders: usize,
    pub millis: u64,
}

impl ScanSummary {
    pub fn message(&self) -> String {
        let total = self.recognized + self.unrecognized;
        let mut s = if total == 0 {
            "Library scanned: no video files found".to_string()
        } else {
            let word = if total == 1 { "file" } else { "files" };
            format!(
                "Library scanned: {} of {total} {word} recognized",
                self.recognized
            )
        };
        if self.parsed > 0 && self.unchanged > 0 {
            s.push_str(&format!(" ({} new or changed)", self.parsed));
        }
        if self.removed > 0 {
            s.push_str(&format!(" \u{b7} {} removed", self.removed));
        }
        if self.shelved > 0 {
            s.push_str(&format!(" \u{b7} {} unavailable", self.shelved));
        }
        s
    }
}

/// Parsed and matched files waiting for hydration.
pub struct PreparedScan {
    plan: ScanPlan,
    files: Vec<LocalFile>,
    sources: Vec<DiscoveredFile>,
    /// Files whose anime came from a matching rule.
    ruled: HashSet<usize>,
    dirs: Vec<LocalDirRow>,
    scanned_roots: Vec<String>,
    found: usize,
    started: Instant,
}

impl PreparedScan {
    /// The files to hydrate (for [`crate::missing_data`]).
    pub fn files(&self) -> &[LocalFile] {
        &self.files
    }
}

/// Folders below `root` that contain `file`, closest last.
fn dirs_between(root: &Path, file: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = file.parent();
    while let Some(d) = cur {
        if d == root || !d.starts_with(root) {
            break;
        }
        out.push(d.to_path_buf());
        cur = d.parent();
    }
    out.reverse();
    out
}

/// LIBR-10 (Taiga `OnDirectory`): identify folders by their name alone, without episode
/// checks. Keyword folders ("Extras", "Specials") are skipped.
pub fn identify_dirs(files: &[DiscoveredFile], container: &MediaContainer) -> Vec<LocalDirRow> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    let matcher = Matcher::new(container);
    for f in files {
        for dir in dirs_between(&f.root, &f.path) {
            if !seen.insert(dir.clone()) {
                continue;
            }
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.is_empty() || value_contains_ignored_keywords(&name) {
                continue;
            }
            let lf = LocalFile::from_parts(&dir.to_string_lossy(), &name, &[] as &[&str]);
            let o = matcher.match_file(&lf);
            if let (Some(id), MatchReason::Scored | MatchReason::UserSynonym) =
                (o.media_id, o.reason)
            {
                out.push(LocalDirRow {
                    path: dir.to_string_lossy().into_owned(),
                    media_id: id,
                    root: f.root.to_string_lossy().into_owned(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Discover, plan, parse and match. `progress` is told about stage changes.
pub fn prepare_scan(
    existing: Vec<LocalFileRow>,
    folders: &[PathBuf],
    opts: &ScanOptions,
    container: &MediaContainer,
    rules: &CompiledRules,
    force: bool,
    progress: &mut dyn FnMut(ScanStage),
) -> PreparedScan {
    let started = Instant::now();
    progress(ScanStage::Discovering);
    let mut disk = discover_files(folders, opts);
    // Keep locked files that are smaller than `min_file_size` with fresh size/mtime.
    let folder_keys = keys(folders);
    let mut seen: HashSet<String> = disk
        .files
        .iter()
        .map(|d| key(&d.path.to_string_lossy()))
        .collect();
    for r in &existing {
        let k = key(&r.path);
        if r.locked
            && folder_keys.contains(&key(&r.root))
            && !seen.contains(&k)
            && let Ok(meta) = std::fs::metadata(&r.path)
            && meta.is_file()
        {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            seen.insert(k);
            disk.files.push(DiscoveredFile {
                path: PathBuf::from(&r.path),
                root: PathBuf::from(&r.root),
                size: meta.len(),
                mtime,
            });
        }
    }
    if !disk.unread_within.is_empty() {
        // Somewhere in these folders the walk could not go on. A stored file it did not come
        // across is only gone if it cannot be found on its own either.
        let unread_within = keys(&disk.unread_within);
        let seen: HashSet<String> = disk
            .files
            .iter()
            .map(|d| key(&d.path.to_string_lossy()))
            .collect();
        for r in &existing {
            let k = key(&r.path);
            if within(&k, &unread_within)
                && !seen.contains(&k)
                && !std::fs::symlink_metadata(&r.path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                disk.unread.push(PathBuf::from(&r.path));
            }
        }
    }
    if !opts.unfinished.is_empty() {
        let unfinished: HashSet<String> = opts.unfinished.iter().map(|p| key(p)).collect();
        let stored: HashSet<String> = existing.iter().map(|r| key(&r.path)).collect();
        disk.files.retain(|d| {
            let k = key(&d.path.to_string_lossy());
            !unfinished.contains(&k) || stored.contains(&k)
        });
    }
    let found = disk.files.len();
    progress(ScanStage::Matching);
    let dirs = identify_dirs(&disk.files, container);
    let away: Vec<PathBuf> = [&disk.unread[..], &disk.empty].concat();
    let plan = plan_scan(existing, disk, folders, force);

    let root_strings: Vec<String> = folders
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    let sources = plan.parse.clone();
    let mut files: Vec<LocalFile> = sources
        .iter()
        .map(|d| LocalFile::new(&d.path.to_string_lossy(), &root_strings))
        .collect();
    let mut ruled = HashSet::new();
    for (i, f) in files.iter_mut().enumerate() {
        if let Some(id) = rules.match_path(&f.path) {
            f.media_id = Some(id);
            ruled.insert(i);
        }
    }
    Matcher::new(container).match_files(&mut files);
    // Files the matcher could not place belong to the closest identified folder, when they
    // carry an episode number.
    let dir_of: HashMap<String, AnimeId> =
        dirs.iter().map(|d| (key(&d.path), d.media_id)).collect();
    for (f, src) in files.iter_mut().zip(&sources) {
        if f.media_id.is_none() && f.parsed_episode().is_some() && !f.is_probably_nc() {
            f.media_id = dirs_between(&src.root, &src.path)
                .iter()
                .rev()
                .find_map(|d| dir_of.get(&key(&d.to_string_lossy())).copied());
        }
    }
    // A library folder that is away with its files keeps its identified folders too.
    let shelved: HashSet<&str> = plan.shelve.iter().map(|r| r.root.as_str()).collect();
    let scanned_roots = folders
        .iter()
        .map(|f| (f, f.to_string_lossy().into_owned()))
        .filter(|(f, root)| !(away.contains(f) && shelved.contains(root.as_str())))
        .map(|(_, root)| root)
        .collect();
    PreparedScan {
        plan,
        files,
        sources,
        ruled,
        dirs,
        scanned_roots,
        found,
        started,
    }
}

/// The finished scan: rows to store and the new index.
pub struct ScanOutcome {
    /// Rows to upsert (every row of the new index, plus shelved ones).
    pub put: Vec<LocalFileRow>,
    pub remove: Vec<String>,
    /// Identified folders of `scanned_roots` (other roots keep theirs).
    pub dirs: Vec<LocalDirRow>,
    pub scanned_roots: Vec<String>,
    pub index: LibraryIndex,
    pub summary: ScanSummary,
}

pub(crate) fn parsed_json(f: &LocalFile) -> serde_json::Value {
    serde_json::json!({
        "title": f.parsed.title,
        "episode": f.parsed.episode,
        "group": f.parsed.release_group,
        "folder": f.folder_title(),
    })
}

/// Hydrate the parsed files, apply episode rules and assemble the result.
pub fn finish_scan(
    prepared: PreparedScan,
    container: &MediaContainer,
    data: &dyn EpisodeData,
    rules: &CompiledRules,
    other_dirs: Vec<LocalDirRow>,
) -> ScanOutcome {
    let PreparedScan {
        plan,
        mut files,
        sources,
        ruled,
        dirs,
        scanned_roots,
        found,
        started,
    } = prepared;
    Hydrator::new(container, data).hydrate(&mut files);
    let mut new_rows = Vec::with_capacity(files.len());
    for (i, (mut f, src)) in files.into_iter().zip(sources).enumerate() {
        if let Some(hit) = rules.hydrate(&f.name, f.media_id) {
            if f.media_id.is_none() {
                f.media_id = hit.media;
            }
            if f.media_id.is_some() {
                f.metadata.episode = hit.episode;
                f.metadata.first_episode = hit.episode;
                f.metadata.kind = Some(hit.kind);
            }
        }
        // A rule-matched file whose anime is not in the container was not hydrated.
        if ruled.contains(&i) && f.metadata.kind.is_none() {
            f.metadata.kind = Some(FileKind::Main);
            f.metadata.episode = f.parsed_episode().unwrap_or(1).max(0);
            f.metadata.first_episode = (f.metadata.episode - f.range_len()).max(0);
        }
        let matched = f.media_id.is_some() && f.metadata.kind.is_some();
        let double = matched && (1..f.metadata.episode).contains(&f.metadata.first_episode);
        new_rows.push(LocalFileRow {
            path: src.path.to_string_lossy().into_owned(),
            parsed: parsed_json(&f),
            media_id: if matched { f.media_id } else { None },
            episode: (matched && f.metadata.episode >= 0).then_some(f.metadata.episode as u32),
            first_episode: double.then_some(f.metadata.first_episode as u32),
            kind: if matched {
                f.metadata.kind.map_or("", FileKind::as_str).to_string()
            } else {
                String::new()
            },
            locked: false,
            ignored: false,
            mtime: src.mtime,
            size: src.size,
            root: src.root.to_string_lossy().into_owned(),
            shelved: false,
        });
    }
    let parsed = new_rows.len();
    let ScanPlan {
        keep,
        remove,
        moved,
        shelve,
        ..
    } = plan;
    let unchanged = keep.len();
    let shelved = shelve.len();
    let mut put = keep;
    put.extend(new_rows);
    put.extend(shelve);
    put.sort_by(|a, b| a.path.cmp(&b.path));
    let mut all_dirs = other_dirs;
    all_dirs.retain(|d| !scanned_roots.contains(&d.root));
    all_dirs.extend(dirs.iter().cloned());
    let index = LibraryIndex::from_rows(put.clone(), all_dirs);
    let summary = ScanSummary {
        found,
        parsed,
        unchanged,
        removed: remove.len() - moved,
        shelved,
        recognized: index.files().len(),
        unrecognized: index.unmatched().len(),
        locked: put.iter().filter(|r| r.locked).count(),
        ignored: put.iter().filter(|r| r.ignored).count(),
        folders: dirs.len(),
        millis: started.elapsed().as_millis() as u64,
    };
    ScanOutcome {
        put,
        remove,
        dirs,
        scanned_roots,
        index,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::MediaFormat;
    use seiton_matching::{MatchMedia, NoEpisodeData};
    use seiton_store::settings::{HydrationRule, MatchRule};

    fn row(path: &str, root: &str, size: u64, mtime: i64, media: Option<u32>) -> LocalFileRow {
        LocalFileRow {
            path: path.into(),
            root: root.into(),
            size,
            mtime,
            media_id: media.map(AnimeId),
            episode: media.map(|_| 1),
            kind: if media.is_some() {
                "main".into()
            } else {
                String::new()
            },
            ..Default::default()
        }
    }

    fn episode(id: u32, n: u32) -> crate::Known {
        crate::Known::File {
            anime_id: AnimeId(id),
            first: n,
            episode: n,
            kind: FileKind::Main,
        }
    }

    fn found(path: &str, root: &str, size: u64, mtime: i64) -> DiscoveredFile {
        DiscoveredFile {
            path: path.into(),
            root: root.into(),
            size,
            mtime,
        }
    }

    #[test]
    fn incremental_plan() {
        let existing = vec![
            row("E:/A/same.mkv", "E:/A", 10, 1, Some(1)),
            row("E:/A/changed.mkv", "E:/A", 10, 1, Some(1)),
            row("E:/A/unmatched.mkv", "E:/A", 10, 1, None),
            LocalFileRow {
                locked: true,
                ..row("E:/A/locked.mkv", "E:/A", 10, 1, Some(2))
            },
            LocalFileRow {
                ignored: true,
                ..row("E:/A/ignored.mkv", "E:/A", 10, 1, None)
            },
            row("E:/A/gone.mkv", "E:/A", 10, 1, Some(1)),
            row("F:/B/offline.mkv", "F:/B", 10, 1, Some(1)),
            row("G:/C/removed-root.mkv", "G:/C", 10, 1, Some(1)),
        ];
        let disk = vec![
            found("E:/A/same.mkv", "E:/A", 10, 1),
            found("E:/A/changed.mkv", "E:/A", 11, 2),
            found("E:/A/unmatched.mkv", "E:/A", 10, 1),
            found("E:/A/locked.mkv", "E:/A", 12, 3),
            found("E:/A/ignored.mkv", "E:/A", 10, 1),
            found("E:/A/new.mkv", "E:/A", 10, 1),
        ];
        let disk = Discovery {
            files: disk,
            unread: vec!["F:/B".into()],
            ..Default::default()
        };
        let roots = ["E:/A".into(), "F:/B".into()];
        let p = plan_scan(existing.clone(), disk.clone(), &roots, false);
        let names = |v: &[LocalFileRow]| v.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(&p.keep),
            ["E:/A/same.mkv", "E:/A/locked.mkv", "E:/A/ignored.mkv"]
        );
        assert_eq!(p.keep[1].size, 12);
        let parse: Vec<_> = p.parse.iter().map(|d| d.path.clone()).collect();
        assert_eq!(
            parse,
            [
                PathBuf::from("E:/A/changed.mkv"),
                "E:/A/unmatched.mkv".into(),
                "E:/A/new.mkv".into()
            ]
        );
        assert_eq!(names(&p.shelve), ["F:/B/offline.mkv"]);
        assert!(p.shelve[0].shelved);
        assert_eq!(p.remove, ["E:/A/gone.mkv", "G:/C/removed-root.mkv"]);

        // A full rescan parses everything except locked and ignored files.
        let f = plan_scan(existing, disk, &roots, true);
        assert_eq!(names(&f.keep), ["E:/A/locked.mkv", "E:/A/ignored.mkv"]);
        assert_eq!(f.parse.len(), 4);
    }

    #[test]
    fn case_only_path_change_replaces_the_row() {
        let p = plan_scan(
            vec![row("e:/a/Show.mkv", "E:/A", 1, 1, Some(1))],
            Discovery {
                files: vec![found("E:/A/Show.mkv", "E:/A", 1, 1)],
                ..Default::default()
            },
            &["E:/A".into()],
            false,
        );
        assert_eq!(p.keep[0].path, "E:/A/Show.mkv");
        assert_eq!(p.remove, ["e:/a/Show.mkv"]);
    }

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"12345678").unwrap();
    }

    #[test]
    fn scan_with_rules_folders_and_rescan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        write(&root.join("Sousou no Frieren/[SubsPlease] Sousou no Frieren - 01.mkv"));
        write(&root.join("Sousou no Frieren/02.mkv"));
        write(&root.join("Mystery/Mystery Show - 30.mkv"));
        write(&root.join("Other/Completely Unknown - 01.mkv"));
        let container = MediaContainer::new([
            MatchMedia {
                id: AnimeId(154587),
                romaji: "Sousou no Frieren".into(),
                episodes: Some(28),
                format: Some(MediaFormat::Tv),
                ..Default::default()
            },
            MatchMedia {
                id: AnimeId(99),
                romaji: "Something Else".into(),
                episodes: Some(12),
                format: Some(MediaFormat::Tv),
                ..Default::default()
            },
        ]);
        let (rules, errors) = CompiledRules::compile(
            &[MatchRule {
                pattern: "/Mystery/".into(),
                media_id: 99,
            }],
            &[HydrationRule {
                pattern: r"Mystery Show - (\d+)".into(),
                media_id: 99,
                episode: "$1 - 24".into(),
                kind: String::new(),
            }],
        );
        assert!(errors.is_empty());
        let opts = ScanOptions {
            min_file_size: 1,
            ..Default::default()
        };
        let folders = vec![root.clone()];
        let mut stages = Vec::new();
        let prep = prepare_scan(
            Vec::new(),
            &folders,
            &opts,
            &container,
            &rules,
            false,
            &mut |s| stages.push(s),
        );
        assert_eq!(stages, [ScanStage::Discovering, ScanStage::Matching]);
        assert_eq!(prep.files().len(), 4);
        let out = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
        assert_eq!(out.index.available(AnimeId(154587)), [1, 2]);
        assert_eq!(out.index.available(AnimeId(99)), [6]);
        assert_eq!(out.summary.recognized, 3);
        assert_eq!(out.summary.unrecognized, 1);
        assert!(out.dirs.iter().any(|d| d.media_id == AnimeId(154587)));
        assert!(
            out.index
                .folder_of(AnimeId(154587))
                .unwrap()
                .ends_with("Sousou no Frieren")
        );

        // Second scan: nothing changed, only the unmatched file is parsed again.
        let prep = prepare_scan(
            out.put.clone(),
            &folders,
            &opts,
            &container,
            &rules,
            false,
            &mut |_| {},
        );
        assert_eq!(prep.files().len(), 1);
        let again = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
        assert_eq!(again.summary.unchanged, 3);
        assert_eq!(again.index.available(AnimeId(99)), [6]);
        assert!(again.summary.message().contains("3 of 4"));

        // #361: files still being downloaded are left out, one the library has already is not.
        let paths: Vec<String> = out.put.iter().map(|r| r.path.clone()).collect();
        let downloading = ScanOptions {
            unfinished: paths.clone(),
            ..opts.clone()
        };
        let found = |existing: Vec<LocalFileRow>| {
            let prep = prepare_scan(
                existing,
                &folders,
                &downloading,
                &container,
                &rules,
                false,
                &mut |_| {},
            );
            let out = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
            (out.put.len(), out.remove)
        };
        assert_eq!(found(Vec::new()), (0, Vec::new()));
        assert_eq!(found(out.put.clone()), (paths.len(), Vec::new()));

        // The folder disappears (unplugged drive): its files are shelved, not removed.
        let gone = vec![root.join("missing-drive")];
        let rows: Vec<LocalFileRow> = again
            .put
            .iter()
            .cloned()
            .map(|mut r| {
                r.root = gone[0].to_string_lossy().into_owned();
                r
            })
            .collect();
        let prep = prepare_scan(rows, &gone, &opts, &container, &rules, false, &mut |_| {});
        let off = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
        assert_eq!(off.summary.shelved, 4);
        assert!(off.remove.is_empty());
        assert!(off.index.files().is_empty());
    }

    /// #241: a locked or ignored file renamed outside Seiton keeps its row, by size and mtime.
    #[test]
    fn plan_follows_files_renamed_outside_seiton() {
        let file = |path: &str, size: u64, mtime: i64| DiscoveredFile {
            path: path.into(),
            root: "/lib".into(),
            size,
            mtime,
        };
        let row = |path: &str, size: u64, mtime: i64, locked: bool| LocalFileRow {
            path: path.into(),
            root: "/lib".into(),
            media_id: locked.then_some(AnimeId(99)),
            episode: locked.then_some(7),
            kind: if locked { "main" } else { "" }.into(),
            locked,
            ignored: !locked,
            size,
            mtime,
            ..Default::default()
        };
        let plan_away =
            |rows: &[LocalFileRow], files: &[DiscoveredFile], unread: &[&str], empty: &[&str]| {
                let paths = |p: &[&str]| p.iter().map(PathBuf::from).collect();
                let disk = Discovery {
                    files: files.to_vec(),
                    unread: paths(unread),
                    empty: paths(empty),
                    ..Default::default()
                };
                plan_scan(rows.to_vec(), disk, &["/lib".into()], true)
            };
        let plan =
            |rows: &[LocalFileRow], files: &[DiscoveredFile]| plan_away(rows, files, &[], &[]);

        let rows = [
            row("/lib/a.mkv", 50, 5, true),
            row("/lib/b.mkv", 60, 6, false),
        ];
        let files = [file("/lib/new/x.mkv", 50, 5), file("/lib/y.mkv", 60, 6)];
        let p = plan(&rows, &files);
        assert!(p.parse.is_empty());
        assert_eq!(p.remove, ["/lib/a.mkv", "/lib/b.mkv"]);
        assert_eq!(p.moved, 2);
        assert_eq!(p.keep[0].path, "/lib/new/x.mkv");
        assert_eq!(
            (p.keep[0].media_id, p.keep[0].episode),
            (Some(AnimeId(99)), Some(7))
        );
        assert!(p.keep[0].locked && p.keep[1].ignored);

        let a = &rows[..1];
        // Another size or mtime is another file.
        assert!(plan(a, &[file("/lib/x.mkv", 51, 5)]).keep.is_empty());
        assert!(plan(a, &[file("/lib/x.mkv", 50, 4)]).keep.is_empty());
        // Two candidates on either side: no guess.
        let two = [file("/lib/x.mkv", 50, 5), file("/lib/y.mkv", 50, 5)];
        assert!(plan(a, &two).keep.is_empty());
        let twins = [a[0].clone(), row("/lib/c.mkv", 50, 5, true)];
        assert!(plan(&twins, &two[..1]).keep.is_empty());
        // A copy next to the original is a new file.
        let p = plan(a, &[file("/lib/a.mkv", 50, 5), file("/lib/x.mkv", 50, 5)]);
        assert_eq!((p.keep.len(), p.parse.len()), (1, 1));
        assert_eq!(p.keep[0].path, "/lib/a.mkv");
        // The old folder is offline: its file is shelved, not moved.
        let p = plan_away(a, &two[..1], &["/lib"], &[]);
        assert!(p.keep.is_empty());
        assert_eq!(p.shelve.len(), 1);
        // The old folder is empty: what was in it may have moved, the rest is shelved (#373).
        let p = plan_away(&rows, &two[..1], &[], &["/lib"]);
        assert_eq!(p.keep[0].path, "/lib/x.mkv");
        assert_eq!(p.remove, ["/lib/a.mkv"]);
        assert_eq!(p.shelve[0].path, "/lib/b.mkv");
        // Only that file is at a place that could not be read.
        let p = plan_away(&rows, &[], &["/lib/a.mkv"], &[]);
        assert_eq!(p.shelve[0].path, "/lib/a.mkv");
        assert_eq!(p.remove, ["/lib/b.mkv"]);
        // Shelved files outlive an unrelated or downloaded file, until one of them is back.
        let shelved = rows.clone().map(|r| LocalFileRow { shelved: true, ..r });
        for (size, mtime, kept) in [(50, 9, 1), (50, 5, 0)] {
            let p = plan(&shelved, &[file("/lib/a.mkv", size, mtime)]);
            assert_eq!((p.keep.len(), p.shelve.len()), (1, kept), "mtime {mtime}");
        }
        assert_eq!(plan(&shelved, &[file("/lib/n.mkv", 1, 1)]).shelve.len(), 2);
        // The start of a name is not a folder.
        assert!(plan_away(a, &[], &["/lib/a"], &[]).shelve.is_empty());
    }

    /// #373: only a file the scan really looked for is gone.
    #[test]
    fn files_out_of_reach_are_shelved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("drive");
        let kept = root.join("Mystery").join("Something - 01.mkv");
        let deleted = root.join("Other").join("Else - 01.mkv");
        write(&kept);
        write(&deleted);
        let store = seiton_store::Store::open_in_memory().unwrap();
        let container = MediaContainer::new([MatchMedia {
            id: AnimeId(99),
            romaji: "Unrelated".into(),
            ..Default::default()
        }]);
        let scan = || {
            let rules = CompiledRules::default();
            let opts = ScanOptions {
                min_file_size: 1,
                ..Default::default()
            };
            let prep = prepare_scan(
                store.local_files().unwrap(),
                std::slice::from_ref(&root),
                &opts,
                &container,
                &rules,
                false,
                &mut |_| {},
            );
            let out = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
            store.local_files_apply(&out.put, &out.remove).unwrap();
            out
        };
        let row = |p: &Path| store.local_file_get(&p.to_string_lossy()).unwrap();
        scan();
        store
            .local_file_set_match(&kept.to_string_lossy(), Some(AnimeId(99)), Some(7))
            .unwrap();

        // The drive is unmounted and leaves an empty mount point.
        let away = dir.path().join("away");
        std::fs::rename(&root, &away).unwrap();
        std::fs::create_dir(&root).unwrap();
        let out = scan();
        assert_eq!((out.summary.shelved, out.summary.removed), (2, 0));
        assert!(out.scanned_roots.is_empty(), "its folders are kept too");
        assert!(out.index.available(AnimeId(99)).is_empty());
        assert!(row(&kept).unwrap().shelved);
        // A download lands in the mount point: the match made by hand is still kept.
        let new = root.join("New").join("New - 01.mkv");
        write(&new);
        // Not the size of the others, or it would pass for one of them that was moved.
        std::fs::write(&new, b"123456789").unwrap();
        for _ in 0..2 {
            assert_eq!(scan().summary.shelved, 1);
            assert!(row(&kept).unwrap().shelved && !row(&new).unwrap().shelved);
        }
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::rename(&away, &root).unwrap();
        assert_eq!(scan().index.known(&kept), episode(99, 7));

        // A folder with something left in it was really cleaned up.
        std::fs::remove_file(&deleted).unwrap();
        let out = scan();
        assert_eq!((out.summary.shelved, out.summary.removed), (0, 1));
        assert!(row(&deleted).is_none());

        // A link to a folder that is not there now: a read error.
        #[cfg(unix)]
        {
            let folder = kept.parent().unwrap();
            let target = dir.path().join("target");
            std::fs::rename(folder, &target).unwrap();
            std::os::unix::fs::symlink(&target, folder).unwrap();
            assert_eq!(scan().index.known(&kept), episode(99, 7));
            std::fs::rename(&target, dir.path().join("gone")).unwrap();
            let out = scan();
            assert_eq!((out.summary.shelved, out.summary.removed), (1, 0));
            std::fs::rename(dir.path().join("gone"), &target).unwrap();
            assert_eq!(scan().index.known(&kept), episode(99, 7));

            // The error for a linked folder without read permission does not say where it was.
            // Only what is in there is kept. (Root reads everything.)
            use std::os::unix::fs::PermissionsExt;
            let mode = |m| {
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(m)).unwrap();
            };
            write(&deleted);
            scan();
            std::fs::remove_file(&deleted).unwrap();
            mode(0o000);
            if std::fs::read_dir(&target).is_err() {
                let out = scan();
                assert_eq!((out.summary.shelved, out.summary.removed), (1, 1));
            }
            mode(0o755);
            assert_eq!(scan().index.known(&kept), episode(99, 7));
        }
    }

    /// #241: a match made by hand survives incremental and full scans, a restart and a rename;
    /// Unmatch hands the file back to the matcher.
    #[test]
    fn manual_match_survives_scans_until_unmatched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        // Joined per part: the store looks paths up as text, and the scan writes `\` on Windows.
        let frieren = root
            .join("Sousou no Frieren")
            .join("[SubsPlease] Sousou no Frieren - 03.mkv");
        let unknown = root.join("Other").join("Completely Unknown - 01.mkv");
        write(&frieren);
        write(&unknown);
        let media = |id: u32, romaji: &str, episodes: u32| MatchMedia {
            id: AnimeId(id),
            romaji: romaji.into(),
            episodes: Some(episodes),
            format: Some(MediaFormat::Tv),
            ..Default::default()
        };
        let container = MediaContainer::new([
            media(154587, "Sousou no Frieren", 28),
            media(99, "Something Else", 12),
        ]);
        let rules = CompiledRules::default();
        let opts = ScanOptions {
            min_file_size: 1,
            ..Default::default()
        };
        let folders = vec![root.clone()];
        let store = seiton_store::Store::open_in_memory().unwrap();
        let scan = |force: bool| {
            let prep = prepare_scan(
                store.local_files().unwrap(),
                &folders,
                &opts,
                &container,
                &rules,
                force,
                &mut |_| {},
            );
            let out = finish_scan(prep, &container, &NoEpisodeData, &rules, Vec::new());
            store.local_files_apply(&out.put, &out.remove).unwrap();
            out.index
        };
        let text = |p: &Path| p.to_string_lossy().into_owned();

        let idx = scan(false);
        assert_eq!(idx.available(AnimeId(154587)), [3]);
        assert_eq!(idx.unmatched(), std::slice::from_ref(&unknown));

        // An unrecognized file, and one the matcher placed elsewhere.
        for (p, episode) in [(&unknown, 7), (&frieren, 2)] {
            assert!(
                store
                    .local_file_set_match(&text(p), Some(AnimeId(99)), Some(episode))
                    .unwrap()
            );
        }
        for force in [false, true] {
            let idx = scan(force);
            assert_eq!(idx.available(AnimeId(99)), [2, 7], "full scan: {force}");
            assert!(idx.available(AnimeId(154587)).is_empty());
            assert!(idx.unmatched().is_empty());
        }
        let restarted = LibraryIndex::from_rows(store.local_files().unwrap(), Vec::new());
        assert_eq!(
            restarted.find_episode(AnimeId(99), 7),
            Some(unknown.as_path())
        );
        assert_eq!(restarted.known(&frieren), episode(99, 2));

        // Renaming the folder, then the file, as the Library page does.
        let folder = root.join("Renamed");
        std::fs::rename(root.join("Other"), &folder).unwrap();
        store
            .local_file_rename(&text(&root.join("Other")), &text(&folder))
            .unwrap();
        let renamed = folder.join("Sousou no Frieren - 05.mkv");
        std::fs::rename(folder.join("Completely Unknown - 01.mkv"), &renamed).unwrap();
        store
            .local_file_rename(
                &text(&folder.join("Completely Unknown - 01.mkv")),
                &text(&renamed),
            )
            .unwrap();
        assert_eq!(scan(true).known(&renamed), episode(99, 7));

        // Renamed and moved outside Seiton: the size and mtime still tell which file it is.
        // Every test file has the same size, so give this one its own mtime first.
        let file = std::fs::File::options().write(true).open(&renamed).unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        file.set_modified(then).unwrap();
        drop(file);
        scan(false);
        let moved = root.join("Sousou no Frieren - 06.mkv");
        std::fs::rename(&renamed, &moved).unwrap();
        for force in [false, true] {
            assert_eq!(scan(force).known(&moved), episode(99, 7));
        }
        assert!(store.local_file_get(&text(&renamed)).unwrap().is_none());
        std::fs::rename(&moved, &renamed).unwrap();
        scan(false);

        for p in [&frieren, &renamed] {
            store
                .local_file_action(&text(p), seiton_store::FileAction::Unmatch)
                .unwrap();
        }
        let idx = scan(false);
        assert_eq!(idx.available(AnimeId(154587)), [3, 5]);
        assert!(idx.available(AnimeId(99)).is_empty());
    }
}
