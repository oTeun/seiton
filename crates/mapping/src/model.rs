//! AniZip-shaped mapping model (same shape as Seanime's `anizip.Media`).

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

/// Accept a number, a numeric string or null as `Option<u32>`; anything else becomes `None`.
fn lenient_u32<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

/// Accept a string, number or null as `Option<String>` (empty string is `None`).
fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::String(s) if !s.is_empty() => Some(s),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// Language code -> title, keeping only strings: AniZip sends `"en": null` for episodes that
/// have not aired, which would otherwise fail the whole document (#143).
fn lenient_titles<'de, D: Deserializer<'de>>(d: D) -> Result<HashMap<String, String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Object(m) => m
            .into_iter()
            .filter_map(|(k, v)| match v {
                serde_json::Value::String(s) => Some((k, s)),
                _ => None,
            })
            .collect(),
        _ => HashMap::new(),
    })
}

/// Episodes by key, skipping entries that do not parse so one malformed episode keeps the rest.
fn lenient_episodes<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<HashMap<String, EpisodeMeta>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Object(m) => m
            .into_iter()
            .filter_map(|(k, v)| {
                serde_json::from_value::<EpisodeMeta>(v)
                    .ok()
                    .map(|e| (k, e))
            })
            .collect(),
        _ => HashMap::new(),
    })
}

/// Like [`lenient_u32`] but defaulting to 0 (episode numbers).
fn lenient_u32_or_zero<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    lenient_u32(d).map(Option::unwrap_or_default)
}

/// Cross-service ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mappings {
    #[serde(deserialize_with = "lenient_u32")]
    pub anidb_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub anilist_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub mal_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub kitsu_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub thetvdb_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub anisearch_id: Option<u32>,
    #[serde(deserialize_with = "lenient_u32")]
    pub livechart_id: Option<u32>,
    #[serde(deserialize_with = "lenient_string")]
    pub animeplanet_id: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub notifymoe_id: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub imdb_id: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub themoviedb_id: Option<String>,
    /// AniZip's `type` (e.g. "TV").
    #[serde(rename = "type", deserialize_with = "lenient_string")]
    pub kind: Option<String>,
}

/// One episode entry. Keys in [`AnimeMapping::episodes`] are AniDB episode strings: "1".."N" for
/// main episodes, "S1".. for specials, also "C1", "T1", "O1"...
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EpisodeMeta {
    #[serde(rename = "episode", deserialize_with = "lenient_string")]
    pub key: Option<String>,
    #[serde(rename = "episodeNumber", deserialize_with = "lenient_u32_or_zero")]
    pub episode_number: u32,
    #[serde(
        rename = "absoluteEpisodeNumber",
        deserialize_with = "lenient_u32_or_zero"
    )]
    pub absolute_episode_number: u32,
    #[serde(rename = "seasonNumber", deserialize_with = "lenient_u32_or_zero")]
    pub season_number: u32,
    /// Language code ("en", "x-jat", "ja"...) -> title.
    #[serde(deserialize_with = "lenient_titles")]
    pub title: HashMap<String, String>,
    /// `YYYY-MM-DD`.
    #[serde(rename = "airdate", deserialize_with = "lenient_string")]
    pub air_date: Option<String>,
    /// Minutes.
    #[serde(deserialize_with = "lenient_u32_or_zero")]
    pub length: u32,
    #[serde(deserialize_with = "lenient_u32_or_zero")]
    pub runtime: u32,
    #[serde(rename = "anidbEid", deserialize_with = "lenient_u32_or_zero")]
    pub anidb_eid: u32,
    #[serde(rename = "tvdbEid", deserialize_with = "lenient_u32_or_zero")]
    pub tvdb_id: u32,
    #[serde(deserialize_with = "lenient_string")]
    pub summary: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub overview: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub image: Option<String>,
    #[serde(deserialize_with = "lenient_string")]
    pub rating: Option<String>,
}

impl EpisodeMeta {
    /// English title, else the romanized one, else any.
    pub fn best_title(&self) -> Option<&str> {
        ["en", "x-jat", "ja"]
            .iter()
            .find_map(|k| self.title.get(*k))
            .or_else(|| self.title.values().next())
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    /// Summary, falling back to overview.
    pub fn description(&self) -> Option<&str> {
        self.summary.as_deref().or(self.overview.as_deref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimeMapping {
    #[serde(deserialize_with = "lenient_titles")]
    pub titles: HashMap<String, String>,
    pub mappings: Mappings,
    #[serde(deserialize_with = "lenient_episodes")]
    pub episodes: HashMap<String, EpisodeMeta>,
    #[serde(rename = "episodeCount", deserialize_with = "lenient_u32_or_zero")]
    pub episode_count: u32,
    #[serde(rename = "specialCount", deserialize_with = "lenient_u32_or_zero")]
    pub special_count: u32,
}

impl AnimeMapping {
    /// Parse a stored/raw AniZip JSON document.
    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }

    /// Absolute-numbering offset of this entry: `episodes["1"].absolute_episode_number - 1`,
    /// or 0 if episode 1 is missing or has no absolute number (Seanime `GetOffset`).
    pub fn offset(&self) -> u32 {
        match self.episodes.get("1") {
            Some(e) if e.absolute_episode_number > 0 => e.absolute_episode_number - 1,
            _ => 0,
        }
    }

    /// Number of main episodes (Seanime `GetMainEpisodeCount` = `episodeCount`).
    pub fn main_episode_count(&self) -> u32 {
        self.episode_count
    }

    /// Main episode by relative number.
    pub fn episode(&self, number: u32) -> Option<&EpisodeMeta> {
        self.episodes.get(&number.to_string())
    }

    /// Special by number ("S1").
    pub fn special(&self, number: u32) -> Option<&EpisodeMeta> {
        self.episodes.get(&format!("S{number}"))
    }

    /// Main episodes sorted by episode number.
    pub fn main_episodes(&self) -> Vec<(u32, &EpisodeMeta)> {
        let mut v: Vec<(u32, &EpisodeMeta)> = self
            .episodes
            .iter()
            .filter_map(|(k, e)| k.parse::<u32>().ok().map(|n| (n, e)))
            .collect();
        v.sort_by_key(|(n, _)| *n);
        v
    }

    /// True when the document carries no usable data.
    pub fn is_empty(&self) -> bool {
        self.episodes.is_empty() && self.episode_count == 0 && self.mappings == Mappings::default()
    }

    /// Fill what this refetch lacks from the copy fetched before. AniZip sometimes answers
    /// with only its AniDB half (no TVDB id, episodes without stills or numbering); taking
    /// that as is would drop stills the cards already showed. Values this copy has win.
    pub fn keep_known(&mut self, old: &AnimeMapping) {
        let m = &mut self.mappings;
        m.thetvdb_id = m.thetvdb_id.or(old.mappings.thetvdb_id);
        m.themoviedb_id = m
            .themoviedb_id
            .take()
            .or(old.mappings.themoviedb_id.clone());
        m.imdb_id = m.imdb_id.take().or(old.mappings.imdb_id.clone());
        for (key, was) in &old.episodes {
            let Some(e) = self.episodes.get_mut(key) else {
                self.episodes.insert(key.clone(), was.clone());
                continue;
            };
            fill(&mut e.image, &was.image);
            fill(&mut e.overview, &was.overview);
            fill(&mut e.summary, &was.summary);
            fill(&mut e.air_date, &was.air_date);
            if e.title.values().all(String::is_empty) {
                e.title.clone_from(&was.title);
            }
            for (now, then) in [
                (&mut e.tvdb_id, was.tvdb_id),
                (&mut e.episode_number, was.episode_number),
                (&mut e.absolute_episode_number, was.absolute_episode_number),
                (&mut e.season_number, was.season_number),
                (&mut e.runtime, was.runtime),
            ] {
                if *now == 0 {
                    *now = then;
                }
            }
        }
        self.episode_count = self.episode_count.max(old.episode_count);
        self.special_count = self.special_count.max(old.special_count);
    }
}

/// An empty or missing text takes the earlier one.
fn fill(now: &mut Option<String>, then: &Option<String>) {
    if now.as_deref().is_none_or(str::is_empty) {
        now.clone_from(then);
    }
}
