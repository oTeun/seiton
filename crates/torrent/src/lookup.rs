//! Building the anime views and the identifier from the store (offline data only), plus
//! batch file selection (14.8).

use crate::clients::ClientFile;
use crate::examine::{MatchingIdentifier, is_invalid_anime_type};
use crate::model::{
    AnimeView, LibraryInfo, MediaId, MyStatus, SeriesStatus, SeriesType, SnapshotLookup,
};
use crate::repo::AnimePrefs;
use crate::search::SearchMedia;
use crate::service::{Clock, SystemClock};
use seiton_core::{
    AiringStatus, Anime, AnimeUserSettings, FuzzyDate, ListEntry, MediaFormat, Relation,
    RelationType, TitleLanguage,
};
use seiton_library::StoreEpisodeData;
use seiton_matching::{
    EpisodeData, EpisodeMapping, Hydration, Hydrator, LocalFile, MatchMedia, Matcher,
    MediaContainer, TreeMedia, extract_season_number, normalize_title, progress_number,
    string_to_int,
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
        next_airing_episode: a.next_airing.map(|n| n.episode_at(unix_now())),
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
        is_adult: a.is_nsfw(),
    }
}

/// The time that says which episodes have aired.
pub(crate) fn unix_now() -> i64 {
    SystemClock.now()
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

/// Where the torrent sites file one episode, from the cached AniZip document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EpisodeIds {
    /// AniDB episode id.
    pub anidb: Option<u32>,
    /// TVDB series id, season and episode in that season.
    pub tvdb: Option<(u32, u32, u32)>,
    /// The season and episode alone, for when the series is not known.
    pub numbered: Option<(u32, u32)>,
}

/// The ids of main episode `n` of a media; what the mapping does not know is `None`.
pub fn episode_ids(store: &Store, id: MediaId, n: u32) -> EpisodeIds {
    let Some(mapping) = cached_mapping(store, id) else {
        return EpisodeIds::default();
    };
    let Some(e) = mapping.episode(n) else {
        return EpisodeIds::default();
    };
    let numbered = (e.season_number > 0 && e.episode_number > 0)
        .then_some((e.season_number, e.episode_number));
    EpisodeIds {
        anidb: Some(e.anidb_eid).filter(|id| *id > 0),
        tvdb: mapping
            .mappings
            .thetvdb_id
            .and_then(|series| numbered.map(|(season, n)| (series, season, n))),
        numbered,
    }
}

/// How many shows and films before an anime its titles are read of.
const MAX_BEFORE: usize = 8;

/// The data to search episode `episode` of an anime with (0 = none in particular).
pub fn search_media(store: &Store, a: &AnimeView, episode: u32) -> SearchMedia {
    let mut media = SearchMedia::from_view(a, mapping_offset(store, a.id));
    media.tvdb_episode = episode_ids(store, a.id, episode).numbered;
    let cached = |id| store.get_anime(id).ok().flatten();
    let mut anime = cached(a.id);
    media.has_related = anime.iter().flat_map(|a| &a.relations).any(|r| {
        use RelationType::*;
        let kin = matches!(
            r.relation_type,
            Prequel | Sequel | Parent | SideStory | Alternative | SpinOff | Summary
        );
        kin && !matches!(r.format, None | Some(MediaFormat::Music))
    });
    // Through films and specials too: the season before can be behind one.
    let mut seen = HashSet::from([a.id]);
    let mut next: Vec<Relation> = anime.take().map(|a| a.relations).unwrap_or_default();
    for _ in 0..MAX_BEFORE {
        next.retain(|r| r.relation_type == RelationType::Prequel && seen.insert(r.id));
        let Some(r) = next.pop() else { break };
        let anime = cached(r.id);
        if r.format
            .is_some_and(|f| matches!(f, MediaFormat::Tv | MediaFormat::TvShort | MediaFormat::Ona))
        {
            media.prequel = true;
            match &anime {
                Some(a) => {
                    let titles = [&a.titles.romaji, &a.titles.english];
                    let titles = titles.into_iter().chain(&a.synonyms);
                    media.earlier.extend(titles.cloned());
                }
                None => media.earlier.push(r.title),
            }
        }
        next.extend(anime.into_iter().flat_map(|a| a.relations));
    }
    media.earlier.retain(|t| !t.is_empty());
    media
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
        .map(|a| MatchMedia::from_anime(&a, None, unix_now()))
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
        return Err("Smart select is not supported for movies or single-episode series.".into());
    }
    if wanted.is_empty() {
        return Err("No episode numbers specified.".into());
    }
    let main = main_episodes(files, media, data);
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for (_, e) in &main {
        *counts.entry(*e).or_default() += 1;
    }
    if counts.values().filter(|&&c| c > 1).count() > 2 {
        return Err("Could not tell seasons apart when selecting files.".into());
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
        return Err("Could not find matching episode files.".into());
    }
    Ok(files
        .iter()
        .map(|f| f.index)
        .filter(|i| !selected.contains(i))
        .collect())
}

/// The list progress at which every episode in `files` is watched. Files without an episode
/// number (an OVA, specials) count as the whole anime.
pub fn watched_at(files: &[ClientFile], media: &MatchMedia, data: &dyn EpisodeData) -> Option<u32> {
    let main = main_episodes(files, media, data);
    let total = media.episodes.filter(|n| *n > 0);
    let Some(last) = main.iter().map(|(_, e)| *e).max() else {
        return total;
    };
    let zero = main.iter().any(|(_, e)| *e == 0);
    let progress = progress_number(last as i32, zero) as u32;
    // An absolute number that could not be placed is past the end.
    Some(total.map_or(progress, |n| progress.min(n)))
}

/// What a torrent's file list tells us about a target anime.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAnalysis {
    /// Exact sorted, deduplicated main episode numbers of this anime inside the torrent.
    pub episodes: Vec<u32>,
    /// Main-candidate video files of this anime (excluding extras, openings, samples, and files
    /// of another season or show), even when their names carry no episode number.
    pub video_count: usize,
}

/// Generic/filler words that do not identify a show on their own when checking whether a file
/// belongs to another anime.
fn is_generic_title_token(tok: &str) -> bool {
    tok.len() < 2
        || matches!(
            tok,
            "the"
                | "of"
                | "no"
                | "to"
                | "wa"
                | "ga"
                | "de"
                | "ni"
                | "in"
                | "on"
                | "at"
                | "an"
                | "and"
                | "or"
                | "for"
                | "by"
                | "with"
                | "season"
                | "part"
                | "cour"
                | "vol"
                | "volume"
                | "episode"
                | "episodes"
                | "ep"
                | "eps"
                | "disc"
                | "disk"
                | "bd"
                | "bdrip"
                | "dvd"
                | "dvdrip"
                | "web"
                | "webrip"
                | "batch"
                | "complete"
                | "series"
                | "movie"
                | "film"
                | "ova"
                | "ona"
                | "special"
                | "specials"
                | "tv"
                | "raw"
                | "raws"
                | "sub"
                | "subs"
                | "dub"
                | "dual"
                | "audio"
                | "multi"
                | "video"
        )
}

fn significant_title_tokens(title: &str) -> Vec<String> {
    normalize_title(title)
        .tokens
        .into_iter()
        .filter(|t| !is_generic_title_token(t) && !t.bytes().all(|b| b.is_ascii_digit()))
        .collect()
}

fn media_title_tokens(media: &MatchMedia) -> HashSet<String> {
    media
        .all_titles()
        .flat_map(significant_title_tokens)
        .collect()
}

fn target_media_season(media: &MatchMedia, data: &dyn EpisodeData) -> Option<i32> {
    let s = media.possible_season_number();
    if s > 0 {
        return Some(s);
    }
    for title in [
        media.romaji.as_str(),
        media.english.as_str(),
        media.user_preferred.as_str(),
    ] {
        if title.is_empty() {
            continue;
        }
        let n = normalize_title(title).season;
        if n > 0 {
            return Some(n);
        }
        let e = extract_season_number(title);
        if e > 0 {
            return Some(e);
        }
    }
    // A sequel whose title carries no season number still has a non-zero absolute offset.
    if data.mapping(media.id).is_some_and(|m| m.offset() > 0) {
        return None;
    }
    Some(1)
}

fn file_season_signal(lf: &LocalFile) -> i32 {
    if !lf.parsed.season.is_empty()
        && let Some(v) = string_to_int(&lf.parsed.season)
        && v > 0
    {
        return v;
    }
    if !lf.parsed.title.is_empty() {
        let v = extract_season_number(&lf.parsed.title);
        if v > 0 {
            return v;
        }
    }
    // Innermost folder first so "Show S01-S02/Season 2/01.mkv" reads as season 2.
    for f in lf.parsed_folders.iter().rev() {
        if f.season_range.len() > 1 {
            continue;
        }
        if !f.season.is_empty()
            && let Some(v) = string_to_int(&f.season)
            && v > 0
        {
            return v;
        }
        if !f.title.is_empty() {
            let v = extract_season_number(&f.title);
            if v > 0 {
                return v;
            }
        }
    }
    -1
}

fn is_extra_folder(dir: &str, allow_ova_special: bool) -> bool {
    let clean = dir
        .trim()
        .trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '{' | '}' | '_' | '-' | ' '))
        .to_ascii_lowercase();
    match clean.as_str() {
        "extra" | "extras" | "bonus" | "nc" | "ncop" | "nced" | "op" | "ed" | "pv" | "cm"
        | "preview" | "previews" | "sample" | "samples" | "trailer" | "trailers" | "promo"
        | "menu" | "menus" | "music" | "mv" | "cds" | "scans" | "other" | "others" => true,
        "special" | "specials" | "sp" | "sps" | "ova" | "ovas" | "oad" | "oads" => {
            !allow_ova_special
        }
        _ => false,
    }
}

fn is_extra_filename(name: &str, allow_ova_special: bool) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    stem.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        let lower = w.to_ascii_lowercase();
        if lower == "sample" {
            return true;
        }
        for prefix in ["ncop", "nced"] {
            if let Some(rest) = lower.strip_prefix(prefix)
                && (rest.is_empty()
                    || rest.bytes().all(|b| b.is_ascii_digit())
                    || (rest.len() >= 2
                        && rest[..rest.len() - 1].bytes().all(|b| b.is_ascii_digit())
                        && rest.as_bytes()[rest.len() - 1].is_ascii_lowercase()))
            {
                return true;
            }
        }
        for prefix in ["pv", "cm", "op", "ed"] {
            if let Some(rest) = lower.strip_prefix(prefix)
                && !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_digit())
            {
                return true;
            }
        }
        if !allow_ova_special
            && let Some(rest) = lower.strip_prefix("sp")
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
        {
            return true;
        }
        false
    })
}

fn file_matches_show(
    lf: &LocalFile,
    name: &str,
    media: &MatchMedia,
    container: &MediaContainer,
    media_tokens: &HashSet<String>,
) -> bool {
    if media_tokens.is_empty() {
        return true;
    }
    let matcher = Matcher::new(container);
    // When the filename carries an episode number ("Other Anime - 05.mkv"), its parsed title is
    // the show name itself — check it alone so a parent pack folder cannot mask another show.
    // Without an episode number ("Example Show/Opening Night.mkv"), the filename may be just an
    // episode title, so check the folder title too.
    if lf.parsed_episode().is_some() && !lf.parsed.title.is_empty() {
        let tokens = significant_title_tokens(&lf.parsed.title);
        if !tokens.is_empty() {
            let name_only = LocalFile::from_parts(name, name, &[] as &[&str]);
            return matcher.match_file(&name_only).best == Some(media.id)
                || tokens.iter().any(|t| media_tokens.contains(t));
        }
    }
    let folder = lf.folder_title();
    let folder_tokens = if folder.is_empty() {
        Vec::new()
    } else {
        significant_title_tokens(folder)
    };
    let file_tokens = if lf.parsed.title.is_empty() {
        Vec::new()
    } else {
        significant_title_tokens(&lf.parsed.title)
    };
    if folder_tokens.is_empty() && file_tokens.is_empty() {
        return true;
    }
    matcher.match_file(lf).best == Some(media.id)
        || folder_tokens
            .iter()
            .chain(file_tokens.iter())
            .any(|t| media_tokens.contains(t))
}

struct AnalyzedFile {
    index: u32,
    file_season: i32,
    hydration: Hydration,
    range: Option<(u32, u32)>,
}

/// Core file-list analyzer shared by [`analyze_files`], [`episodes_of_files`] and
/// [`main_episodes`].
fn analyze_files_raw(
    files: &[ClientFile],
    media: &MatchMedia,
    data: &dyn EpisodeData,
) -> (Vec<AnalyzedFile>, usize) {
    let container = MediaContainer::new([media.clone()]);
    let hydrator = Hydrator::new(&container, data).force_media_id(media.id);
    let m_season = target_media_season(media, data);
    let media_tokens = media_title_tokens(media);
    let allow_ova_special = media.is_ova_or_special();
    let total = media.episodes.filter(|n| *n > 0);
    let mut entries: Vec<AnalyzedFile> = Vec::new();
    let mut video_count = 0usize;

    for f in files {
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
        if dirs.iter().any(|d| is_extra_folder(d, allow_ova_special))
            || is_extra_filename(name, allow_ova_special)
        {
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
        if lf.is_probably_nc() || (lf.is_probably_special() && !allow_ova_special) {
            continue;
        }
        let file_season = file_season_signal(&lf);
        if file_season > 0 && m_season.is_some_and(|ms| file_season != ms) {
            continue;
        }
        if !file_matches_show(&lf, name, media, &container, &media_tokens) {
            continue;
        }
        lf.media_id = Some(media.id);
        let hydration = hydrator.hydrate_file(&mut lf);
        if hydration == Hydration::Nc
            || (hydration == Hydration::Special && lf.parsed_episode().is_some())
        {
            continue;
        }
        video_count += 1;
        let range = if hydration != Hydration::NormalizationFailed
            && lf.is_main()
            && lf.media_id == Some(media.id)
            && lf.metadata.episode >= 0
        {
            let last = lf.metadata.episode as u32;
            if total.is_some_and(|t| last > t) {
                None
            } else {
                let first = if lf.metadata.first_episode >= 1
                    && (lf.metadata.first_episode as u32) <= last
                {
                    lf.metadata.first_episode as u32
                } else {
                    last
                };
                Some((first, last))
            }
        } else {
            None
        };
        entries.push(AnalyzedFile {
            index: f.index,
            file_season,
            hydration,
            range,
        });
    }

    // Multi-season disambiguation inside a single torrent:
    // 1. When targeting season >= 2 and some files explicitly carry that season, untagged files
    //    with relative episode numbers belong to another season (typically Season 1).
    if let Some(ms) = m_season.filter(|&ms| ms >= 2)
        && entries.iter().any(|e| e.file_season == ms)
    {
        entries.retain(|e| e.file_season == ms || e.hydration == Hydration::Normalized);
        video_count = entries.len();
    }
    // 2. When any file normalized via absolute numbering (e.g. eps 13..24 -> S2 1..12),
    //    untagged files with smaller numbers (01..12) in the same torrent are Season 1.
    if entries.iter().any(|e| e.hydration == Hydration::Normalized) {
        entries.retain(|e| e.hydration == Hydration::Normalized || e.file_season > 0);
        video_count = entries.len();
    }

    (entries, video_count)
}

/// Analyze a torrent's file list for `media`: main episodes and main-candidate video file count.
pub fn analyze_files(
    files: &[ClientFile],
    media: &MatchMedia,
    data: &dyn EpisodeData,
) -> FileAnalysis {
    let (entries, video_count) = analyze_files_raw(files, media, data);
    let mut episodes = Vec::new();
    for e in entries {
        if let Some((first, last)) = e.range {
            episodes.extend(first..=last);
        }
    }
    episodes.sort_unstable();
    episodes.dedup();
    FileAnalysis {
        episodes,
        video_count,
    }
}

/// Exact sorted, deduplicated main episode numbers covered by `files`.
pub fn episodes_of_files(
    files: &[ClientFile],
    media: &MatchMedia,
    data: &dyn EpisodeData,
) -> Vec<u32> {
    analyze_files(files, media, data).episodes
}

/// The main files among `files` with their episode numbers.
fn main_episodes(
    files: &[ClientFile],
    media: &MatchMedia,
    data: &dyn EpisodeData,
) -> Vec<(u32, u32)> {
    analyze_files_raw(files, media, data)
        .0
        .into_iter()
        .filter_map(|e| e.range.map(|(_, last)| (e.index, last)))
        .collect()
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
        assert_eq!(watched_at(&files[..3], &tv(Some(12)), &data), Some(3));
        // Without the mapping the absolute numbers cannot be placed.
        assert!(smart_select(&files, &[1, 2], &tv(Some(12)), &NoEpisodeData).is_err());
        let unplaced = watched_at(&files[..3], &tv(Some(12)), &NoEpisodeData);
        assert_eq!(unplaced, Some(12));
    }

    #[test]
    fn watched_at_the_last_episode() {
        let at = |names: &[&str], media: &MatchMedia| {
            let files: Vec<ClientFile> = names.iter().map(|n| f(0, n)).collect();
            watched_at(&files, media, &NoEpisodeData)
        };
        let show = tv(Some(12));
        assert_eq!(at(&["[G] Example Show - 05.mkv"], &show), Some(5));
        assert_eq!(at(&["[G] Example Show - 05.mkv"], &tv(None)), Some(5));
        assert_eq!(at(&["[G] Example Show - 01-03.mkv"], &show), Some(3));
        let batch = ["S/Show - 07.mkv", "S/Show - 02.mkv", "S/Show - NCOP 09.mkv"];
        assert_eq!(at(&batch, &show), Some(7));
        // An episode 0 counts as the first.
        assert_eq!(at(&["Show - 00.mkv"], &show), Some(1));
        assert_eq!(at(&["Show - 00.mkv", "Show - 03.mkv"], &show), Some(4));
        // No number to go by.
        assert_eq!(at(&["Example Show OVA.mkv"], &tv(Some(1))), Some(1));
        assert_eq!(at(&["Show OVA 2.mkv"], &show), Some(12));
        assert_eq!(at(&["Show OVA 2.mkv"], &tv(None)), None);
        let movie = MatchMedia {
            format: Some(MediaFormat::Movie),
            ..tv(None)
        };
        assert_eq!(at(&["Example Movie 2 (2020).mkv"], &movie), Some(1));
    }

    #[test]
    fn episodes_of_files_cases() {
        let mk = |paths: &[&str]| -> Vec<ClientFile> {
            paths
                .iter()
                .enumerate()
                .map(|(i, p)| f(i as u32, p))
                .collect()
        };
        let s1 = tv(Some(12));
        let s2 = MatchMedia {
            id: MediaId(11),
            romaji: "Example Show 2nd Season".into(),
            format: Some(MediaFormat::Tv),
            episodes: Some(12),
            ..Default::default()
        };
        let s2_data = AnalyzerData {
            id: MediaId(11),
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

        // 1. Whole season.
        let whole: Vec<ClientFile> = (1..=12)
            .map(|n| {
                f(
                    n - 1,
                    &format!("Batch/[G] Example Show - {n:02} [1080p].mkv"),
                )
            })
            .collect();
        let a = analyze_files(&whole, &s1, &NoEpisodeData);
        assert_eq!(a.episodes, (1..=12).collect::<Vec<_>>());
        assert_eq!(a.video_count, 12);

        // 2. Season with specials, openings, extras, samples, non-video files.
        let mut with_extras = whole.clone();
        with_extras.extend(mk(&[
            "Batch/[G] Example Show - SP01.mkv",
            "Batch/[G] Example Show - OVA 01.mkv",
            "Batch/[G] Example Show - NCOP1.mkv",
            "Batch/[G] Example Show - ED1.mkv",
            "Batch/Extras/Example Show - Bonus 01.mkv",
            "Batch/Specials/01.mkv",
            "Batch/Sample/Example Show - 01.mkv",
            "Batch/Example Show - 01 [Sample].mkv",
            "Batch/Subtitles/01.ass",
        ]));
        let a = analyze_files(&with_extras, &s1, &NoEpisodeData);
        assert_eq!(a.episodes, (1..=12).collect::<Vec<_>>());
        assert_eq!(a.video_count, 12);

        // 3. Two seasons in one torrent (S01 + S02 folders/tags), plus another show.
        let mut two_seasons = Vec::new();
        for n in 1..=12 {
            two_seasons.push(f(
                n - 1,
                &format!("Example Show S01-S02/Season 1/[G] Example Show - S01E{n:02}.mkv"),
            ));
        }
        for n in 1..=6 {
            two_seasons.push(f(
                12 + n - 1,
                &format!("Example Show S01-S02/Season 2/[G] Example Show - S02E{n:02}.mkv"),
            ));
        }
        two_seasons.push(f(
            99,
            "Example Show S01-S02/[G] Completely Other Anime - 05.mkv",
        ));
        assert_eq!(
            episodes_of_files(&two_seasons, &s1, &NoEpisodeData),
            (1..=12).collect::<Vec<_>>()
        );
        assert_eq!(
            episodes_of_files(&two_seasons, &s2, &s2_data),
            (1..=6).collect::<Vec<_>>()
        );

        // Continuous numbering of two seasons in one torrent (1..=18 -> S1 1..=12, S2 1..=6).
        let continuous: Vec<ClientFile> = (1..=18)
            .map(|n| f(n - 1, &format!("Complete/[G] Example Show - {n:02}.mkv")))
            .collect();
        assert_eq!(
            episodes_of_files(&continuous, &s1, &NoEpisodeData),
            (1..=12).collect::<Vec<_>>()
        );
        assert_eq!(
            episodes_of_files(&continuous, &s2, &s2_data),
            (1..=6).collect::<Vec<_>>()
        );

        // 4. One episode with extras -> single episode [5], video_count 1 (not a batch).
        let one_with_extras = mk(&[
            "Release/[G] Example Show - 05 (1080p).mkv",
            "Release/[G] Example Show - NCOP1.mkv",
            "Release/[G] Example Show - PV01.mkv",
            "Release/Extras/Preview 06.mkv",
            "Release/Example Show - 05.sample.mkv",
        ]);
        let a = analyze_files(&one_with_extras, &s1, &NoEpisodeData);
        assert_eq!(a.episodes, vec![5]);
        assert_eq!(a.video_count, 1);

        // 5. Numbers that go on from the season before (13..=24 -> S2 1..=12).
        let continued: Vec<ClientFile> = (13..=24)
            .map(|n| f(n - 13, &format!("S2/[G] Example Show - {n}.mkv")))
            .collect();
        assert_eq!(
            episodes_of_files(&continued, &s2, &s2_data),
            (1..=12).collect::<Vec<_>>()
        );

        // 6. Names without numbers on a TV series -> empty episodes, video_count tracks multi-video.
        let unnumbered_multi = mk(&["Example Show/The First Day.mkv", "Example Show/Finale.mkv"]);
        let a = analyze_files(&unnumbered_multi, &s1, &NoEpisodeData);
        assert!(a.episodes.is_empty());
        assert_eq!(a.video_count, 2);

        let unnumbered_one = mk(&["Example Show/The First Day.mkv"]);
        let a = analyze_files(&unnumbered_one, &s1, &NoEpisodeData);
        assert!(a.episodes.is_empty());
        assert_eq!(a.video_count, 1);
    }
}
