//! Direct library registration when a Seiton download finishes (no scan wait).
//!
//! A completed video file inside a library folder goes straight into `local_file` as a locked
//! match only when its anime and episode are certain: either one video file for one known
//! episode, or a file name that agrees with the download. Any file whose name clearly says
//! another episode or another show is left for the normal library scan.

use std::path::{Path, PathBuf};

use seiton_core::AnimeId;
use seiton_matching::{
    EpisodeData, Hydrator, LocalFile, MatchMedia, Matcher, MediaContainer, extract_season_number,
    is_video_file, normalize_path, normalize_title,
};
use seiton_store::{LocalFileRow, Store};

/// Minimum single-anime title score when a file name carries a show title; below this the
/// name clearly refers to another show.
const MIN_TITLE_SIMILARITY: f64 = 0.35;
/// Higher threshold when the download itself did not know its episodes.
const MIN_UNKNOWN_EPISODE_SIMILARITY: f64 = 0.50;

/// A completed video file on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedFile {
    pub path: PathBuf,
    pub size: u64,
    pub mtime: i64,
}

/// What to do with one completed file of a download.
#[derive(Clone, Debug, PartialEq)]
pub enum DirectOutcome {
    /// Certain enough to insert straight into `local_file` with `locked = true`.
    Lock(LocalFileRow),
    /// Inside a library folder, but not certain (wrong episode, wrong show, NC/special, or
    /// ambiguous): let the normal library scan decide.
    Scan,
    /// Outside all configured library folders: do not add to the library.
    Outside,
}

/// Find the innermost configured library folder that contains `path`.
pub fn library_root_of(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let p = normalize_path(&path.to_string_lossy());
    roots
        .iter()
        .filter(|root| {
            let r = normalize_path(&root.to_string_lossy());
            let r = r.trim_end_matches('/');
            !r.is_empty() && p.starts_with(r) && p[r.len()..].starts_with('/')
        })
        .max_by_key(|root| root.components().count())
        .cloned()
}

/// Decide whether a single completed video file of a Seiton download can go straight into the
/// library as a locked match.
#[allow(clippy::too_many_arguments)]
pub fn plan_direct_file(
    file: &CompletedFile,
    single_file_download: bool,
    media_id: AnimeId,
    download_episodes: &[u32],
    anime: &MatchMedia,
    container: &MediaContainer,
    data: &dyn EpisodeData,
    roots: &[PathBuf],
) -> DirectOutcome {
    let Some(root) = library_root_of(&file.path, roots) else {
        return DirectOutcome::Outside;
    };
    let Some(name) = file.path.file_name().and_then(|n| n.to_str()) else {
        return DirectOutcome::Scan;
    };
    if !is_video_file(name) {
        return DirectOutcome::Scan;
    }

    // Inspect the file name on its own (without parent folders) so a mislabelled file inside
    // the right anime folder cannot hide behind its folder name.
    let file_only = LocalFile::from_parts(name, name, &[] as &[&str]);
    if file_only.is_probably_nc()
        || is_non_main_type(name, anime)
        || file_conflicts_with_anime(&file_only, anime)
    {
        return DirectOutcome::Scan;
    }

    let solo = MediaContainer::new([anime.clone()]);
    if !file_only.parsed.title.is_empty() {
        // If the filename matches a different anime in the user's library, do not guess.
        if !container.is_empty() {
            let mut probe = file_only.clone();
            Matcher::new(container).match_files(std::slice::from_mut(&mut probe));
            if probe.media_id.is_some_and(|id| id != media_id) {
                return DirectOutcome::Scan;
            }
        }
        // Even if the other show is not on the user's list, reject a title that shares no
        // meaningful similarity with the target anime.
        let score = Matcher::new(&solo)
            .candidates(&file_only, 1)
            .first()
            .map_or(0.0, |&(_, s)| s);
        let threshold = if download_episodes.is_empty() {
            MIN_UNKNOWN_EPISODE_SIMILARITY
        } else {
            MIN_TITLE_SIMILARITY
        };
        if score < threshold {
            return DirectOutcome::Scan;
        }
    } else if download_episodes.is_empty() {
        return DirectOutcome::Scan;
    }

    let root_strings: Vec<String> = roots
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    let path_str = file.path.to_string_lossy().into_owned();
    let mut lf = LocalFile::new(&path_str, &root_strings);
    lf.media_id = Some(media_id);
    Hydrator::new(&solo, data)
        .force_media_id(media_id)
        .hydrate_file(&mut lf);

    let (ep_first, ep_last) = if single_file_download && download_episodes.len() == 1 {
        let wanted = download_episodes[0];
        if !file_only.parsed.episode.is_empty() {
            // The filename carries an episode number: it must be a main episode and agree.
            if !lf.is_main() || lf.metadata.episode < 0 {
                return DirectOutcome::Scan;
            }
            let last = lf.metadata.episode as u32;
            let first =
                if lf.metadata.first_episode >= 1 && (lf.metadata.first_episode as u32) <= last {
                    lf.metadata.first_episode as u32
                } else {
                    last
                };
            if !(first..=last).contains(&wanted) {
                return DirectOutcome::Scan;
            }
            (first, last)
        } else {
            // One video file, one known episode, and no contradictory episode number in name.
            if lf.is_probably_nc() {
                return DirectOutcome::Scan;
            }
            (wanted, wanted)
        }
    } else {
        if !lf.is_main() || lf.media_id != Some(media_id) || lf.metadata.episode < 0 {
            return DirectOutcome::Scan;
        }
        let last = lf.metadata.episode as u32;
        let first = if lf.metadata.first_episode >= 1 && (lf.metadata.first_episode as u32) <= last
        {
            lf.metadata.first_episode as u32
        } else {
            last
        };
        if !download_episodes.is_empty() && !(first..=last).all(|e| download_episodes.contains(&e))
        {
            return DirectOutcome::Scan;
        }
        (first, last)
    };

    DirectOutcome::Lock(LocalFileRow {
        path: path_str,
        parsed: crate::scan::parsed_json(&lf),
        media_id: Some(media_id),
        episode: Some(ep_last),
        first_episode: (ep_first < ep_last).then_some(ep_first),
        kind: "main".to_string(),
        locked: true,
        ignored: false,
        mtime: file.mtime,
        size: file.size,
        root: root.to_string_lossy().into_owned(),
        shelved: false,
    })
}

/// Plan direct registration for all completed video files of a download.
#[allow(clippy::too_many_arguments)]
pub fn plan_direct_files(
    files: &[CompletedFile],
    single_file_download: bool,
    media_id: AnimeId,
    download_episodes: &[u32],
    anime: &MatchMedia,
    container: &MediaContainer,
    data: &dyn EpisodeData,
    roots: &[PathBuf],
) -> Vec<DirectOutcome> {
    let single = single_file_download && files.len() == 1;
    files
        .iter()
        .map(|f| {
            plan_direct_file(
                f,
                single,
                media_id,
                download_episodes,
                anime,
                container,
                data,
                roots,
            )
        })
        .collect()
}

/// Insert only newly discovered locked rows into `store`, leaving any path the library already
/// knows untouched (so manual Match, Unlock, Unmatch, or Ignore choices are never overwritten,
/// even after restart or a recheck). Returns `(registered_episodes, needs_scan)`.
pub fn apply_direct_outcomes(
    store: &Store,
    files: &[CompletedFile],
    outcomes: Vec<DirectOutcome>,
) -> (Vec<u32>, bool) {
    let existing_paths: std::collections::HashSet<String> = store
        .local_files()
        .unwrap_or_default()
        .into_iter()
        .map(|r| normalize_path(&r.path))
        .collect();
    let mut registered_eps = Vec::new();
    let mut needs_scan = false;
    for (file, outcome) in files.iter().zip(outcomes) {
        let norm = normalize_path(&file.path.to_string_lossy());
        if existing_paths.contains(&norm) {
            continue;
        }
        match outcome {
            DirectOutcome::Lock(row) => {
                if store.local_file_put(&row).is_ok()
                    && let Some(ep) = row.episode
                {
                    let first = row.first_episode.unwrap_or(ep);
                    registered_eps.extend(first..=ep);
                }
            }
            DirectOutcome::Scan => {
                needs_scan = true;
            }
            DirectOutcome::Outside => {}
        }
    }
    registered_eps.sort_unstable();
    registered_eps.dedup();
    (registered_eps, needs_scan)
}

/// Whether the filename explicitly names a different season, part, or year than `anime`.
/// When it does, direct registration must not lock it; let the normal scan decide.
fn file_conflicts_with_anime(file_only: &LocalFile, anime: &MatchMedia) -> bool {
    let mut file_season = file_only.season_signal();
    let mut file_part = file_only.part_signal();
    let mut file_year = file_only.year_signal();
    for title in file_only.title_variations() {
        let nv = normalize_title(&title);
        if file_season == -1 && nv.season > 0 {
            file_season = nv.season;
        }
        if file_part == -1 && nv.part > 0 {
            file_part = nv.part;
        }
        if file_year == -1 && nv.year > 0 {
            file_year = nv.year;
        }
    }

    if file_season > 0 {
        let mut anime_seasons: Vec<i32> = anime
            .all_titles()
            .flat_map(|t| [normalize_title(t).season, extract_season_number(t)])
            .filter(|&s| s > 0)
            .collect();
        let possible = anime.possible_season_number();
        if possible > 0 {
            anime_seasons.push(possible);
        }
        if anime_seasons.is_empty() {
            if file_season > 1 {
                return true;
            }
        } else if !anime_seasons.contains(&file_season) {
            return true;
        }
    }

    if file_part > 0 {
        let anime_parts: Vec<i32> = anime
            .all_titles()
            .map(|t| normalize_title(t).part)
            .filter(|&p| p > 0)
            .collect();
        if anime_parts.is_empty() {
            if file_part > 1 {
                return true;
            }
        } else if !anime_parts.contains(&file_part) {
            return true;
        }
    }

    if file_year > 0 {
        let mut anime_years: Vec<i32> = anime
            .all_titles()
            .map(|t| normalize_title(t).year)
            .filter(|&y| y > 0)
            .collect();
        if anime.start_year > 0 {
            anime_years.push(i32::from(anime.start_year));
        }
        if !anime_years.is_empty() && !anime_years.contains(&file_year) {
            return true;
        }
    }

    false
}

/// Non-main video types (openings, endings, promos) that must never lock as an episode.
fn is_non_main_type(name: &str, anime: &MatchMedia) -> bool {
    let title_words: std::collections::HashSet<String> = [
        anime.romaji.as_str(),
        anime.english.as_str(),
        anime.native.as_str(),
    ]
    .into_iter()
    .chain(anime.synonyms.iter().map(String::as_str))
    .flat_map(|t| t.split(|c: char| !c.is_ascii_alphanumeric()))
    .filter(|w| !w.is_empty())
    .map(|w| w.to_ascii_lowercase())
    .collect();
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            let lower = tok.to_ascii_lowercase();
            if title_words.contains(&lower) {
                return false;
            }
            let trimmed = lower.trim_end_matches(|c: char| c.is_ascii_digit());
            matches!(
                trimmed,
                "op" | "ed" | "ncop" | "nced" | "pv" | "cm" | "trailer" | "teaser" | "creditless"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::CompiledRules;
    use crate::scan::{ScanStage, finish_scan, plan_scan, prepare_scan};
    use crate::{LibraryIndex, ScanOptions};
    use seiton_core::MediaFormat;
    use seiton_matching::{EpisodeMapping, FirstEpisode, NoEpisodeData, TreeMedia};
    use seiton_store::Store;

    const FRIEREN: AnimeId = AnimeId(154587);
    const NARUTO: AnimeId = AnimeId(20);

    fn frieren() -> MatchMedia {
        MatchMedia {
            id: FRIEREN,
            romaji: "Sousou no Frieren".into(),
            english: "Frieren: Beyond Journey's End".into(),
            format: Some(MediaFormat::Tv),
            episodes: Some(28),
            ..Default::default()
        }
    }

    fn naruto() -> MatchMedia {
        MatchMedia {
            id: NARUTO,
            romaji: "Naruto Shippuden".into(),
            english: "Naruto: Shippuden".into(),
            format: Some(MediaFormat::Tv),
            episodes: Some(500),
            ..Default::default()
        }
    }

    struct OneMapping(AnimeId, EpisodeMapping);
    impl EpisodeData for OneMapping {
        fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
            (id == self.0).then(|| self.1.clone())
        }
        fn media_tree(&self, _: AnimeId) -> Option<Vec<TreeMedia>> {
            None
        }
    }

    #[test]
    fn single_file_with_matching_name_is_locked_and_playable_without_scan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let path = root
            .join("Frieren")
            .join("[SubsPlease] Sousou no Frieren - 05 (1080p).mkv");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0u8; 64]).unwrap();

        let anime = frieren();
        let container = MediaContainer::new([anime.clone(), naruto()]);
        let out = plan_direct_file(
            &CompletedFile {
                path: path.clone(),
                size: 64,
                mtime: 100,
            },
            true,
            FRIEREN,
            &[5],
            &anime,
            &container,
            &NoEpisodeData,
            std::slice::from_ref(&root),
        );
        let DirectOutcome::Lock(row) = out else {
            panic!("expected Lock, got {out:?}");
        };
        assert_eq!(row.media_id, Some(FRIEREN));
        assert_eq!(row.episode, Some(5));
        assert!(row.locked);
        assert_eq!(row.kind, "main");

        // Playable immediately via LibraryIndex without any scan.
        let store = Store::open_in_memory().unwrap();
        store.local_file_put(&row).unwrap();
        let idx = LibraryIndex::from_rows(store.local_files().unwrap(), vec![]);
        assert_eq!(idx.find_episode(FRIEREN, 5), Some(path.as_path()));

        // Survives a full rescan AND survives even though size (64 B) < min_file_size (10 MiB).
        let opts = ScanOptions::default(); // 10 MiB min_file_size
        let rules = CompiledRules::default();
        let mut stages = |_: ScanStage| {};
        let prep = prepare_scan(
            store.local_files().unwrap(),
            std::slice::from_ref(&root),
            &opts,
            &container,
            &rules,
            true,
            &mut stages,
        );
        let done = finish_scan(prep, &container, &NoEpisodeData, &rules, vec![]);
        store.local_files_apply(&done.put, &done.remove).unwrap();
        let idx2 = LibraryIndex::from_rows(store.local_files().unwrap(), vec![]);
        assert_eq!(idx2.find_episode(FRIEREN, 5), Some(path.as_path()));

        // Also survives direct plan_scan when discover_files skipped the small file.
        let plan = plan_scan(
            store.local_files().unwrap(),
            Default::default(),
            std::slice::from_ref(&root),
            true,
        );
        assert!(plan.remove.is_empty());
        assert_eq!(plan.keep.len(), 1);
        assert_eq!(plan.keep[0].episode, Some(5));
    }

    #[test]
    fn wrong_episode_or_wrong_show_is_never_locked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let anime = frieren();
        let container = MediaContainer::new([anime.clone(), naruto()]);

        // Wrong episode number in filename (downloaded ep 5, file says 08).
        let wrong_ep = root
            .join("Frieren")
            .join("[SubsPlease] Sousou no Frieren - 08.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: wrong_ep,
                    size: 1000,
                    mtime: 10,
                },
                true,
                FRIEREN,
                &[5],
                &anime,
                &container,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan
        );

        // Wrong show in filename (even inside the Frieren folder!).
        let wrong_show = root
            .join("Frieren")
            .join("[SubsPlease] Naruto Shippuden - 05.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: wrong_show,
                    size: 1000,
                    mtime: 10,
                },
                true,
                FRIEREN,
                &[5],
                &anime,
                &container,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan
        );

        // Wrong show that is NOT even in the user's container.
        let unlisted_show = root
            .join("Frieren")
            .join("[SubsPlease] Cowboy Bebop - 05.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: unlisted_show,
                    size: 1000,
                    mtime: 10,
                },
                true,
                FRIEREN,
                &[5],
                &anime,
                &MediaContainer::new([anime.clone()]),
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan
        );

        // NC / OP file is never locked as a main episode.
        let ncop = root
            .join("Frieren")
            .join("[SubsPlease] Sousou no Frieren - NCOP1.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: ncop,
                    size: 1000,
                    mtime: 10,
                },
                true,
                FRIEREN,
                &[5],
                &anime,
                &container,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan
        );
    }

    #[test]
    fn outside_library_and_bare_filename_and_batch_episodes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let outside = dir
            .path()
            .join("downloads")
            .join("Sousou no Frieren - 05.mkv");
        let anime = frieren();
        let container = MediaContainer::new([anime.clone()]);

        // Outside library -> Outside (never inserted).
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: outside,
                    size: 1000,
                    mtime: 10,
                },
                true,
                FRIEREN,
                &[5],
                &anime,
                &container,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Outside
        );

        // Bare number filename (no conflicting title) with single known episode -> Lock.
        let bare = root.join("Frieren").join("05.mkv");
        let DirectOutcome::Lock(row) = plan_direct_file(
            &CompletedFile {
                path: bare,
                size: 1000,
                mtime: 10,
            },
            true,
            FRIEREN,
            &[5],
            &anime,
            &container,
            &NoEpisodeData,
            std::slice::from_ref(&root),
        ) else {
            panic!("expected bare 05.mkv to lock");
        };
        assert_eq!(row.episode, Some(5));

        // Multi-file batch: each file gets its own episode; NC and unchosen episodes are skipped.
        let batch = vec![
            CompletedFile {
                path: root.join("Frieren").join("[G] Sousou no Frieren - 01.mkv"),
                size: 100,
                mtime: 1,
            },
            CompletedFile {
                path: root.join("Frieren").join("[G] Sousou no Frieren - 05.mkv"),
                size: 100,
                mtime: 1,
            },
            CompletedFile {
                path: root.join("Frieren").join("[G] Sousou no Frieren - 08.mkv"),
                size: 100,
                mtime: 1,
            },
            CompletedFile {
                path: root.join("Frieren").join("[G] Sousou no Frieren - ED1.mkv"),
                size: 100,
                mtime: 1,
            },
        ];
        let results = plan_direct_files(
            &batch,
            false,
            FRIEREN,
            &[1, 5, 6],
            &anime,
            &container,
            &NoEpisodeData,
            std::slice::from_ref(&root),
        );
        assert!(matches!(&results[0], DirectOutcome::Lock(r) if r.episode == Some(1)));
        assert!(matches!(&results[1], DirectOutcome::Lock(r) if r.episode == Some(5)));
        // Episode 8 was not in download_episodes [1, 5, 6] -> Scan, not Lock.
        assert_eq!(results[2], DirectOutcome::Scan);
        // ED1 -> Scan, not Lock.
        assert_eq!(results[3], DirectOutcome::Scan);

        // Absolute numbering agrees via AniZip mapping (S2E1 = abs 13 => abs 17 = ep 5).
        let s2 = MatchMedia {
            id: AnimeId(99),
            romaji: "Example Show 2nd Season".into(),
            format: Some(MediaFormat::Tv),
            episodes: Some(12),
            ..Default::default()
        };
        let data = OneMapping(
            AnimeId(99),
            EpisodeMapping {
                main_episode_count: 12,
                first_episode: Some(FirstEpisode {
                    episode_number: 1,
                    absolute_episode_number: 13,
                    air_date: None,
                }),
                specials: vec![],
            },
        );
        let abs = root.join("S2").join("[G] Example Show - 17.mkv");
        let DirectOutcome::Lock(row) = plan_direct_file(
            &CompletedFile {
                path: abs,
                size: 100,
                mtime: 1,
            },
            true,
            AnimeId(99),
            &[5],
            &s2,
            &MediaContainer::new([s2.clone()]),
            &data,
            std::slice::from_ref(&root),
        ) else {
            panic!("expected mapped absolute ep 17 to lock as ep 5");
        };
        assert_eq!(row.episode, Some(5));
    }

    #[test]
    fn differing_season_part_or_year_is_never_locked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mut s1 = MatchMedia {
            id: AnimeId(101),
            romaji: "Example Show".into(),
            english: "Example Show".into(),
            format: Some(MediaFormat::Tv),
            start_year: 2020,
            episodes: Some(12),
            ..Default::default()
        };
        let solo_s1 = MediaContainer::new([s1.clone()]);

        // Season 2 file when Season 1 was downloaded (and Season 2 is not on the list).
        let wrong_season = root.join("Show").join("[Sub] Example Show S2 - 05.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: wrong_season,
                    size: 1000,
                    mtime: 10,
                },
                true,
                s1.id,
                &[5],
                &s1,
                &solo_s1,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan,
            "S2 filename must not lock onto S1"
        );

        // Part 2 file when Season 1 (no part / Part 1) was downloaded.
        let wrong_part = root.join("Show").join("[Sub] Example Show Part 2 - 05.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: wrong_part,
                    size: 1000,
                    mtime: 10,
                },
                true,
                s1.id,
                &[5],
                &s1,
                &solo_s1,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan,
            "Part 2 filename must not lock onto Part 1 / unparted anime"
        );

        // Different year (remake 2024 vs original 2020).
        let wrong_year = root.join("Show").join("[Sub] Example Show (2024) - 05.mkv");
        assert_eq!(
            plan_direct_file(
                &CompletedFile {
                    path: wrong_year,
                    size: 1000,
                    mtime: 10,
                },
                true,
                s1.id,
                &[5],
                &s1,
                &solo_s1,
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Scan,
            "differing year in filename must not lock"
        );

        // Matching season, part, and year still locks.
        s1.romaji = "Example Show Part 1".into();
        let ok_file = root
            .join("Show")
            .join("[Sub] Example Show S1 Part 1 (2020) - 05.mkv");
        assert!(matches!(
            plan_direct_file(
                &CompletedFile {
                    path: ok_file,
                    size: 1000,
                    mtime: 10,
                },
                true,
                s1.id,
                &[5],
                &s1,
                &MediaContainer::new([s1.clone()]),
                &NoEpisodeData,
                std::slice::from_ref(&root),
            ),
            DirectOutcome::Lock(r) if r.episode == Some(5)
        ));
    }

    #[test]
    fn existing_library_rows_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let store = Store::open_in_memory().unwrap();
        let anime = frieren();
        let container = MediaContainer::new([anime.clone(), naruto()]);

        let p_matched = root
            .join("Frieren")
            .join("[Sub] Sousou no Frieren - 01.mkv");
        let p_unlocked = root
            .join("Frieren")
            .join("[Sub] Sousou no Frieren - 02.mkv");
        let p_unmatched = root
            .join("Frieren")
            .join("[Sub] Sousou no Frieren - 03.mkv");
        let p_new = root
            .join("Frieren")
            .join("[Sub] Sousou no Frieren - 04.mkv");

        let mk_row =
            |p: &Path, media: Option<AnimeId>, ep: Option<u32>, locked: bool| LocalFileRow {
                path: p.to_string_lossy().into_owned(),
                parsed: serde_json::json!({}),
                media_id: media,
                episode: ep,
                first_episode: None,
                kind: "main".into(),
                locked,
                ignored: false,
                mtime: 10,
                size: 1000,
                root: root.to_string_lossy().into_owned(),
                shelved: false,
            };
        // User manually matched ep 1 to Naruto ep 99, unlocked ep 2, and unmatched ep 3.
        store
            .local_file_put(&mk_row(&p_matched, Some(NARUTO), Some(99), true))
            .unwrap();
        store
            .local_file_put(&mk_row(&p_unlocked, Some(FRIEREN), Some(2), false))
            .unwrap();
        store
            .local_file_put(&mk_row(&p_unmatched, None, None, false))
            .unwrap();

        let files: Vec<CompletedFile> = [&p_matched, &p_unlocked, &p_unmatched, &p_new]
            .into_iter()
            .map(|p| CompletedFile {
                path: p.clone(),
                size: 1000,
                mtime: 10,
            })
            .collect();
        let outcomes = plan_direct_files(
            &files,
            false,
            FRIEREN,
            &[1, 2, 3, 4],
            &anime,
            &container,
            &NoEpisodeData,
            std::slice::from_ref(&root),
        );
        let (eps, needs_scan) = apply_direct_outcomes(&store, &files, outcomes);
        assert_eq!(eps, vec![4], "only the brand-new file should be registered");
        assert!(!needs_scan);

        let rows = store.local_files().unwrap();
        let by_path = |p: &Path| {
            let s = p.to_string_lossy();
            rows.iter().find(|r| r.path == s).unwrap().clone()
        };
        // Manual match, unlock, and unmatch must all be preserved.
        let r1 = by_path(&p_matched);
        assert_eq!(
            (r1.media_id, r1.episode, r1.locked),
            (Some(NARUTO), Some(99), true)
        );
        let r2 = by_path(&p_unlocked);
        assert_eq!(
            (r2.media_id, r2.episode, r2.locked),
            (Some(FRIEREN), Some(2), false)
        );
        let r3 = by_path(&p_unmatched);
        assert_eq!((r3.media_id, r3.episode, r3.locked), (None, None, false));
        // New path was registered and locked.
        let r4 = by_path(&p_new);
        assert_eq!(
            (r4.media_id, r4.episode, r4.locked),
            (Some(FRIEREN), Some(4), true)
        );
    }
}
