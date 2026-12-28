//! AniList JSON -> seiton-core types (SYNC-05).
//!
//! Parsing is tolerant: every field is optional, unknown enum values become `None`, and null
//! array items are dropped. Only a missing media id makes an item unusable.

use crate::types::{AiringEntry, ExternalLink, MediaDetails, Page, Viewer};
use crate::{Error, Result};
use seiton_core::{
    Anime, AnimeId, EntryId, FuzzyDate, ListEntry, ListStatus, MediaFormat, NextAiring, Relation,
    RelationType, ScoreFormat, SeasonName, Tag, Titles, Trailer,
};
use serde::Deserialize;
use serde_json::Value;

fn de<T: for<'de> Deserialize<'de>>(v: &Value) -> Result<T> {
    T::deserialize(v).map_err(|e| Error::Parse(e.to_string()))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DateDto {
    year: Option<i64>,
    month: Option<i64>,
    day: Option<i64>,
}

impl From<DateDto> for FuzzyDate {
    fn from(d: DateDto) -> Self {
        let clamp = |v: Option<i64>, max: i64| v.filter(|n| (0..=max).contains(n)).unwrap_or(0);
        FuzzyDate::new(
            clamp(d.year, i64::from(u16::MAX)) as u16,
            clamp(d.month, 12) as u8,
            clamp(d.day, 31) as u8,
        )
    }
}

fn date(d: Option<DateDto>) -> FuzzyDate {
    d.map(Into::into).unwrap_or_default()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TitleDto {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
    #[serde(rename = "userPreferred")]
    user_preferred: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TagDto {
    name: Option<String>,
    #[serde(rename = "isMediaSpoiler")]
    is_spoiler: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StudioNode {
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StudioEdge {
    #[serde(rename = "isMain")]
    is_main: Option<bool>,
    node: Option<StudioNode>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StudiosDto {
    edges: Vec<Option<StudioEdge>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CoverDto {
    #[serde(rename = "extraLarge")]
    extra_large: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TrailerDto {
    id: Option<String>,
    site: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NextAiringDto {
    #[serde(rename = "airingAt")]
    airing_at: Option<i64>,
    episode: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RelNode {
    id: Option<u32>,
    #[serde(rename = "type")]
    kind: Option<String>,
    format: Option<String>,
    status: Option<String>,
    title: Option<TitleDto>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RelEdge {
    #[serde(rename = "relationType")]
    relation_type: Option<String>,
    node: Option<RelNode>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RelationsDto {
    edges: Vec<Option<RelEdge>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LinkDto {
    site: Option<String>,
    url: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct MediaDto {
    id: Option<u32>,
    #[serde(rename = "idMal")]
    id_mal: Option<u32>,
    title: Option<TitleDto>,
    synonyms: Vec<Option<String>>,
    format: Option<String>,
    status: Option<String>,
    episodes: Option<u32>,
    duration: Option<u32>,
    season: Option<String>,
    #[serde(rename = "seasonYear")]
    season_year: Option<u16>,
    #[serde(rename = "startDate")]
    start_date: Option<DateDto>,
    #[serde(rename = "endDate")]
    end_date: Option<DateDto>,
    genres: Vec<Option<String>>,
    tags: Vec<Option<TagDto>>,
    studios: Option<StudiosDto>,
    description: Option<String>,
    #[serde(rename = "countryOfOrigin")]
    country_of_origin: Option<String>,
    #[serde(rename = "coverImage")]
    cover_image: Option<CoverDto>,
    #[serde(rename = "bannerImage")]
    banner_image: Option<String>,
    #[serde(rename = "averageScore")]
    average_score: Option<u32>,
    #[serde(rename = "meanScore")]
    mean_score: Option<u32>,
    popularity: Option<u32>,
    #[serde(rename = "isAdult")]
    is_adult: Option<bool>,
    trailer: Option<TrailerDto>,
    #[serde(rename = "nextAiringEpisode")]
    next_airing: Option<NextAiringDto>,
    relations: Option<RelationsDto>,
    #[serde(rename = "siteUrl")]
    site_url: Option<String>,
    #[serde(rename = "externalLinks")]
    external_links: Vec<Option<LinkDto>>,
}

fn nonempty(s: Option<String>) -> Option<String> {
    s.filter(|s| !s.trim().is_empty())
}

fn score_u8(v: Option<u32>) -> Option<u8> {
    v.filter(|&n| n > 0).map(|n| n.min(100) as u8)
}

impl MediaDto {
    pub(crate) fn into_anime(self, now_unix: i64) -> Option<Anime> {
        let id = self.id.filter(|&i| i != 0)?;
        let t = self.title.unwrap_or_default();
        let is_jp = self.country_of_origin.as_deref() == Some("JP");
        let native = nonempty(t.native);

        // Taiga: native title is the Japanese title only for JP-origin shows, otherwise it is
        // demoted to a synonym (it is then in the matching pool without polluting "native").
        let mut synonyms: Vec<String> = Vec::new();
        let mut push_syn = |s: String| {
            if !synonyms.contains(&s) {
                synonyms.push(s);
            }
        };
        let native_title = match native {
            Some(n) if is_jp => n,
            Some(n) => {
                push_syn(n);
                String::new()
            }
            None => String::new(),
        };
        for s in self
            .synonyms
            .into_iter()
            .flatten()
            .filter_map(|s| nonempty(Some(s)))
        {
            push_syn(s);
        }

        let mut studios = Vec::new();
        let mut producers = Vec::new();
        for edge in self.studios.unwrap_or_default().edges.into_iter().flatten() {
            let Some(name) = nonempty(edge.node.and_then(|n| n.name)) else {
                continue;
            };
            if edge.is_main.unwrap_or(false) {
                studios.push(name);
            } else {
                producers.push(name);
            }
        }

        let relations = self
            .relations
            .unwrap_or_default()
            .edges
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let node = e.node?;
                // Manga/novel nodes live in a different id space.
                if node.kind.as_deref().is_some_and(|k| k != "ANIME") {
                    return None;
                }
                let rel = e.relation_type.as_deref().map_or(RelationType::Other, |s| {
                    de::<RelationType>(&Value::String(s.to_owned())).unwrap_or(RelationType::Other)
                });
                Some(Relation {
                    relation_type: rel,
                    id: AnimeId(node.id.filter(|&i| i != 0)?),
                    format: node.format.as_deref().and_then(MediaFormat::from_anilist),
                    status: node
                        .status
                        .as_deref()
                        .and_then(seiton_core::AiringStatus::from_anilist),
                    title: node
                        .title
                        .and_then(|t| nonempty(t.user_preferred))
                        .unwrap_or_default(),
                })
            })
            .collect();

        let trailer = self.trailer.and_then(|t| {
            Some(Trailer {
                id: nonempty(t.id)?,
                site: nonempty(t.site)?,
            })
        });

        let next_airing = self.next_airing.and_then(|n| {
            Some(NextAiring {
                episode: u32::try_from(n.episode?).ok()?,
                airing_at: n.airing_at?,
            })
        });

        Some(Anime {
            id: AnimeId(id),
            id_mal: self.id_mal.filter(|&m| m != 0),
            titles: Titles {
                romaji: t.romaji.unwrap_or_default(),
                english: t.english.unwrap_or_default(),
                native: native_title,
                user_preferred: t.user_preferred.unwrap_or_default(),
            },
            synonyms,
            format: self.format.as_deref().and_then(MediaFormat::from_anilist),
            status: self
                .status
                .as_deref()
                .and_then(seiton_core::AiringStatus::from_anilist),
            episodes: self.episodes.filter(|&n| n > 0),
            duration: self.duration.filter(|&n| n > 0),
            season: self.season.as_deref().and_then(SeasonName::from_anilist),
            season_year: self.season_year.filter(|&y| y > 0),
            start_date: date(self.start_date),
            end_date: date(self.end_date),
            genres: self
                .genres
                .into_iter()
                .flatten()
                .filter(|g| !g.is_empty())
                .collect(),
            tags: self
                .tags
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    Some(Tag {
                        name: nonempty(t.name)?,
                        is_spoiler: t.is_spoiler.unwrap_or(false),
                    })
                })
                .collect(),
            studios,
            producers,
            description: self.description.unwrap_or_default(),
            cover_url: nonempty(self.cover_image.and_then(|c| c.extra_large)),
            banner_url: nonempty(self.banner_image),
            mean_score: score_u8(self.mean_score),
            average_score: score_u8(self.average_score),
            popularity: self.popularity,
            is_adult: self.is_adult.unwrap_or(false),
            country_of_origin: nonempty(self.country_of_origin),
            trailer,
            next_airing,
            relations,
            site_url: nonempty(self.site_url),
            fetched_at: now_unix,
        })
    }

    fn links(&self) -> Vec<ExternalLink> {
        self.external_links
            .iter()
            .flatten()
            .filter_map(|l| {
                Some(ExternalLink {
                    site: nonempty(l.site.clone())?,
                    url: nonempty(l.url.clone())?,
                    kind: l.kind.clone().unwrap_or_default(),
                })
            })
            .collect()
    }
}

/// Convert one `Media` JSON object.
pub fn parse_media(v: &Value, now_unix: i64) -> Option<Anime> {
    de::<MediaDto>(v).ok()?.into_anime(now_unix)
}

/// `data` of the `Media` query.
pub fn parse_media_details(data: &Value, now_unix: i64) -> Result<MediaDetails> {
    let m = data
        .get("Media")
        .filter(|m| !m.is_null())
        .ok_or(Error::NotFound)?;
    let dto: MediaDto = de(m)?;
    let external_links = dto.links();
    let anime = dto
        .into_anime(now_unix)
        .ok_or_else(|| Error::Parse("media has no id".into()))?;
    Ok(MediaDetails {
        anime,
        external_links,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListDto {
    id: Option<u64>,
    status: Option<String>,
    score: Option<f64>,
    progress: Option<u32>,
    repeat: Option<u32>,
    private: Option<bool>,
    notes: Option<String>,
    #[serde(rename = "startedAt")]
    started_at: Option<DateDto>,
    #[serde(rename = "completedAt")]
    completed_at: Option<DateDto>,
    #[serde(rename = "updatedAt")]
    updated_at: Option<i64>,
    media: Option<MediaIdDto>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MediaIdDto {
    id: Option<u32>,
}

/// Convert a `MediaList` object (`media.id` supplies the anime id unless `fallback_media` is
/// given). Unknown statuses are treated as Planning.
pub fn parse_list_entry(v: &Value, fallback_media: Option<AnimeId>) -> Option<ListEntry> {
    let d: ListDto = de(v).ok()?;
    let anime_id = d
        .media
        .and_then(|m| m.id)
        .map(AnimeId)
        .or(fallback_media)
        .filter(|a| a.0 != 0)?;
    let mut e = ListEntry::new(anime_id);
    e.remote_id = d.id.filter(|&i| i != 0).map(EntryId);
    e.status = d
        .status
        .as_deref()
        .and_then(ListStatus::from_anilist)
        .unwrap_or(ListStatus::Planning);
    e.progress = d.progress.unwrap_or(0);
    e.score = d.score.map_or(0, |s| s.round().clamp(0.0, 100.0) as u8);
    e.repeat = d.repeat.unwrap_or(0);
    e.started_at = date(d.started_at);
    e.completed_at = date(d.completed_at);
    e.notes = d.notes.unwrap_or_default();
    e.private = d.private.unwrap_or(false);
    e.updated_at = d.updated_at.unwrap_or(0);
    Some(e)
}

/// One list row: the entry plus its media.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub entry: ListEntry,
    pub anime: Anime,
}

/// Result of one `MediaListCollection` chunk.
pub struct ListChunk {
    pub items: Vec<ListItem>,
    pub has_next_chunk: bool,
}

/// `data` of `MediaListCollection`, one item per anime. Custom lists come last: they repeat
/// entries, but one "hidden from status lists" is only there (#429).
pub fn parse_list_collection(data: &Value, now_unix: i64) -> Result<ListChunk> {
    let coll = data
        .get("MediaListCollection")
        .filter(|c| !c.is_null())
        .ok_or_else(|| Error::Parse("missing MediaListCollection".into()))?;
    let mut items: Vec<ListItem> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let is_custom = |list: &&Value| {
        let custom = list.get("isCustomList").and_then(Value::as_bool);
        custom.unwrap_or(false)
    };
    let lists = coll.get("lists").and_then(Value::as_array);
    let (custom, status): (Vec<&Value>, Vec<&Value>) =
        lists.into_iter().flatten().partition(is_custom);
    for list in status.into_iter().chain(custom) {
        for e in list
            .get("entries")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(entry) = parse_list_entry(e, None) else {
                continue;
            };
            let Some(anime) = e.get("media").and_then(|m| parse_media(m, now_unix)) else {
                continue;
            };
            if seen.insert(entry.anime_id) {
                items.push(ListItem { entry, anime });
            }
        }
    }
    Ok(ListChunk {
        items,
        has_next_chunk: coll
            .get("hasNextChunk")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// `data` of the `Viewer` query.
pub fn parse_viewer(data: &Value) -> Result<Viewer> {
    let v = data
        .get("Viewer")
        .filter(|v| !v.is_null())
        .ok_or_else(|| Error::Parse("missing Viewer".into()))?;
    let id = v
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::Parse("Viewer.id".into()))?;
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let avatar = v.get("avatar");
    let avatar_url = ["large", "medium"]
        .iter()
        .find_map(|k| avatar.and_then(|a| a.get(*k)).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let score_format = v
        .pointer("/mediaListOptions/scoreFormat")
        .and_then(Value::as_str)
        .map_or(ScoreFormat::Point100, ScoreFormat::parse_or_default);
    Ok(Viewer {
        id,
        name,
        avatar_url,
        score_format,
    })
}

/// `data` of the `SearchMedia` query.
pub fn parse_search_page(data: &Value, now_unix: i64) -> Result<Page<Anime>> {
    let page = data
        .get("Page")
        .filter(|p| !p.is_null())
        .ok_or_else(|| Error::Parse("missing Page".into()))?;
    let items = page
        .get("media")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Parse("missing Page.media".into()))?
        .iter()
        .filter_map(|m| parse_media(m, now_unix))
        .collect();
    Ok(page_info(page, items))
}

fn page_info<T>(page: &Value, items: Vec<T>) -> Page<T> {
    let info = page.get("pageInfo");
    Page {
        items,
        current_page: info
            .and_then(|i| i.get("currentPage"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32,
        has_next_page: info
            .and_then(|i| i.get("hasNextPage"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        total: info
            .and_then(|i| i.get("total"))
            .and_then(Value::as_u64)
            .map(|t| t as u32),
    }
}

/// `data` of the `AiringSchedule` query.
pub fn parse_airing_page(data: &Value, now_unix: i64) -> Result<Page<AiringEntry>> {
    let page = data
        .get("Page")
        .filter(|p| !p.is_null())
        .ok_or_else(|| Error::Parse("missing Page".into()))?;
    let items = page
        .get("airingSchedules")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Parse("missing Page.airingSchedules".into()))?
        .iter()
        .filter_map(|s| {
            let anime = s.get("media").and_then(|m| parse_media(m, now_unix));
            let media_id = s
                .get("mediaId")
                .and_then(Value::as_u64)
                .and_then(|i| u32::try_from(i).ok())
                .or_else(|| anime.as_ref().map(|a| a.id.0))
                .filter(|&i| i != 0)?;
            Some(AiringEntry {
                id: s.get("id").and_then(Value::as_u64).unwrap_or(0),
                media_id: AnimeId(media_id),
                episode: u32::try_from(s.get("episode").and_then(Value::as_i64)?).ok()?,
                airing_at: s.get("airingAt").and_then(Value::as_i64)?,
                anime,
            })
        })
        .collect();
    Ok(page_info(page, items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_700_000_000;

    fn media_json() -> Value {
        json!({
          "id": 154587, "idMal": 52991,
          "title": {"romaji": "Sousou no Frieren", "english": "Frieren: Beyond Journey's End",
                    "native": "葬送のフリーレン", "userPreferred": "Sousou no Frieren"},
          "synonyms": ["Frieren at the Funeral", null, ""],
          "format": "TV", "status": "FINISHED", "episodes": 28, "duration": 24,
          "season": "FALL", "seasonYear": 2023,
          "startDate": {"year": 2023, "month": 9, "day": 29}, "endDate": {"year": 2024, "month": 3, "day": 22},
          "genres": ["Adventure", "Drama", "Fantasy"],
          "tags": [{"name": "Elf", "isMediaSpoiler": false}, {"name": "Death", "isMediaSpoiler": true}],
          "studios": {"edges": [
              {"isMain": true, "node": {"name": "MADHOUSE"}},
              {"isMain": false, "node": {"name": "Aniplex"}},
              {"isMain": false, "node": {"name": "Shogakukan"}}]},
          "description": "The adventure is over<br>but life goes on.",
          "countryOfOrigin": "JP",
          "coverImage": {"extraLarge": "https://s4.anilist.co/file/cover.jpg"},
          "bannerImage": "https://s4.anilist.co/file/banner.jpg",
          "averageScore": 91, "meanScore": 90, "popularity": 250000, "isAdult": false,
          "trailer": {"id": "qgYD3vMHVZo", "site": "youtube"},
          "nextAiringEpisode": null,
          "relations": {"edges": [
              {"relationType": "ADAPTATION", "node": {"id": 118586, "type": "MANGA", "format": "MANGA", "status": "RELEASING"}},
              {"relationType": "SEQUEL", "node": {"id": 182255, "type": "ANIME", "format": "TV", "status": "NOT_YET_RELEASED", "title": {"userPreferred": "Sousou no Frieren 2nd Season"}}},
              {"relationType": "WEIRD_NEW", "node": {"id": 5, "type": "ANIME", "format": "SOMETHING", "status": "FINISHED"}}]},
          "siteUrl": "https://anilist.co/anime/154587", "updatedAt": 1699999999
        })
    }

    #[test]
    fn maps_full_media() {
        let a = parse_media(&media_json(), NOW).unwrap();
        assert_eq!(a.id, AnimeId(154587));
        assert_eq!(a.id_mal, Some(52991));
        assert_eq!(a.titles.romaji, "Sousou no Frieren");
        assert_eq!(a.titles.native, "葬送のフリーレン");
        assert_eq!(a.synonyms, vec!["Frieren at the Funeral"]);
        assert_eq!(a.format, Some(MediaFormat::Tv));
        assert_eq!(a.status, Some(seiton_core::AiringStatus::Finished));
        assert_eq!((a.episodes, a.duration), (Some(28), Some(24)));
        assert_eq!(a.season, Some(SeasonName::Fall));
        assert_eq!(a.season_year, Some(2023));
        assert_eq!(a.start_date, FuzzyDate::new(2023, 9, 29));
        assert_eq!(a.studios, vec!["MADHOUSE"]);
        assert_eq!(a.producers, vec!["Aniplex", "Shogakukan"]);
        assert_eq!(a.tags.len(), 2);
        assert_eq!(a.visible_tags().count(), 1);
        assert_eq!(a.average_score, Some(91));
        assert_eq!(a.mean_score, Some(90));
        assert_eq!(a.youtube_trailer_id(), Some("qgYD3vMHVZo"));
        assert_eq!(a.next_airing, None);
        assert_eq!(a.fetched_at, NOW);
        assert_eq!(a.description, "The adventure is over<br>but life goes on.");
        assert_eq!(
            a.cover_url.as_deref(),
            Some("https://s4.anilist.co/file/cover.jpg")
        );
        // Manga adaptation edge is dropped (separate id space); unknown enums degrade.
        assert_eq!(a.relations.len(), 2);
        assert_eq!(a.relations[0].relation_type, RelationType::Sequel);
        assert_eq!(
            a.relations[0].status,
            Some(seiton_core::AiringStatus::NotYetReleased)
        );
        assert_eq!(a.relations[0].title, "Sousou no Frieren 2nd Season");
        assert_eq!(a.relations[1].relation_type, RelationType::Other);
        assert_eq!(a.relations[1].title, "");
        assert_eq!(a.relations[1].format, None);
    }

    #[test]
    fn non_jp_native_becomes_synonym() {
        let mut m = media_json();
        m["countryOfOrigin"] = json!("CN");
        m["title"]["native"] = json!("Native CN");
        let a = parse_media(&m, NOW).unwrap();
        assert_eq!(a.titles.native, "");
        assert_eq!(a.synonyms, vec!["Native CN", "Frieren at the Funeral"]);
        assert!(a.all_titles().any(|t| t == "Native CN"));
    }

    #[test]
    fn nulls_and_zeroes_are_absent() {
        let m = json!({"id": 9, "title": {"romaji": "X", "english": null, "native": null},
            "episodes": null, "duration": 0, "averageScore": null, "startDate": {"year": 2020, "month": null, "day": null},
            "nextAiringEpisode": {"airingAt": 1700100000, "episode": 5}, "trailer": {"id": null, "site": null}});
        let a = parse_media(&m, NOW).unwrap();
        assert_eq!(a.episodes, None);
        assert_eq!(a.duration, None);
        assert_eq!(a.average_score, None);
        assert_eq!(a.start_date, FuzzyDate::new(2020, 0, 0));
        assert_eq!(
            a.next_airing,
            Some(NextAiring {
                episode: 5,
                airing_at: 1_700_100_000
            })
        );
        assert_eq!(a.current_episode_count(), Some(4));
        assert!(a.trailer.is_none());
        assert!(parse_media(&json!({"title": {}}), NOW).is_none());
    }

    #[test]
    fn list_entry_status_mapping() {
        let mk = |s: &str| {
            parse_list_entry(
                &json!({"id": 77, "status": s, "score": 85.0, "progress": 3, "repeat": 1, "private": true,
                    "notes": null, "startedAt": {"year": 2024, "month": 1, "day": 5},
                    "completedAt": {"year": null, "month": null, "day": null}, "updatedAt": 1700000000,
                    "media": {"id": 42}}),
                None,
            )
            .unwrap()
        };
        assert_eq!(mk("CURRENT").status, ListStatus::Current);
        assert_eq!(mk("REPEATING").status, ListStatus::Repeating);
        assert!(mk("REPEATING").is_rewatching());
        assert_eq!(mk("PAUSED").status, ListStatus::Paused);
        assert_eq!(mk("DROPPED").status, ListStatus::Dropped);
        assert_eq!(mk("COMPLETED").status, ListStatus::Completed);
        assert_eq!(mk("PLANNING").status, ListStatus::Planning);
        let e = mk("CURRENT");
        assert_eq!(e.anime_id, AnimeId(42));
        assert_eq!(e.remote_id, Some(EntryId(77)));
        assert_eq!((e.progress, e.score, e.repeat), (3, 85, 1));
        assert!(e.private);
        assert_eq!(e.notes, "");
        assert_eq!(e.started_at, FuzzyDate::new(2024, 1, 5));
        assert!(e.completed_at.is_empty());
        assert_eq!(e.updated_at, 1_700_000_000);
    }

    #[test]
    fn collection_reads_custom_lists_last_and_skips_dupes() {
        let entry = |id: u64, media: u32| {
            json!({"id": id, "status": "CURRENT", "score": 0, "progress": 1, "repeat": 0, "private": false,
                "notes": "", "startedAt": {}, "completedAt": {}, "updatedAt": 5,
                "media": {"id": media, "title": {"romaji": format!("T{media}")}, "countryOfOrigin": "JP"}})
        };
        let data = json!({"MediaListCollection": {"hasNextChunk": true, "lists": [
            {"isCustomList": false, "entries": [entry(1, 10), entry(2, 11)]},
            {"isCustomList": true, "entries": [entry(3, 12), entry(5, 13)]},
            {"isCustomList": false, "entries": [entry(4, 10), entry(5, 13)]}]}});
        let c = parse_list_collection(&data, NOW).unwrap();
        assert!(c.has_next_chunk);
        let ids: Vec<u32> = c.items.iter().map(|i| i.entry.anime_id.0).collect();
        assert_eq!(ids, vec![10, 11, 13, 12]);
        assert_eq!(c.items[1].anime.titles.romaji, "T11");
    }

    #[test]
    fn viewer_and_score_format() {
        let v = parse_viewer(&json!({"Viewer": {"id": 5, "name": "zed",
            "avatar": {"large": "https://a/l.png", "medium": "https://a/m.png"},
            "mediaListOptions": {"scoreFormat": "POINT_10_DECIMAL"}}}))
        .unwrap();
        assert_eq!((v.id, v.name.as_str()), (5, "zed"));
        assert_eq!(v.avatar_url.as_deref(), Some("https://a/l.png"));
        assert_eq!(v.score_format, ScoreFormat::Point10Decimal);
        let v = parse_viewer(
            &json!({"Viewer": {"id": 5, "name": "z", "mediaListOptions": {"scoreFormat": "WAT"}}}),
        )
        .unwrap();
        assert_eq!(v.score_format, ScoreFormat::Point100);
        assert!(v.avatar_url.is_none());
    }

    #[test]
    fn details_have_links_and_not_found() {
        let mut m = media_json();
        m["externalLinks"] = json!([{"site": "Crunchyroll", "url": "https://cr/x", "type": "STREAMING"}, {"site": null, "url": "u"}]);
        let d = parse_media_details(&json!({"Media": m}), NOW).unwrap();
        assert_eq!(d.external_links.len(), 1);
        assert_eq!(d.external_links[0].kind, "STREAMING");
        assert_eq!(d.anime.id, AnimeId(154587));
        assert_eq!(
            parse_media_details(&json!({"Media": null}), NOW).unwrap_err(),
            Error::NotFound
        );
    }

    #[test]
    fn search_and_airing_pages() {
        let data = json!({"Page": {"pageInfo": {"total": 120, "currentPage": 2, "hasNextPage": true},
            "media": [media_json(), {"title": {}}]}});
        let p = parse_search_page(&data, NOW).unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(
            (p.current_page, p.has_next_page, p.total),
            (2, true, Some(120))
        );

        let data = json!({"Page": {"pageInfo": {"currentPage": 1, "hasNextPage": false},
            "airingSchedules": [
              {"id": 1, "airingAt": 1700000500, "episode": 6, "mediaId": 42,
               "media": {"id": 42, "title": {"romaji": "Card"}, "countryOfOrigin": "JP"}},
              {"id": 2, "airingAt": 1700000900, "episode": 7, "mediaId": 43},
              {"id": 3, "airingAt": null, "episode": 7, "mediaId": 44}]}});
        let p = parse_airing_page(&data, NOW).unwrap();
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[0].media_id, AnimeId(42));
        assert_eq!(p.items[0].anime.as_ref().unwrap().titles.romaji, "Card");
        assert!(p.items[1].anime.is_none());
        assert_eq!(p.items[1].airing_at, 1_700_000_900);
    }
}
