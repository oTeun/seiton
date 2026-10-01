//! Building the anime views and the identifier from the store (offline data only), plus
//! batch file selection (14.8).

use crate::clients::ClientFile;
use crate::examine::{MatchingIdentifier, is_invalid_anime_type};
use crate::model::{
    AnimeView, MediaId, MyStatus, ParsedRelease, SeriesStatus, SeriesType, SnapshotLookup,
};
use crate::repo::AnimePrefs;
use seiton_core::{AiringStatus, Anime, AnimeUserSettings, FuzzyDate, ListEntry, TitleLanguage};
use seiton_library::StoreEpisodeData;
use seiton_matching::EpisodeData;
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

    pub fn lookup(
        &self,
        lang: TitleLanguage,
        available: &HashMap<MediaId, HashSet<u32>>,
    ) -> SnapshotLookup {
        let mut l = SnapshotLookup {
            available: available.clone(),
            ..Default::default()
        };
        for a in &self.anime {
            l.insert(anime_view(
                a,
                self.entries.get(&a.id),
                self.users.get(&a.id),
                self.prefs.get(&a.id),
                lang,
            ));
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

/// Mapping offset of a media from the cached AniZip document (0 when unknown).
pub fn mapping_offset(store: &Store, id: MediaId) -> u32 {
    store
        .mapping_get(id)
        .ok()
        .flatten()
        .and_then(|c| serde_json::from_value::<seiton_mapping::AnimeMapping>(c.data).ok())
        .map_or(0, |m| seiton_library::episode_mapping(&m).offset())
}

/// Smart select (14.8, simplified analyzer): indices of files to deselect so only the main
/// files of `wanted` episodes download. Episode numbers are read from the file names;
/// absolute numbers are shifted by `offset`.
pub fn smart_select(files: &[ClientFile], wanted: &[u32], offset: u32) -> Result<Vec<u32>, String> {
    if wanted.is_empty() {
        return Err("no episode numbers provided".into());
    }
    let mut main: Vec<(u32, u32)> = Vec::new();
    for f in files {
        let name = f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path);
        if !seiton_matching::is_video_file(name) || seiton_matching::value_contains_nc(name) {
            continue;
        }
        let p = ParsedRelease::parse(name);
        if p.anime_type.iter().any(|t| is_invalid_anime_type(t)) || p.episode_numbers.len() != 1 {
            continue;
        }
        let mut ep = p.episode_numbers[0];
        if offset > 0 && ep > offset && !wanted.contains(&ep) {
            ep -= offset;
        }
        main.push((f.index, ep));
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
    if selected.is_empty() || found.len() < wanted.len() {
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

    #[test]
    fn select_files() {
        let f = |i: u32, p: &str| ClientFile {
            index: i,
            path: p.into(),
            size: 1,
        };
        let files = [
            f(0, "Show/[Seanime] Example Show - 01.mkv"),
            f(1, "Show/[Seanime] Example Show - NCOP.mkv"),
            f(2, "Show/[Seanime] Example Show - 02.mkv"),
            f(3, "Show/[Seanime] Example Show - 03.mkv"),
        ];
        assert_eq!(smart_select(&files, &[1, 3], 0).unwrap(), [1, 2]);
        assert!(smart_select(&files, &[9], 0).is_err());
        assert!(smart_select(&files, &[], 0).is_err());
    }
}
