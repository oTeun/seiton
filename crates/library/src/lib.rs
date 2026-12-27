//! seiton-library: library folders, file discovery, the in-memory episode index and play next
//! (LIBR-01..04, MATCH-12 fallback).
//!
//! Discovery walks the folders (`walkdir`, symlink loops broken, hidden files, `._*` forks and
//! small files skipped). Indexing runs `seiton-matching` on every file against the list's
//! candidate media and hydrates episode numbers with [`StoreEpisodeData`] (AniZip mappings and
//! prequel/sequel trees from the store's caches). The caller fetches what
//! [`missing_data`] reports before indexing when online; offline, indexing uses whatever is
//! cached.
//!
//! LATER features (LIBR-05..08/10, MATCH-16..18): the index persists in the store's
//! `local_file` table and scans are incremental ([`scan`]); user matching/episode rules
//! ([`rules`]); folder watching ([`watch`]); play last/random/rewatch choices ([`pick`]); list
//! decorations ([`availability`]); file operations for the Library page ([`files`]).

pub mod availability;
pub mod direct;
pub mod files;
pub mod pick;
pub mod rules;
pub mod scan;
pub mod watch;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use seiton_core::{Anime, AnimeId, ListEntry};
use seiton_mapping::AnimeMapping;
use seiton_matching::{
    EpisodeData, EpisodeMapping, FileKind, FirstEpisode, Hydrator, LocalFile, Matcher,
    MediaContainer, TreeMedia, is_video_file, needs_episode_data, walk_media_tree,
};
use seiton_store::{LocalDirRow, LocalFileRow, Store};

/// Taiga's scan threshold: files under 10 MiB are samples/extras.
pub const DEFAULT_MIN_FILE_SIZE: u64 = 10 * 1024 * 1024;

/// Discovery options.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub min_file_size: u64,
    /// Files still being downloaded (#361). One that is in the library already stays there.
    pub unfinished: Vec<String>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            min_file_size: DEFAULT_MIN_FILE_SIZE,
            unfinished: Vec::new(),
        }
    }
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Every video file under the folders (LIBR-02). Missing folders (unmounted drives) are
/// skipped silently; results are sorted for stable output.
pub fn discover<P: AsRef<Path>>(folders: &[P], opts: &ScanOptions) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in folders {
        let root = root.as_ref();
        if !root.is_dir() {
            continue;
        }
        // walkdir reports symlink loops as errors (skipped by `flatten`) when following links.
        let walker = walkdir::WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0 || !is_hidden(&name)
            });
        for entry in walker.flatten() {
            if entry.file_type().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy();
            if name.starts_with("._") || !is_video_file(&name) {
                continue;
            }
            if entry.metadata().map_or(0, |m| m.len()) < opts.min_file_size {
                continue;
            }
            out.push(entry.into_path());
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether `path` is inside one of the folders (case-insensitive, component boundary).
pub fn is_inside_library<P: AsRef<Path>>(path: &Path, folders: &[P]) -> bool {
    let p = seiton_matching::normalize_path(&path.to_string_lossy());
    folders.iter().any(|f| {
        let f = seiton_matching::normalize_path(&f.as_ref().to_string_lossy());
        let f = f.trim_end_matches('/');
        !f.is_empty() && p.starts_with(f) && p[f.len()..].starts_with('/')
    })
}

// ---- episode data from the store ---------------------------------------------------------

/// Convert a cached AniZip document to the hydrator's input.
pub fn episode_mapping(m: &AnimeMapping) -> EpisodeMapping {
    EpisodeMapping {
        main_episode_count: m.main_episode_count(),
        first_episode: m.episode(1).map(|e| FirstEpisode {
            episode_number: e.episode_number,
            absolute_episode_number: e.absolute_episode_number,
            air_date: e.air_date.clone(),
        }),
        specials: m
            .episodes
            .keys()
            .filter_map(|k| k.strip_prefix('S')?.parse().ok())
            .collect(),
    }
}

/// [`EpisodeData`] over a snapshot of the store's anime cache and mapping cache.
pub struct StoreEpisodeData {
    anime: HashMap<AnimeId, Anime>,
    mappings: HashMap<AnimeId, EpisodeMapping>,
}

impl StoreEpisodeData {
    pub fn load(store: &Store) -> Self {
        let anime: HashMap<AnimeId, Anime> = store
            .all_anime()
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.id, a))
            .collect();
        let mut mappings = HashMap::new();
        for id in anime.keys() {
            if let Ok(Some(c)) = store.mapping_get(*id)
                && let Ok(m) = serde_json::from_value::<AnimeMapping>(c.data)
                && !m.is_empty()
            {
                mappings.insert(*id, episode_mapping(&m));
            }
        }
        StoreEpisodeData { anime, mappings }
    }

    pub fn anime(&self, id: AnimeId) -> Option<&Anime> {
        self.anime.get(&id)
    }
}

impl EpisodeData for StoreEpisodeData {
    fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
        self.mappings.get(&id).cloned()
    }

    fn media_tree(&self, id: AnimeId) -> Option<Vec<TreeMedia>> {
        let root = self.anime.get(&id)?;
        Some(walk_media_tree(root, |i| self.anime.get(&i)).nodes)
    }
}

/// What to fetch before indexing: mappings of media whose files use absolute numbering, and
/// prequel/sequel nodes missing from the cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissingData {
    pub mappings: Vec<AnimeId>,
    pub anime: Vec<AnimeId>,
}

pub fn missing_data(
    files: &[LocalFile],
    container: &MediaContainer,
    data: &StoreEpisodeData,
) -> MissingData {
    let mut need: HashSet<AnimeId> = HashSet::new();
    for f in files {
        if let Some(id) = f.media_id
            && let Some(m) = container.get(id)
            && needs_episode_data(f, m)
        {
            need.insert(id);
        }
    }
    let mut out = MissingData::default();
    let mut seen = HashSet::new();
    for id in need {
        if let Some(root) = data.anime(id) {
            let walk = walk_media_tree(root, |i| data.anime(i));
            out.anime.extend(walk.missing);
            for n in walk.nodes {
                if seen.insert(n.id) && data.mapping(n.id).is_none() {
                    out.mappings.push(n.id);
                }
            }
        } else {
            out.anime.push(id);
        }
    }
    out.mappings.sort();
    out.anime.sort();
    out.anime.dedup();
    out
}

// ---- index ----------------------------------------------------------------------------------

/// One recognized file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedFile {
    pub path: PathBuf,
    pub anime_id: AnimeId,
    /// The last episode in the file.
    pub episode: i32,
    /// The first one: lower than `episode` for a double episode.
    pub first: i32,
    pub kind: FileKind,
    /// Bytes the last scan saw (0 = unknown).
    pub size: u64,
}

impl IndexedFile {
    /// The main episodes in the file.
    fn episodes(&self) -> std::ops::RangeInclusive<u32> {
        let main = self.kind == FileKind::Main && self.episode >= 0;
        match (main, u32::try_from(self.first)) {
            (true, Ok(first)) => first..=self.episode as u32,
            _ => std::ops::RangeInclusive::new(1, 0),
        }
    }
}

/// What the index knows about one library folder (the cards of the Library page).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderStats {
    /// Recognized and unrecognized episode files.
    pub files: usize,
    pub anime: usize,
    pub unmatched: usize,
    /// Files kept while the folder's drive is not connected.
    pub kept: usize,
}

/// The items of `sorted` (by path) below `folder`. Paths compare component by component, so
/// they stand next to each other and two binary searches find them.
fn below<'a, T>(sorted: &'a [T], folder: &Path, path: impl Fn(&T) -> &Path) -> &'a [T] {
    let rest = &sorted[sorted.partition_point(|t| path(t) < folder)..];
    &rest[..rest.partition_point(|t| path(t).starts_with(folder))]
}

/// What the library says about a file (see [`LibraryIndex::known`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// Not in the library, or not recognized there.
    No,
    /// The user hid it from the library.
    Ignored,
    /// Episodes `first..=episode` of an anime (the numbers count for main episodes only).
    File {
        anime_id: AnimeId,
        first: u32,
        episode: u32,
        kind: FileKind,
    },
}

/// Recognized files of the library, by anime.
#[derive(Clone, Debug, Default)]
pub struct LibraryIndex {
    files: Vec<IndexedFile>,
    unmatched: Vec<PathBuf>,
    /// Sorted main episode numbers per anime (LIBR-05 availability).
    episodes: HashMap<AnimeId, Vec<u32>>,
    /// Every stored row, ignored and shelved ones included (Library page).
    rows: Vec<LocalFileRow>,
    /// Position in `rows` by normalized path, so `row()` does not scan and normalize every
    /// stored row on each lookup (#257: the Files view asks once per visible row).
    row_at: HashMap<String, usize>,
    /// Folders identified as an anime (LIBR-10).
    dirs: Vec<LocalDirRow>,
    /// When each main episode's newest file was last modified (Unix seconds): what "New"
    /// on a card means (UX.md D3).
    arrived: HashMap<(AnimeId, u32), i64>,
    /// Main episodes on a disconnected drive.
    away: Vec<(AnimeId, u32)>,
}

fn kind_from_str(s: &str) -> Option<FileKind> {
    match s {
        "main" => Some(FileKind::Main),
        "special" => Some(FileKind::Special),
        "nc" => Some(FileKind::Nc),
        _ => None,
    }
}

/// Parse and match `paths` (first phase of indexing; see [`missing_data`] and
/// [`LibraryIndex::hydrate`]).
pub fn prepare<P: AsRef<Path>>(
    paths: &[PathBuf],
    folders: &[P],
    container: &MediaContainer,
) -> Vec<LocalFile> {
    let roots: Vec<String> = folders
        .iter()
        .map(|f| f.as_ref().to_string_lossy().into_owned())
        .collect();
    let mut files: Vec<LocalFile> = paths
        .iter()
        .map(|p| LocalFile::new(&p.to_string_lossy(), &roots))
        .collect();
    Matcher::new(container).match_files(&mut files);
    files
}

impl LibraryIndex {
    /// Parse, match and hydrate `paths` in one go.
    pub fn build<P: AsRef<Path>>(
        paths: &[PathBuf],
        folders: &[P],
        container: &MediaContainer,
        data: &dyn EpisodeData,
    ) -> Self {
        Self::hydrate(prepare(paths, folders, container), container, data)
    }

    /// Assign episodes to matched files (second phase).
    pub fn hydrate(
        mut files: Vec<LocalFile>,
        container: &MediaContainer,
        data: &dyn EpisodeData,
    ) -> Self {
        Hydrator::new(container, data).hydrate(&mut files);
        let mut idx = LibraryIndex::default();
        for f in files {
            let path = PathBuf::from(&f.path);
            match (f.media_id, f.metadata.kind) {
                (Some(id), Some(kind)) => idx.files.push(IndexedFile {
                    path,
                    anime_id: id,
                    episode: f.metadata.episode,
                    first: f.metadata.first_episode,
                    kind,
                    size: 0,
                }),
                _ => idx.unmatched.push(path),
            }
        }
        idx.finish();
        idx
    }

    /// The index stored in the database (LIBR-05): loaded at startup so play next works
    /// before any scan. Ignored and shelved files are not playable.
    pub fn from_rows(rows: Vec<LocalFileRow>, dirs: Vec<LocalDirRow>) -> Self {
        let mut idx = LibraryIndex::default();
        for r in &rows {
            if r.shelved
                && !r.ignored
                && kind_from_str(&r.kind) == Some(FileKind::Main)
                && let (Some(id), Some(ep)) = (r.media_id, r.episode)
            {
                // A double episode ("01-02") is both.
                let first = r.first_episode.unwrap_or(ep).min(ep);
                idx.away.extend((first..=ep).map(|n| (id, n)));
            }
            if r.ignored || r.shelved {
                continue;
            }
            match (r.media_id, kind_from_str(&r.kind)) {
                (Some(id), Some(kind)) => {
                    let file = IndexedFile {
                        path: PathBuf::from(&r.path),
                        anime_id: id,
                        episode: r.episode.map_or(-1, |e| e as i32),
                        first: r.first_episode.or(r.episode).map_or(-1, |e| e as i32),
                        kind,
                        size: r.size,
                    };
                    for ep in file.episodes() {
                        let at = idx.arrived.entry((id, ep)).or_insert(r.mtime);
                        *at = (*at).max(r.mtime);
                    }
                    idx.files.push(file);
                }
                _ => idx.unmatched.push(PathBuf::from(&r.path)),
            }
        }
        for (i, r) in rows.iter().enumerate() {
            // The first row wins when two paths normalize alike, as the linear search did.
            idx.row_at
                .entry(seiton_matching::normalize_path(&r.path))
                .or_insert(i);
        }
        idx.rows = rows;
        idx.dirs = dirs;
        idx.finish();
        idx
    }

    fn finish(&mut self) {
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        self.unmatched.sort();
        self.episodes.clear();
        for f in &self.files {
            if !f.episodes().is_empty() {
                self.episodes
                    .entry(f.anime_id)
                    .or_default()
                    .extend(f.episodes());
            }
        }
        for v in self.episodes.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
    }

    pub fn files(&self) -> &[IndexedFile] {
        &self.files
    }

    /// Every stored row (including ignored and shelved files).
    pub fn rows(&self) -> &[LocalFileRow] {
        &self.rows
    }

    /// The stored row of `path`, if indexed.
    pub fn row(&self, path: &Path) -> Option<&LocalFileRow> {
        let key = seiton_matching::normalize_path(&path.to_string_lossy());
        self.row_at.get(&key).map(|&i| &self.rows[i])
    }

    /// What the library says `path` is, by a scan or by the user (MATCH-12, #430). Now Playing
    /// takes it over its own recognition.
    pub fn known(&self, path: &Path) -> Known {
        let Some(r) = self.row(path) else {
            return Known::No;
        };
        if r.ignored {
            return Known::Ignored;
        }
        match (r.media_id, kind_from_str(&r.kind)) {
            (Some(anime_id), Some(kind)) => Known::File {
                anime_id,
                first: r.first_episode.or(r.episode).unwrap_or(0),
                episode: r.episode.unwrap_or(0),
                kind,
            },
            _ => Known::No,
        }
    }

    pub fn dirs(&self) -> &[LocalDirRow] {
        &self.dirs
    }

    /// Main episode numbers available for `anime` without allocating.
    pub fn episodes(&self, anime: AnimeId) -> &[u32] {
        self.episodes.get(&anime).map_or(&[], Vec::as_slice)
    }

    /// Anime that have at least one episode file.
    pub fn anime_ids(&self) -> impl Iterator<Item = AnimeId> + '_ {
        self.episodes.keys().copied()
    }

    pub fn unmatched(&self) -> &[PathBuf] {
        &self.unmatched
    }

    /// The recognized files below `folder`.
    pub fn files_in(&self, folder: &Path) -> &[IndexedFile] {
        below(&self.files, folder, |f| &f.path)
    }

    /// The unrecognized files below `folder`.
    pub fn unmatched_in(&self, folder: &Path) -> &[PathBuf] {
        below(&self.unmatched, folder, PathBuf::as_path)
    }

    /// Anime with a recognized file of any kind, in `folder` or anywhere (sorted).
    pub fn anime_in(&self, folder: Option<&Path>) -> Vec<AnimeId> {
        let files = folder.map_or(self.files(), |f| self.files_in(f));
        let mut ids: Vec<AnimeId> = files.iter().map(|f| f.anime_id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Walks the stored rows: the Library page keeps the result per index (#258).
    pub fn folder_stats(&self, folder: &Path) -> FolderStats {
        let unmatched = self.unmatched_in(folder).len();
        FolderStats {
            files: self.files_in(folder).len() + unmatched,
            anime: self.anime_in(Some(folder)).len(),
            unmatched,
            kept: self
                .rows
                .iter()
                .filter(|r| r.shelved && !r.ignored && Path::new(&r.root) == folder)
                .count(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// When main episode `number` of `anime` arrived on disk (its file's mtime), if it is
    /// known. Only indexes loaded from stored rows know it.
    pub fn arrived_at(&self, anime: AnimeId, number: u32) -> Option<i64> {
        self.arrived.get(&(anime, number)).copied()
    }

    /// Main episode `number` of `anime` (LIBR-03 `findEpisode`). Episode 0 files count as
    /// episode 0. With several copies a file of its own wins from a double episode, then the
    /// largest file, then the first in path order.
    pub fn find_episode(&self, anime: AnimeId, number: u32) -> Option<&Path> {
        let more = |f: &IndexedFile| f.episode - f.first;
        self.files
            .iter()
            .filter(|f| f.anime_id == anime && f.episodes().contains(&number))
            .reduce(|best, f| {
                if (more(f), best.size) < (more(best), f.size) {
                    f
                } else {
                    best
                }
            })
            .map(|f| f.path.as_path())
    }

    /// Main episode numbers available for `anime` (sorted, deduplicated).
    pub fn available(&self, anime: AnimeId) -> Vec<u32> {
        self.episodes(anime).to_vec()
    }

    /// Main episodes the user has per anime, those on a disconnected drive too: what need not be
    /// downloaded (#432).
    pub fn owned(&self) -> HashMap<AnimeId, HashSet<u32>> {
        let here = self.episodes.iter();
        let here = here.flat_map(|(id, episodes)| episodes.iter().map(|n| (*id, *n)));
        let mut out: HashMap<AnimeId, HashSet<u32>> = HashMap::new();
        for (id, n) in here.chain(self.away.iter().copied()) {
            out.entry(id).or_default().insert(n);
        }
        out
    }

    /// Main episodes of `anime` on a disconnected drive (sorted).
    pub fn away(&self, anime: AnimeId) -> Vec<u32> {
        let away = self.away.iter().filter(|(id, _)| *id == anime);
        let mut v: Vec<u32> = away.map(|(_, n)| *n).collect();
        v.sort_unstable();
        v
    }

    /// Whether `anime` has a folder [`Self::folder_of`] can find, without touching the disk
    /// (context menus, #303).
    pub fn has_folder(&self, anime: AnimeId) -> bool {
        self.files.iter().any(|f| f.anime_id == anime)
            || self.dirs.iter().any(|d| d.media_id == anime)
    }

    /// Folder of `anime` from the index alone, without touching the disk (placeholders, #303).
    pub fn known_folder(&self, anime: AnimeId) -> Option<PathBuf> {
        self.files_folder(anime).or_else(|| {
            self.dirs
                .iter()
                .find(|d| d.media_id == anime)
                .map(|d| PathBuf::from(&d.path))
        })
    }

    /// Folder of `anime` (for "open folder", LIBR-03 findFolder): the folder its files are
    /// mostly in, else a folder identified by name (LIBR-10).
    pub fn folder_of(&self, anime: AnimeId) -> Option<PathBuf> {
        self.files_folder(anime).filter(|p| p.is_dir()).or_else(|| {
            self.dirs
                .iter()
                .filter(|d| d.media_id == anime)
                .map(|d| PathBuf::from(&d.path))
                .find(|p| p.is_dir())
        })
    }

    /// [`Self::folder_of`] for every anime at once, in one pass over the files.
    pub fn folders(&self) -> HashMap<AnimeId, PathBuf> {
        let mut counts: HashMap<(AnimeId, &Path), usize> = HashMap::new();
        for f in &self.files {
            if let Some(dir) = f.path.parent() {
                *counts.entry((f.anime_id, dir)).or_default() += 1;
            }
        }
        let mut best: HashMap<AnimeId, (&Path, usize)> = HashMap::new();
        for ((anime, dir), n) in counts {
            let e = best.entry(anime).or_insert((dir, n));
            if n > e.1 || (n == e.1 && dir < e.0) {
                *e = (dir, n);
            }
        }
        let mut out: HashMap<AnimeId, PathBuf> = best
            .into_iter()
            .map(|(anime, (dir, _))| (anime, dir.to_path_buf()))
            .collect();
        for d in &self.dirs {
            if let std::collections::hash_map::Entry::Vacant(e) = out.entry(d.media_id) {
                let p = PathBuf::from(&d.path);
                if p.is_dir() {
                    e.insert(p);
                }
            }
        }
        out
    }

    fn files_folder(&self, anime: AnimeId) -> Option<PathBuf> {
        let mut counts: HashMap<&Path, usize> = HashMap::new();
        for f in self.files.iter().filter(|f| f.anime_id == anime) {
            if let Some(dir) = f.path.parent() {
                *counts.entry(dir).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(p, _)| p.to_path_buf())
    }
}

/// Taiga `nextEpisodeNumber`: watched + 1, wrapping to 1 once past the episode count.
pub fn next_episode_number(entry: Option<&ListEntry>, total: Option<u32>) -> u32 {
    let next = entry.map_or(0, |e| e.progress) + 1;
    match total {
        Some(t) if t > 0 && next > t => 1,
        _ => next,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::MediaFormat;
    use seiton_matching::{MatchMedia, NoEpisodeData};

    fn write(path: &Path, size: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; size]).unwrap();
    }

    #[test]
    fn discovery_filters() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(&root.join("Show/Show - 01.mkv"), 2048);
        write(&root.join("Show/Show - 02.MP4"), 2048);
        write(&root.join("Show/._Show - 01.mkv"), 2048);
        write(&root.join("Show/notes.txt"), 2048);
        write(&root.join("Show/sample.mkv"), 10);
        write(&root.join(".hidden/Other - 01.mkv"), 2048);
        let found = discover(
            &[root.to_path_buf(), root.join("missing")],
            &ScanOptions {
                min_file_size: 1024,
                ..Default::default()
            },
        );
        let names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Show - 01.mkv", "Show - 02.MP4"]);
    }

    #[test]
    fn library_membership() {
        let roots = [PathBuf::from("E:/Anime")];
        assert!(is_inside_library(
            Path::new("e:\\anime\\Show\\a.mkv"),
            &roots
        ));
        assert!(!is_inside_library(Path::new("E:/Anime2/a.mkv"), &roots));
    }

    #[test]
    fn index_and_next_episode() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for n in [1, 2, 3] {
            write(
                &root.join(format!(
                    "Frieren/[SubsPlease] Sousou no Frieren - {n:02} (1080p).mkv"
                )),
                8,
            );
        }
        write(&root.join("Other/Completely Unknown Thing - 01.mkv"), 8);
        let files = discover(
            &[root],
            &ScanOptions {
                min_file_size: 1,
                ..Default::default()
            },
        );
        let container = MediaContainer::new([MatchMedia {
            id: AnimeId(154587),
            romaji: "Sousou no Frieren".into(),
            episodes: Some(28),
            format: Some(MediaFormat::Tv),
            ..Default::default()
        }]);
        let idx = LibraryIndex::build(&files, &[root], &container, &NoEpisodeData);
        assert_eq!(idx.available(AnimeId(154587)), [1, 2, 3]);
        assert_eq!(idx.unmatched().len(), 1);
        let p = idx.find_episode(AnimeId(154587), 2).unwrap();
        assert!(p.to_string_lossy().contains("- 02"));
        assert!(idx.find_episode(AnimeId(154587), 4).is_none());
        assert!(idx.folder_of(AnimeId(154587)).unwrap().ends_with("Frieren"));
        assert_eq!(
            idx.folders().get(&AnimeId(154587)),
            idx.folder_of(AnimeId(154587)).as_ref()
        );

        let mut e = ListEntry::new(AnimeId(1));
        assert_eq!(next_episode_number(None, Some(12)), 1);
        e.progress = 5;
        assert_eq!(next_episode_number(Some(&e), Some(12)), 6);
        e.progress = 12;
        assert_eq!(next_episode_number(Some(&e), Some(12)), 1);
        assert_eq!(next_episode_number(Some(&e), None), 13);
    }

    #[test]
    fn has_folder_from_files_or_a_named_folder() {
        let file = LocalFileRow {
            path: "A/Show - 01.mkv".into(),
            media_id: Some(AnimeId(1)),
            episode: Some(1),
            kind: "main".into(),
            ..Default::default()
        };
        let named = LocalDirRow {
            path: "A/Other".into(),
            media_id: AnimeId(2),
            root: "A".into(),
        };
        let idx = LibraryIndex::from_rows(vec![file], vec![named]);
        assert!(idx.has_folder(AnimeId(1)), "from its files");
        assert!(idx.has_folder(AnimeId(2)), "a named folder without files");
        assert!(!idx.has_folder(AnimeId(3)));
        assert_eq!(idx.known_folder(AnimeId(1)), Some(PathBuf::from("A")));
        assert_eq!(idx.known_folder(AnimeId(2)), Some(PathBuf::from("A/Other")));
        assert_eq!(idx.known_folder(AnimeId(3)), None);
    }

    #[test]
    fn folder_of_skips_deleted_file_folders_while_folders_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("Gone");
        let named = dir.path().join("Named");
        std::fs::create_dir_all(&named).unwrap();
        let file = LocalFileRow {
            path: gone.join("Show - 01.mkv").to_string_lossy().into_owned(),
            media_id: Some(AnimeId(1)),
            episode: Some(1),
            kind: "main".into(),
            ..Default::default()
        };
        let named_row = LocalDirRow {
            path: named.to_string_lossy().into_owned(),
            media_id: AnimeId(1),
            root: dir.path().to_string_lossy().into_owned(),
        };
        let idx = LibraryIndex::from_rows(vec![file], vec![named_row]);
        // Open folder skips folders that are not on disk; `folders()` keeps them so
        // `download_path` can still see a disconnected library drive and wait for it.
        assert_eq!(idx.folder_of(AnimeId(1)), Some(named));
        assert_eq!(idx.folders().get(&AnimeId(1)), Some(&gone));
        assert_eq!(idx.known_folder(AnimeId(1)), Some(gone));
    }

    #[test]
    fn largest_copy_of_an_episode_wins() {
        let row = |path: &str, episode: u32, size: u64| LocalFileRow {
            path: path.into(),
            media_id: Some(AnimeId(1)),
            episode: Some(episode),
            kind: "main".into(),
            size,
            ..Default::default()
        };
        let idx = LibraryIndex::from_rows(
            vec![
                row("A/[Erai-raws] Show - 01.mkv", 1, 300),
                row("A/[SubsPlease] Show - 01.mkv", 1, 900),
                row("B/[Other] Show - 01.mkv", 1, 900),
                row("A/[Erai-raws] Show - 02.mkv", 2, 0),
                row("A/[SubsPlease] Show - 02.mkv", 2, 0),
            ],
            vec![],
        );
        let path = |n| idx.find_episode(AnimeId(1), n).unwrap().to_string_lossy();
        // Largest first; equal sizes (or unknown ones) keep path order.
        assert_eq!(path(1), "A/[SubsPlease] Show - 01.mkv");
        assert_eq!(path(2), "A/[Erai-raws] Show - 02.mkv");
    }

    // #257: `row()` finds a stored row by path, whatever the case or separator, without
    // scanning the rows.
    #[test]
    fn row_lookup_ignores_case_and_separators() {
        let row = |path: &str, size: u64| LocalFileRow {
            path: path.into(),
            size,
            ..Default::default()
        };
        let idx = LibraryIndex::from_rows(
            vec![
                row("E:/Anime/Show/Show - 01.mkv", 1),
                row("E:/Anime/Show/Show - 02.mkv", 2),
                // Normalizes like the first row: the first one stays the answer.
                row("e:\\anime\\show\\show - 01.MKV", 3),
                // Ignored and shelved rows are stored rows too.
                LocalFileRow {
                    ignored: true,
                    ..row("E:/Anime/Show/NCOP.mkv", 4)
                },
            ],
            vec![],
        );
        let size = |p: &str| idx.row(Path::new(p)).map(|r| r.size);
        assert_eq!(size("E:/Anime/Show/Show - 01.mkv"), Some(1));
        assert_eq!(size("e:\\ANIME\\Show\\Show - 02.mkv"), Some(2));
        assert_eq!(size("E:/Anime/Show/NCOP.mkv"), Some(4));
        assert_eq!(size("E:/Anime/Show/Show - 03.mkv"), None);
        assert_eq!(idx.rows().len(), 4);
    }

    /// #432: an episode on a disconnected drive is not there to play, and not missing either.
    #[test]
    fn episodes_on_a_disconnected_drive_are_owned() {
        let row = |n: u32, kind: &str| LocalFileRow {
            path: format!("E:/Anime/Show - {n:02}.mkv"),
            media_id: Some(AnimeId(1)),
            episode: Some(n),
            kind: kind.into(),
            ..Default::default()
        };
        let shelved = |r| LocalFileRow { shelved: true, ..r };
        let ignored = LocalFileRow {
            ignored: true,
            ..shelved(row(4, "main"))
        };
        let rows = vec![
            row(1, "main"),
            shelved(row(3, "main")),
            shelved(row(2, "main")),
            shelved(row(5, "special")),
            shelved(LocalFileRow {
                first_episode: Some(6),
                ..row(7, "main")
            }),
            ignored,
        ];
        let idx = LibraryIndex::from_rows(rows, vec![]);
        assert_eq!(idx.available(AnimeId(1)), [1]);
        assert_eq!(idx.away(AnimeId(1)), [2, 3, 6, 7]);
        assert_eq!(idx.owned()[&AnimeId(1)], HashSet::from([1, 2, 3, 6, 7]));
    }

    // #258: the files of a folder are a slice of the path-sorted lists. Names that share the
    // folder's prefix ("Anime 2", "Anime-old") sort around it and are not in it.
    #[test]
    fn folder_stats_count_only_that_folder() {
        let row = |root: &str, path: &str, id: Option<u32>| LocalFileRow {
            root: root.into(),
            path: format!("{root}/{path}"),
            media_id: id.map(AnimeId),
            episode: Some(1),
            kind: if id.is_some() { "main" } else { "" }.into(),
            ..Default::default()
        };
        let idx = LibraryIndex::from_rows(
            vec![
                row("/m/Anime 2", "A - 01.mkv", Some(1)),
                row("/m/Anime", "Z/Z - 01.mkv", Some(3)),
                row("/m/Anime", "A/A - 01.mkv", Some(1)),
                row("/m/Anime", "A/A - 01v2.mkv", Some(1)),
                row("/m/Anime", "what.mkv", None),
                row("/m/Anime-old", "B - 01.mkv", Some(2)),
                row("/m/Anime-old", "huh.mkv", None),
                LocalFileRow {
                    shelved: true,
                    ..row("/m/Drive", "C - 01.mkv", Some(4))
                },
                LocalFileRow {
                    shelved: true,
                    ignored: true,
                    ..row("/m/Drive", "C - 02.mkv", Some(4))
                },
            ],
            vec![],
        );
        let stats = |files, anime, unmatched, kept| FolderStats {
            files,
            anime,
            unmatched,
            kept,
        };
        let of = |f: &str| idx.folder_stats(Path::new(f));
        assert_eq!(of("/m/Anime"), stats(4, 2, 1, 0));
        assert_eq!(of("/m/Anime 2"), stats(1, 1, 0, 0));
        assert_eq!(of("/m/Anime-old"), stats(2, 1, 1, 0));
        assert_eq!(of("/m/Drive"), stats(0, 0, 0, 1));
        assert_eq!(of("/m/Missing"), FolderStats::default());
        assert_eq!(
            idx.anime_in(Some(Path::new("/m/Anime"))),
            [AnimeId(1), AnimeId(3)]
        );
        assert_eq!(idx.anime_in(None), [AnimeId(1), AnimeId(2), AnimeId(3)]);
        assert_eq!(
            idx.unmatched_in(Path::new("/m/Anime")),
            [PathBuf::from("/m/Anime/what.mkv")]
        );
    }

    /// #430: a double episode is on disk as both episodes; a file of its own is played first.
    #[test]
    fn a_double_episode_has_both_episodes() {
        let row = |path: &str, first: Option<u32>, episode: u32, size: u64| LocalFileRow {
            path: path.into(),
            media_id: Some(AnimeId(1)),
            first_episode: first,
            episode: Some(episode),
            kind: "main".into(),
            mtime: i64::from(episode),
            size,
            ..Default::default()
        };
        let idx = LibraryIndex::from_rows(
            vec![
                row("Show - 01-02.mkv", Some(1), 2, 900),
                row("Show - 02.mkv", None, 2, 400),
                row("Show - 03.mkv", None, 3, 400),
            ],
            vec![],
        );
        assert_eq!(idx.episodes(AnimeId(1)), [1, 2, 3]);
        let path = |n| idx.find_episode(AnimeId(1), n).map(Path::to_path_buf);
        assert_eq!(path(1), Some("Show - 01-02.mkv".into()));
        assert_eq!(path(2), Some("Show - 02.mkv".into()));
        assert_eq!(path(4), None);
        assert_eq!(idx.arrived_at(AnimeId(1), 1), Some(2));
    }

    /// #430: what a scan found counts as much as what the user locked.
    #[test]
    fn the_library_knows_its_files() {
        let row = |path: &str| LocalFileRow {
            path: path.into(),
            media_id: Some(AnimeId(7)),
            episode: Some(3),
            kind: "main".into(),
            locked: true,
            ..Default::default()
        };
        let idx = LibraryIndex::from_rows(
            vec![
                row("E:/A/manual.mkv"),
                LocalFileRow {
                    locked: false,
                    ..row("E:/A/auto.mkv")
                },
                LocalFileRow {
                    ignored: true,
                    ..row("E:/A/ignored.mkv")
                },
                LocalFileRow {
                    kind: "nc".into(),
                    ..row("E:/A/op.mkv")
                },
                LocalFileRow {
                    media_id: None,
                    kind: String::new(),
                    locked: false,
                    ..row("E:/A/unknown.mkv")
                },
            ],
            vec![],
        );
        let known = |p: &str| idx.known(Path::new(p));
        let file = |kind| Known::File {
            anime_id: AnimeId(7),
            first: 3,
            episode: 3,
            kind,
        };
        assert_eq!(known("e:\\a\\MANUAL.mkv"), file(FileKind::Main));
        assert_eq!(known("E:/A/auto.mkv"), file(FileKind::Main));
        assert_eq!(known("E:/A/op.mkv"), file(FileKind::Nc));
        assert_eq!(known("E:/A/ignored.mkv"), Known::Ignored);
        assert_eq!(known("E:/A/unknown.mkv"), Known::No);
        assert_eq!(known("E:/A/missing.mkv"), Known::No);
    }

    #[test]
    fn mapping_conversion() {
        let m = AnimeMapping::from_json(
            r#"{"episodeCount":12,"episodes":{"1":{"episodeNumber":12,"absoluteEpisodeNumber":12,"airdate":"2021-10-03"},"S1":{},"S3":{}}}"#,
        )
        .unwrap();
        let e = episode_mapping(&m);
        assert_eq!(e.main_episode_count, 12);
        assert_eq!(e.first_episode.unwrap().episode_number, 12);
        let mut s = e.specials.clone();
        s.sort();
        assert_eq!(s, [1, 3]);
    }
}
