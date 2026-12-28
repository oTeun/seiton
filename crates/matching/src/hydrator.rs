// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Episode assignment for matched files (MATCH-10; port of `scanner/hydrator.go`).
//!
//! Seanime fetches metadata and media trees from inside the hydrator. Here the data comes from
//! an [`EpisodeData`] implementation, which the library layer backs with the offline caches
//! (and fetches into before hydrating; see [`needs_episode_data`]).

use crate::comparison::extract_nc_type;
use crate::local_file::{FileKind, LocalFile};
use crate::matcher::MediaContainer;
use crate::media::MatchMedia;
use crate::tree::{EpisodeMapping, MediaTreeAnalysis, TreeMedia};
use seiton_core::AnimeId;
use std::collections::HashMap;

/// Mapping and tree data, looked up synchronously (typically from SQLite caches).
pub trait EpisodeData {
    /// Episode mapping of a media (AniZip), if known.
    fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping>;
    /// Prequel/sequel tree containing `id` (see [`crate::walk_media_tree`]), if known.
    fn media_tree(&self, id: AnimeId) -> Option<Vec<TreeMedia>>;
}

/// No mapping data at all: absolute numbers fall back to specials.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoEpisodeData;

impl EpisodeData for NoEpisodeData {
    fn mapping(&self, _: AnimeId) -> Option<EpisodeMapping> {
        None
    }
    fn media_tree(&self, _: AnimeId) -> Option<Vec<TreeMedia>> {
        None
    }
}

/// How a file was hydrated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hydration {
    /// Not matched, or its media is not in the container: left untouched.
    Skipped,
    Nc,
    Special,
    Main,
    /// Episode 0 (stored as 0, AniDB "S1").
    EpisodeZero,
    /// Absolute number converted to a season-relative one; the file may have moved to
    /// another media of the franchise (`media_id` updated).
    Normalized,
    /// Absolute number that could not be converted: marked special `S{n - count}`.
    NormalizationFailed,
}

/// True when hydrating this matched file would consult mapping/tree data (its episode exceeds
/// the media's current episode count). Lets the caller prefetch AniZip data and relation
/// trees only where needed.
pub fn needs_episode_data(lf: &LocalFile, media: &MatchMedia) -> bool {
    if lf.is_probably_nc() || is_special(lf, media) || media.is_movie() {
        return false;
    }
    match lf.parsed_episode() {
        Some(ep) if ep >= 0 => {
            media.total_episode_count() != -1 && ep > media.current_episode_count()
        }
        _ => false,
    }
}

/// Whether a matched file is an extra of its entry. "Show OVA 2" is one of a series, but a main
/// episode of the entry "Show OVA".
fn is_special(lf: &LocalFile, media: &MatchMedia) -> bool {
    lf.is_probably_special() && !media.is_ova_or_special()
}

/// Assigns episode numbers and kinds to matched files.
pub struct Hydrator<'a> {
    container: &'a MediaContainer,
    data: &'a dyn EpisodeData,
    force_media_id: Option<AnimeId>,
}

impl<'a> Hydrator<'a> {
    pub fn new(container: &'a MediaContainer, data: &'a dyn EpisodeData) -> Self {
        Hydrator {
            container,
            data,
            force_media_id: None,
        }
    }

    /// Torrent analyzer mode: every file belongs to `id` (absolute numbers use its offset).
    pub fn force_media_id(mut self, id: AnimeId) -> Self {
        self.force_media_id = Some(id);
        self
    }

    /// Hydrate every file (unmatched files are skipped).
    pub fn hydrate(&self, files: &mut [LocalFile]) -> Vec<Hydration> {
        let mut trees = HashMap::new();
        files
            .iter_mut()
            .map(|f| self.hydrate_one(f, &mut trees))
            .collect()
    }

    /// Hydrate a single file.
    pub fn hydrate_file(&self, lf: &mut LocalFile) -> Hydration {
        self.hydrate_one(lf, &mut HashMap::new())
    }

    fn hydrate_one(
        &self,
        lf: &mut LocalFile,
        trees: &mut HashMap<AnimeId, Option<MediaTreeAnalysis>>,
    ) -> Hydration {
        let h = self.assign(lf, trees);
        // The first episode of a double one moves along with the last.
        let last = lf.metadata.episode;
        let first = last - lf.range_len();
        lf.metadata.first_episode = if lf.is_main() && first >= 1 {
            first
        } else {
            last
        };
        h
    }

    fn assign(
        &self,
        lf: &mut LocalFile,
        trees: &mut HashMap<AnimeId, Option<MediaTreeAnalysis>>,
    ) -> Hydration {
        let Some(media_id) = lf.media_id else {
            return Hydration::Skipped;
        };
        let Some(media) = self.container.get(media_id) else {
            return Hydration::Skipped;
        };
        lf.metadata.kind = Some(FileKind::Main);
        let episode = lf.parsed_episode().unwrap_or(-1);
        let current = media.current_episode_count();
        let total = media.total_episode_count();

        let set = |lf: &mut LocalFile, ep: i32, anidb: String, kind: FileKind| {
            lf.metadata.episode = ep;
            lf.metadata.anidb_episode = anidb;
            lf.metadata.kind = Some(kind);
        };

        if lf.is_probably_nc() {
            set(lf, 0, String::new(), FileKind::Nc);
            if episode > -1 {
                lf.metadata.episode = episode;
                if let Some(t) = extract_nc_type(&lf.name) {
                    lf.metadata.anidb_episode = format!("{}{episode}", t.prefix());
                }
            }
            return Hydration::Nc;
        }

        if is_special(lf, media) {
            // Movies are rarely given specials on AniDB: a "special" file of a movie is the movie.
            if media.is_movie() {
                set(lf, 1, "1".into(), FileKind::Main);
                return Hydration::Main;
            }
            let ep = if episode > -1 {
                // "ep14" of a 13-episode show -> S1. (Seanime also subtracts an unknown
                // count of -1, turning "SP 2" into S3; unknown counts are left alone here.)
                if current >= 0 && episode > current {
                    episode - current
                } else {
                    episode
                }
            } else {
                1
            };
            set(lf, ep, format!("S{ep}"), FileKind::Special);
            return Hydration::Special;
        }

        if media.is_movie() {
            set(lf, 1, "1".into(), FileKind::Main);
            return Hydration::Main;
        }

        if episode > -1 && (episode <= current || total == -1) {
            if episode == 0 {
                // AniDB usually lists episode 0 as a special; progress = episode + 1.
                set(lf, 0, "S1".into(), FileKind::Main);
                return Hydration::EpisodeZero;
            }
            set(lf, episode, episode.to_string(), FileKind::Main);
            return Hydration::Main;
        }

        // A movie listed with one episode but split into several files.
        if episode > current && total == 1 {
            set(lf, 1, "1".into(), FileKind::Main);
            return Hydration::Main;
        }
        if episode == -1 && current == 1 {
            set(lf, 1, "1".into(), FileKind::Main);
            return Hydration::Main;
        }
        if episode == -1 {
            set(lf, 1, "S1".into(), FileKind::Special);
            return Hydration::Special;
        }

        // episode > current: absolute numbering.
        if let Some(force) = self.force_media_id {
            return self.hydrate_forced(lf, episode, force);
        }

        if let Some(rel) = self.part_relative(episode, media_id) {
            set(lf, rel, rel.to_string(), FileKind::Main);
            return Hydration::Normalized;
        }

        let analysis = trees.entry(media_id).or_insert_with(|| {
            let nodes = self.data.media_tree(media_id)?;
            MediaTreeAnalysis::new(&nodes, |id| self.data.mapping(id))
        });
        match analysis.as_ref().and_then(|a| a.relative_episode(episode)) {
            Some((rel, owner)) => {
                set(lf, rel, rel.to_string(), FileKind::Main);
                lf.media_id = Some(owner);
                Hydration::Normalized
            }
            None => {
                let diff = episode - current;
                set(lf, diff, format!("S{diff}"), FileKind::Special);
                Hydration::NormalizationFailed
            }
        }
    }

    /// Seanime `tryPartRelativeNormalization`: files of a "Part 2" numbered from the start of
    /// the season (S04E12 for the first episode after an 11-episode part 1).
    fn part_relative(&self, episode: i32, media_id: AnimeId) -> Option<i32> {
        let m = self.data.mapping(media_id)?;
        let first = m.first_episode.as_ref()?;
        let (ep, abs) = (
            i64::from(first.episode_number),
            i64::from(first.absolute_episode_number),
        );
        if ep <= 1 || abs - ep <= 1 {
            return None;
        }
        let max = ep + i64::from(m.main_episode_count) - 1;
        let e = i64::from(episode);
        if e < ep || e > max {
            return None;
        }
        let rel = e - (ep - 1);
        (rel >= 1).then_some(rel as i32)
    }

    fn hydrate_forced(&self, lf: &mut LocalFile, episode: i32, force: AnimeId) -> Hydration {
        lf.media_id = Some(force);
        lf.metadata.kind = Some(FileKind::Main);
        let keep = |lf: &mut LocalFile| {
            lf.metadata.episode = episode;
            lf.metadata.anidb_episode = episode.to_string();
            Hydration::NormalizationFailed
        };
        let Some(m) = self.data.mapping(force) else {
            return keep(lf);
        };
        let Some(first) = m.first_episode.clone() else {
            return keep(lf);
        };
        let (ep, abs) = (
            i64::from(first.episode_number),
            i64::from(first.absolute_episode_number),
        );
        let (min_part, max_part) = if ep > 1 && abs - ep > 1 {
            (ep, ep + i64::from(m.main_episode_count) - 1)
        } else {
            (0, 0)
        };
        let e = i64::from(episode);
        let rel = if min_part <= e && max_part >= e {
            e - (min_part - 1)
        } else {
            e - (abs - 1)
        };
        if rel < 1 {
            return keep(lf);
        }
        lf.metadata.episode = rel as i32;
        lf.metadata.anidb_episode = rel.to_string();
        Hydration::Normalized
    }
}

/// Progress value a watched file stands for: `episode + 1` when the entry has an episode-0
/// file (AniList counts it), else `episode` (Seanime `GetProgressNumber`).
pub fn progress_number(episode: i32, entry_has_episode_zero: bool) -> i32 {
    if entry_has_episode_zero {
        episode + 1
    } else {
        episode
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::FirstEpisode;
    use seiton_core::MediaFormat;

    fn media(id: u32, romaji: &str, episodes: Option<u32>, format: MediaFormat) -> MatchMedia {
        MatchMedia {
            id: AnimeId(id),
            romaji: romaji.into(),
            episodes,
            format: Some(format),
            ..Default::default()
        }
    }

    fn file(path: &str, id: u32) -> LocalFile {
        let mut f = LocalFile::new(path, &["E:/Anime"]);
        f.media_id = Some(AnimeId(id));
        f
    }

    fn hydrate(c: &MediaContainer, f: &mut LocalFile) -> Hydration {
        Hydrator::new(c, &NoEpisodeData).hydrate_file(f)
    }

    // #244: "01-02" is a double episode of the show, not special S1.
    #[test]
    fn range_file_is_main() {
        let c = MediaContainer::new([media(1, "Show", Some(12), MediaFormat::Tv)]);
        let mut f = file("E:/Anime/Show/Show - 01-02.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Main);
        assert_eq!(f.metadata.kind, Some(FileKind::Main));
        assert_eq!(
            (f.metadata.episode, f.metadata.anidb_episode.as_str()),
            (2, "2")
        );
        assert_eq!(f.metadata.first_episode, 1);
        assert!(!needs_episode_data(&f, c.get(AnimeId(1)).unwrap()));

        // One file holding the whole season is the season's last episode (DET-05).
        let mut f = file("E:/Anime/Show/Show - 01-12.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Main);
        assert_eq!((f.metadata.first_episode, f.metadata.episode), (1, 12));

        // A range past the episode count, with no mapping data, is not a main episode.
        let mut f = file("E:/Anime/Show/Show - 11-13.mkv", 1);
        assert_ne!(hydrate(&c, &mut f), Hydration::Main);
    }

    /// #430: the files of an OVA, ONA or Special entry are its episodes.
    #[test]
    fn files_of_an_ova_entry_are_main() {
        let c = MediaContainer::new([
            media(1, "Show OVA", Some(2), MediaFormat::Ova),
            media(2, "Show Special", Some(1), MediaFormat::Special),
            media(3, "Show ONA", None, MediaFormat::Ona),
        ]);
        for (path, id, episode) in [
            ("E:/Anime/Show/Show OVA 2.mkv", 1, 2),
            ("E:/Anime/Show/Show Special.mkv", 2, 1),
            ("E:/Anime/Show/Show ONA - 03.mkv", 3, 3),
        ] {
            let mut f = file(path, id);
            assert_eq!(hydrate(&c, &mut f), Hydration::Main, "{path}");
            assert_eq!(f.metadata.kind, Some(FileKind::Main));
            assert_eq!(f.metadata.episode, episode, "{path}");
        }
        let mut op = file("E:/Anime/Show/Show OVA NCOP1.mkv", 1);
        assert_eq!(hydrate(&c, &mut op), Hydration::Nc);
    }

    #[test]
    fn simple_cases() {
        let c = MediaContainer::new([
            media(1, "Show", Some(12), MediaFormat::Tv),
            media(2, "Film", Some(1), MediaFormat::Movie),
            media(3, "Airing", None, MediaFormat::Tv),
        ]);
        let mut f = file("E:/Anime/Show/Show - 05.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Main);
        assert_eq!(
            (f.metadata.episode, f.metadata.anidb_episode.as_str()),
            (5, "5")
        );

        let mut f = file("E:/Anime/Show/Show - 00.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::EpisodeZero);
        assert_eq!(f.metadata.anidb_episode, "S1");

        let mut f = file("E:/Anime/Show/Show - NCOP 02.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Nc);
        assert_eq!(
            (f.metadata.episode, f.metadata.anidb_episode.as_str()),
            (2, "OP2")
        );

        let mut f = file("E:/Anime/Show/Show OVA 2.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Special);
        assert_eq!(f.metadata.anidb_episode, "S2");

        let mut f = file("E:/Anime/Film/Film - 03.mkv", 2);
        assert_eq!(hydrate(&c, &mut f), Hydration::Main);
        assert_eq!(f.metadata.episode, 1);

        // Unknown total: trust the number.
        let mut f = file("E:/Anime/Airing/Airing - 30.mkv", 3);
        assert_eq!(hydrate(&c, &mut f), Hydration::Main);
        assert_eq!(f.metadata.episode, 30);

        // Absolute number without data: special S{diff}.
        let mut f = file("E:/Anime/Show/Show - 14.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::NormalizationFailed);
        assert_eq!(
            (f.metadata.episode, f.metadata.anidb_episode.as_str()),
            (2, "S2")
        );
        assert_eq!(f.metadata.kind, Some(FileKind::Special));

        // Unnumbered file of a multi-episode show.
        let mut f = file("E:/Anime/Show/Show.mkv", 1);
        assert_eq!(hydrate(&c, &mut f), Hydration::Special);
        assert_eq!(f.metadata.anidb_episode, "S1");
    }

    struct Data;
    impl EpisodeData for Data {
        fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
            (id.0 == 9).then(|| EpisodeMapping {
                main_episode_count: 11,
                first_episode: Some(FirstEpisode {
                    episode_number: 12,
                    absolute_episode_number: 50,
                    air_date: None,
                }),
                specials: vec![],
            })
        }
        fn media_tree(&self, _: AnimeId) -> Option<Vec<TreeMedia>> {
            None
        }
    }

    #[test]
    fn forced_and_part_relative() {
        let c = MediaContainer::new([media(9, "Danmachi IV Part 2", Some(11), MediaFormat::Tv)]);
        let mut f = file("E:/Anime/D/S04E12-Title.mkv", 9);
        assert_eq!(
            Hydrator::new(&c, &Data).hydrate_file(&mut f),
            Hydration::Normalized
        );
        assert_eq!(f.metadata.episode, 1);

        let mut f = file("E:/Anime/D/D - 55.mkv", 9);
        let h = Hydrator::new(&c, &Data).force_media_id(AnimeId(9));
        assert_eq!(h.hydrate_file(&mut f), Hydration::Normalized);
        assert_eq!(f.metadata.episode, 6);
    }

    #[test]
    fn needs_data() {
        let m = media(1, "Show", Some(12), MediaFormat::Tv);
        assert!(needs_episode_data(
            &file("E:/Anime/Show/Show - 14.mkv", 1),
            &m
        ));
        assert!(!needs_episode_data(
            &file("E:/Anime/Show/Show - 04.mkv", 1),
            &m
        ));
        assert!(!needs_episode_data(
            &file("E:/Anime/Show/Show - NCED.mkv", 1),
            &m
        ));
    }

    #[test]
    fn progress() {
        assert_eq!(progress_number(3, false), 3);
        assert_eq!(progress_number(0, true), 1);
    }
}
