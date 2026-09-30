//! seiton-library: library folders, file discovery, the in-memory episode index and play next
//! (LIBR-01..04, MATCH-12 fallback).
//!
//! Discovery walks the folders (`walkdir`, symlink loops broken, hidden files, `._*` forks and
//! small files skipped). Indexing runs `seiton-matching` on every file against the list's
//! candidate media and hydrates episode numbers with [`StoreEpisodeData`] (AniZip mappings and
//! prequel/sequel trees from the store's caches). The caller fetches what
//! [`missing_data`] reports before indexing when online; offline, indexing uses whatever is
//! cached.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use seiton_core::{Anime, AnimeId, ListEntry};
use seiton_mapping::AnimeMapping;
use seiton_matching::{
    EpisodeData, EpisodeMapping, FileKind, FirstEpisode, Hydrator, LocalFile, Matcher,
    MediaContainer, TreeMedia, is_video_file, needs_episode_data, walk_media_tree,
};
use seiton_store::Store;

/// Taiga's scan threshold: files under 10 MiB are samples/extras.
pub const DEFAULT_MIN_FILE_SIZE: u64 = 10 * 1024 * 1024;

/// Discovery options.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub min_file_size: u64,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            min_file_size: DEFAULT_MIN_FILE_SIZE,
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
    pub episode: i32,
    pub kind: FileKind,
}

/// Recognized files of the library, by anime.
#[derive(Clone, Debug, Default)]
pub struct LibraryIndex {
    files: Vec<IndexedFile>,
    unmatched: Vec<PathBuf>,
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
                    kind,
                }),
                _ => idx.unmatched.push(path),
            }
        }
        idx
    }

    pub fn files(&self) -> &[IndexedFile] {
        &self.files
    }

    pub fn unmatched(&self) -> &[PathBuf] {
        &self.unmatched
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Main episode `number` of `anime` (LIBR-03 `findEpisode`). Episode 0 files count as
    /// episode 0; the first match in path order wins.
    pub fn find_episode(&self, anime: AnimeId, number: u32) -> Option<&Path> {
        self.files
            .iter()
            .find(|f| f.anime_id == anime && f.kind == FileKind::Main && f.episode == number as i32)
            .map(|f| f.path.as_path())
    }

    /// Main episode numbers available for `anime` (sorted, deduplicated).
    pub fn available(&self, anime: AnimeId) -> Vec<u32> {
        let mut v: Vec<u32> = self
            .files
            .iter()
            .filter(|f| f.anime_id == anime && f.kind == FileKind::Main && f.episode >= 0)
            .map(|f| f.episode as u32)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Folder most of `anime`'s files are in (for "open folder", LIBR-03 findFolder).
    pub fn folder_of(&self, anime: AnimeId) -> Option<PathBuf> {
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
        let files = discover(&[root], &ScanOptions { min_file_size: 1 });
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

        let mut e = ListEntry::new(AnimeId(1));
        assert_eq!(next_episode_number(None, Some(12)), 1);
        e.progress = 5;
        assert_eq!(next_episode_number(Some(&e), Some(12)), 6);
        e.progress = 12;
        assert_eq!(next_episode_number(Some(&e), Some(12)), 1);
        assert_eq!(next_episode_number(Some(&e), None), 13);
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
