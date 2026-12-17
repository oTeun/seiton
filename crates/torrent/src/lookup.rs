//! Building the anime views and the identifier from the store (offline data only), plus
//! batch file selection (14.8).

use crate::clients::ClientFile;
use crate::examine::{MatchingIdentifier, is_invalid_anime_type};
use crate::model::{
    AnimeView, LibraryInfo, MediaId, MyStatus, SeriesStatus, SeriesType, SnapshotLookup,
};
use crate::repo::AnimePrefs;
use seiton_core::{AiringStatus, Anime, AnimeUserSettings, FuzzyDate, ListEntry, TitleLanguage};
use seiton_library::StoreEpisodeData;
use seiton_matching::{
    EpisodeData, EpisodeMapping, Hydrator, LocalFile, MatchMedia, MediaContainer, TreeMedia,
};
use seiton_store::Store;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// One anime's view from cached data.
pub fn anime_view(
    a: &Anime,
    entry: Option<&ListEntry>,
    user: Option<&AnimeUserSettings>,
    prefs: Option<&AnimePrefs>,
    lang: TitleLanguage,
) -> AnimeView {
    let entry = entry.filter(|e| !e.pending_delete);
    AnimeView {
        id: a.id,
        preferred_title: a.preferred_title(lang, user).to_string(),
        romaji_title: a.titles.romaji.clone(),
        english_title: a.titles.english.clone(),
        native_title: a.titles.native.clone(),
        synonyms: a.synonyms.clone(),
        user_synonyms: user.map(|u| u.synonyms.clone()).unwrap_or_default(),
        search_title_override: prefs
            .map(|p| p.search_title.clone())
            .filter(|s| !s.trim().is_empty()),
        use_first_synonym_for_search: prefs.is_some_and(|p| p.use_first_synonym),
        my_status: MyStatus::from_list(entry.map(|e| e.status)),
        list_status: entry.map(|e| e.status),
        airing_status: SeriesStatus::from_anilist(a.status),
        series_type: SeriesType::from_format(a.format),
        format: a.format,
        status: a.status,
        episode_count: a.episodes,
        next_airing_episode: a.next_airing.map(|n| n.episode),
        date_start: a.start_date,
        date_end: a.end_date,
        notes: entry.map(|e| e.notes.clone()).unwrap_or_default(),
        last_watched: entry.map_or(0, |e| e.progress),
        score: entry.map_or(0, |e| e.score),
        folder: user
            .map(|u| u.folder.trim())
            .filter(|f| !f.is_empty())
            .map(PathBuf::from),
        cover_url: a.cover_url.clone(),
        is_adult: a.is_adult,
    }
}

/// Everything identification and filters need, read from the store once.
pub struct StoreSnapshot {
    pub anime: Vec<Anime>,
    pub entries: HashMap<MediaId, ListEntry>,
    pub users: HashMap<MediaId, AnimeUserSettings>,
    pub prefs: HashMap<MediaId, AnimePrefs>,
}

impl StoreSnapshot {
    pub fn read(store: &Store, prefs: Vec<(MediaId, AnimePrefs)>) -> Self {
        StoreSnapshot {
            anime: store.all_anime().unwrap_or_default(),
            entries: store
                .list_entries()
                .unwrap_or_default()
                .into_iter()
                .map(|e| (e.anime_id, e))
                .collect(),
            users: store
                .all_anime_user()
                .unwrap_or_default()
                .into_iter()
                .collect(),
            prefs: prefs.into_iter().collect(),
        }
    }

    /// Only `ids`, read one by one: for a click on one release or anime, where
    /// [`Self::read`] would go through the whole cache on the UI thread (#254).
    pub fn read_ids(store: &Store, ids: &[MediaId], prefs: Vec<(MediaId, AnimePrefs)>) -> Self {
        if ids.is_empty() {
            return StoreSnapshot {
                anime: Vec::new(),
                entries: HashMap::new(),
                users: HashMap::new(),
                prefs: HashMap::new(),
            };
        }
        StoreSnapshot {
            anime: store.get_animes(ids).unwrap_or_default(),
            entries: ids
                .iter()
                .filter_map(|id| Some((*id, store.get_entry(*id).ok()??)))
                .collect(),
            users: ids
                .iter()
                .filter_map(|id| Some((*id, store.get_anime_user(*id).ok()??)))
                .collect(),
            prefs: prefs.into_iter().collect(),
        }
    }

    /// Views of every cached anime; an anime without a folder of its own gets the one the
    /// library scan found.
    pub fn lookup(&self, lang: TitleLanguage, library: &LibraryInfo) -> SnapshotLookup {
        let mut l = SnapshotLookup {
            available: library.available.clone(),
            ..Default::default()
        };
        for a in &self.anime {
            let mut v = anime_view(
                a,
                self.entries.get(&a.id),
                self.users.get(&a.id),
                self.prefs.get(&a.id),
                lang,
            );
            if v.folder.is_none() {
                v.folder = library.folders.get(&a.id).cloned();
            }
            l.insert(v);
        }
        l
    }

    /// Candidate pool (7.3): list entries, then cached airing / recent anime, then one-hop
    /// relations that are cached.
    pub fn identifier(
        &self,
        store: &Store,
        include_cached_airing: bool,
        today: FuzzyDate,
    ) -> MatchingIdentifier {
        let by_id: HashMap<MediaId, &Anime> = self.anime.iter().map(|a| (a.id, a)).collect();
        let mut ordered: Vec<&Anime> = self
            .anime
            .iter()
            .filter(|a| self.entries.get(&a.id).is_some_and(|e| !e.pending_delete))
            .collect();
        if include_cached_airing {
            let recent = today.to_days().map_or(0, |d| d - 183);
            ordered.extend(self.anime.iter().filter(|a| {
                !self.entries.contains_key(&a.id)
                    && (matches!(
                        a.status,
                        Some(AiringStatus::Releasing | AiringStatus::NotYetReleased)
                    ) || FuzzyDate::new(
                        a.start_date.year,
                        a.start_date.month.max(1),
                        a.start_date.day.max(1),
                    )
                    .to_days()
                    .is_some_and(|d| a.start_date.year > 0 && d >= recent))
            }));
        }
        let ids = seiton_matching::candidate_ids(ordered.iter().copied());
        let pool: Vec<(Anime, Option<AnimeUserSettings>)> = ids
            .iter()
            .filter_map(|id| by_id.get(id))
            .map(|a| ((*a).clone(), self.users.get(&a.id).cloned()))
            .collect();
        let data: Box<dyn EpisodeData + Send + Sync> = Box::new(StoreEpisodeData::load(store));
        MatchingIdentifier::new(&pool, data, today)
    }
}

/// Cached AniZip mapping of a media, if any.
fn cached_mapping(store: &Store, id: MediaId) -> Option<seiton_mapping::AnimeMapping> {
    store
        .mapping_get(id)
        .ok()
        .flatten()
        .and_then(|c| serde_json::from_value::<seiton_mapping::AnimeMapping>(c.data).ok())
}

/// Mapping offset of a media from the cached AniZip document (0 when unknown).
pub fn mapping_offset(store: &Store, id: MediaId) -> u32 {
    cached_mapping(store, id).map_or(0, |m| seiton_library::episode_mapping(&m).offset())
}

/// Episode data for the smart-select analyzer: the target media's mapping only (the forced
/// hydrator never walks relation trees).
pub struct AnalyzerData {
    id: MediaId,
    mapping: Option<EpisodeMapping>,
}

impl EpisodeData for AnalyzerData {
    fn mapping(&self, id: MediaId) -> Option<EpisodeMapping> {
        self.mapping.clone().filter(|_| id == self.id)
    }
    fn media_tree(&self, _: MediaId) -> Option<Vec<TreeMedia>> {
        None
    }
}

/// What the smart-select analyzer (14.8) needs about `id`, from the offline caches. An anime
/// that is not cached analyzes with an unknown episode count (file numbers kept as-is).
pub fn analyzer_media(store: &Store, id: Option<MediaId>) -> (MatchMedia, AnalyzerData) {
    let id = id.unwrap_or_default();
    let media = store
        .get_anime(id)
        .ok()
        .flatten()
        .map(|a| MatchMedia::from_anime(&a, None))
        .unwrap_or_else(|| MatchMedia {
            id,
            ..Default::default()
        });
    let mapping = cached_mapping(store, id)
        .filter(|m| !m.is_empty())
        .map(|m| seiton_library::episode_mapping(&m));
    (media, AnalyzerData { id, mapping })
}

/// Smart select (14.8, Seanime `SmartSelect` + `torrents/analyzer`): indices of the files to
/// deselect so only the main files of `wanted` episodes download. Every video file is
/// force-matched to `media` and hydrated, so NC/special files drop out and absolute numbers
/// become season-relative through the mapping in `data`.
pub fn smart_select(
    files: &[ClientFile],
    wanted: &[u32],
    media: &MatchMedia,
    data: &dyn EpisodeData,
) -> Result<Vec<u32>, String> {
    if media.is_movie() || media.episodes == Some(1) {
        return Err("smart select is not supported for movies or single-episode series".into());
    }
    if wanted.is_empty() {
        return Err("no episode numbers provided".into());
    }
    let container = MediaContainer::new([media.clone()]);
    let hydrator = Hydrator::new(&container, data).force_media_id(media.id);
    let mut main: Vec<(u32, u32)> = Vec::new();
    for f in files {
        // Synthetic local file: the torrent-internal folders are its only folders.
        let parts: Vec<&str> = f
            .path
            .split(['/', '\\'])
            .filter(|p| !p.is_empty())
            .collect();
        let Some((name, dirs)) = parts.split_last() else {
            continue;
        };
        if !seiton_matching::is_video_file(name) {
            continue;
        }
        // Seanime's NC patterns miss "ED1"/"OP2"; habari's anime type catches them (as in 7.4).
        if seiton_parse::parse(name)
            .anime_type
            .iter()
            .any(|t| is_invalid_anime_type(t))
        {
            continue;
        }
        let mut lf = LocalFile::from_parts(&f.path, name, dirs);
        lf.media_id = Some(media.id); // ForceMatch
        hydrator.hydrate_file(&mut lf);
        // GetCorrespondingMainFiles
        if lf.is_main() && lf.media_id == Some(media.id) && lf.metadata.episode >= 0 {
            main.push((f.index, lf.metadata.episode as u32));
        }
    }
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for (_, e) in &main {
        *counts.entry(*e).or_default() += 1;
    }
    if counts.values().filter(|&&c| c > 1).count() > 2 {
        return Err("failed to select files, can't tell seasons apart".into());
    }
    let selected: HashSet<u32> = main
        .iter()
        .filter(|(_, e)| wanted.contains(e))
        .map(|(i, _)| *i)
        .collect();
    let found: HashSet<u32> = main
        .iter()
        .filter(|(_, e)| wanted.contains(e))
        .map(|(_, e)| *e)
        .collect();
    let distinct: HashSet<&u32> = wanted.iter().collect();
    if selected.is_empty() || found.len() < distinct.len() {
        return Err("failed to select files, could not find the right season files".into());
    }
    Ok(files
        .iter()
        .map(|f| f.index)
        .filter(|i| !selected.contains(i))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::MediaFormat;
    use seiton_matching::{FirstEpisode, NoEpisodeData};

    fn f(i: u32, p: &str) -> ClientFile {
        ClientFile {
            index: i,
            path: p.into(),
            size: 1,
        }
    }

    fn tv(episodes: Option<u32>) -> MatchMedia {
        MatchMedia {
            id: MediaId(10),
            romaji: "Example Show".into(),
            format: Some(MediaFormat::Tv),
            episodes,
            ..Default::default()
        }
    }

    #[test]
    fn select_files() {
        let files = [
            f(0, "Show/[Seanime] Example Show - 01.mkv"),
            f(1, "Show/[Seanime] Example Show - NCOP.mkv"),
            f(2, "Show/[Seanime] Example Show - 02.mkv"),
            f(3, "Show/[Seanime] Example Show - 03.mkv"),
            f(4, "Show/Example Show - 03.ass"),
        ];
        let m = tv(Some(12));
        assert_eq!(
            smart_select(&files, &[1, 3], &m, &NoEpisodeData).unwrap(),
            [1, 2, 4]
        );
        assert!(smart_select(&files, &[9], &m, &NoEpisodeData).is_err());
        assert!(smart_select(&files, &[], &m, &NoEpisodeData).is_err());
        // Unknown episode count: file numbers as-is.
        assert_eq!(
            smart_select(&files, &[2, 2], &tv(None), &NoEpisodeData).unwrap(),
            [0, 1, 3, 4]
        );
    }

    #[test]
    fn analyzer_drops_specials_and_rejects_movies() {
        let files = [
            f(0, "Batch/[G] Example Show - 01 [1080p].mkv"),
            f(1, "Batch/[G] Example Show - 02 [1080p].mkv"),
            f(2, "Batch/Extras/[G] Example Show - OVA 01 [1080p].mkv"),
            f(3, "Batch/[G] Example Show - ED1 [1080p].mkv"),
        ];
        // The OVA's "01" is not episode 1.
        assert_eq!(
            smart_select(&files, &[1], &tv(Some(12)), &NoEpisodeData).unwrap(),
            [1, 2, 3]
        );
        let movie = MatchMedia {
            format: Some(MediaFormat::Movie),
            ..tv(Some(1))
        };
        assert!(
            smart_select(&files, &[1], &movie, &NoEpisodeData)
                .unwrap_err()
                .contains("not supported")
        );
    }

    #[test]
    fn absolute_numbers_follow_the_mapping() {
        // Season 2 (12 episodes) numbered 13-24 in the batch, AniZip: S2E1 = absolute 13.
        let files: Vec<ClientFile> = (13..=24)
            .map(|n| f(n - 13, &format!("S2/[G] Example Show - {n} [1080p].mkv")))
            .collect();
        let data = AnalyzerData {
            id: MediaId(10),
            mapping: Some(EpisodeMapping {
                main_episode_count: 12,
                first_episode: Some(FirstEpisode {
                    episode_number: 1,
                    absolute_episode_number: 13,
                    air_date: None,
                }),
                specials: vec![],
            }),
        };
        let unwanted = smart_select(&files, &[1, 2], &tv(Some(12)), &data).unwrap();
        assert_eq!(unwanted, (2..12).collect::<Vec<u32>>());
        // Without the mapping the absolute numbers cannot be placed.
        assert!(smart_select(&files, &[1, 2], &tv(Some(12)), &NoEpisodeData).is_err());
    }
}
