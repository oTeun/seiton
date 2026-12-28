//! Fixture loading shared by the integration tests.
//!
//! `fixtures/anilist.json` and `fixtures/anizip.json` are snapshots of live AniList/AniZip data
//! (regenerate with `fixtures/fetch.py`). Seanime's own AniList fixtures are gitignored, so its
//! test tables run against this data instead.

#![allow(dead_code)]

use seiton_core::{
    AiringStatus, Anime, AnimeId, FuzzyDate, MediaFormat, NextAiring, Relation, RelationType,
    Titles,
};
use seiton_matching::{
    EpisodeData, EpisodeMapping, FirstEpisode, LocalFile, MatchMedia, MediaContainer, TreeMedia,
    candidate_ids, walk_media_tree,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const LIBRARY: &str = "E:/Anime";

#[derive(Deserialize)]
struct Fixture {
    collection: Vec<u32>,
    media: Vec<FixtureMedia>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureMedia {
    id: u32,
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
    user_preferred: Option<String>,
    synonyms: Vec<String>,
    format: Option<String>,
    status: Option<String>,
    episodes: Option<u32>,
    start_date: [Option<u16>; 3],
    next_episode: Option<u32>,
    #[serde(default)]
    relations: Vec<(String, u32, Option<String>, Option<String>)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureMapping {
    episode_count: Option<u32>,
    episodes: HashMap<String, FixtureEpisode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureEpisode {
    episode_number: Option<u32>,
    absolute_episode_number: Option<u32>,
    airdate: Option<String>,
}

pub struct Data {
    pub collection: Vec<AnimeId>,
    pub anime: HashMap<AnimeId, Anime>,
    pub mappings: HashMap<AnimeId, EpisodeMapping>,
}

fn to_anime(m: FixtureMedia) -> Anime {
    let rel = |s: &str| {
        serde_json::from_value::<RelationType>(serde_json::Value::String(s.to_owned()))
            .unwrap_or(RelationType::Other)
    };
    Anime {
        id: AnimeId(m.id),
        titles: Titles {
            romaji: m.romaji.unwrap_or_default(),
            english: m.english.unwrap_or_default(),
            native: m.native.unwrap_or_default(),
            user_preferred: m.user_preferred.unwrap_or_default(),
        },
        synonyms: m.synonyms,
        format: m.format.as_deref().and_then(MediaFormat::from_anilist),
        status: m.status.as_deref().and_then(AiringStatus::from_anilist),
        episodes: m.episodes,
        start_date: FuzzyDate {
            year: m.start_date[0].unwrap_or(0),
            month: m.start_date[1].unwrap_or(0) as u8,
            day: m.start_date[2].unwrap_or(0) as u8,
        },
        next_airing: m.next_episode.map(|episode| NextAiring {
            episode,
            airing_at: 0,
        }),
        relations: m
            .relations
            .into_iter()
            .map(|(t, id, f, s)| Relation {
                relation_type: rel(&t),
                id: AnimeId(id),
                format: f.as_deref().and_then(MediaFormat::from_anilist),
                status: s.as_deref().and_then(AiringStatus::from_anilist),
                title: String::new(),
            })
            .collect(),
        ..Anime::default()
    }
}

pub static DATA: LazyLock<Data> = LazyLock::new(|| {
    let f: Fixture = serde_json::from_str(include_str!("../fixtures/anilist.json")).unwrap();
    let z: HashMap<String, FixtureMapping> =
        serde_json::from_str(include_str!("../fixtures/anizip.json")).unwrap();
    let anime = f
        .media
        .into_iter()
        .map(|m| (AnimeId(m.id), to_anime(m)))
        .collect();
    let mappings = z
        .into_iter()
        .map(|(id, m)| {
            let first = m.episodes.get("1").map(|e| FirstEpisode {
                episode_number: e.episode_number.unwrap_or(0),
                absolute_episode_number: e.absolute_episode_number.unwrap_or(0),
                air_date: e.airdate.clone(),
            });
            let specials = m
                .episodes
                .keys()
                .filter_map(|k| k.strip_prefix('S')?.parse().ok())
                .collect();
            (
                AnimeId(id.parse().unwrap()),
                EpisodeMapping {
                    main_episode_count: m.episode_count.unwrap_or(0),
                    first_episode: first,
                    specials,
                },
            )
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    let collection = f
        .collection
        .into_iter()
        .map(AnimeId)
        .filter(|id| seen.insert(*id))
        .collect();
    Data {
        collection,
        anime,
        mappings,
    }
});

impl Data {
    /// Container over a collection (given order) plus its one-hop relations.
    pub fn container(&self, collection: &[AnimeId]) -> MediaContainer {
        let coll: Vec<&Anime> = collection.iter().map(|id| &self.anime[id]).collect();
        MediaContainer::new(
            candidate_ids(coll)
                .into_iter()
                .filter_map(|id| self.anime.get(&id))
                .map(|a| MatchMedia::from_anime(a, None, 0)),
        )
    }

    /// Container over every collection id of the fixture.
    pub fn full_container(&self) -> MediaContainer {
        self.container(&self.collection)
    }
}

impl EpisodeData for Data {
    fn mapping(&self, id: AnimeId) -> Option<EpisodeMapping> {
        self.mappings.get(&id).cloned()
    }

    fn media_tree(&self, id: AnimeId) -> Option<Vec<TreeMedia>> {
        let root = self.anime.get(&id)?;
        Some(walk_media_tree(root, |i| self.anime.get(&i)).nodes)
    }
}

pub fn files(paths: &[&str]) -> Vec<LocalFile> {
    paths
        .iter()
        .map(|p| LocalFile::new(p, &[LIBRARY]))
        .collect()
}
