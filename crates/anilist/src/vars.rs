//! GraphQL variable builders (pure, unit-tested).

use seiton_core::query::{AnimeQuery, SortKey as QueryKey};
use seiton_core::{AiringStatus, AnimeId, EntryId, EntryPatch, FuzzyDate, MediaFormat, SeasonName};
use serde_json::{Map, Value, json};

fn fuzzy(d: &FuzzyDate) -> Value {
    let (y, m, day) = d.to_parts();
    // Nulls clear the date on AniList.
    json!({ "year": y, "month": m, "day": day })
}

/// Variables for `SaveMediaListEntry`: only fields present in `patch` are sent (Taiga dirty
/// semantics). `id` is included when the server-side entry id is known; otherwise AniList
/// creates/updates by `mediaId`. Score goes as `scoreRaw` 0-100.
pub fn save_entry_variables(
    media_id: AnimeId,
    remote_id: Option<EntryId>,
    patch: &EntryPatch,
) -> Value {
    let mut v = Map::new();
    v.insert("mediaId".into(), json!(media_id.0));
    if let Some(id) = remote_id {
        v.insert("id".into(), json!(id.0));
    }
    if let Some(s) = patch.status {
        v.insert("status".into(), json!(s.as_str()));
    }
    if let Some(s) = patch.score {
        v.insert("scoreRaw".into(), json!(s.min(100)));
    }
    if let Some(p) = patch.progress {
        v.insert("progress".into(), json!(p));
    }
    if let Some(r) = patch.repeat {
        v.insert("repeat".into(), json!(r));
    }
    if let Some(n) = &patch.notes {
        v.insert("notes".into(), json!(n));
    }
    if let Some(p) = patch.private {
        v.insert("private".into(), json!(p));
    }
    if let Some(d) = &patch.started_at {
        v.insert("startedAt".into(), fuzzy(d));
    }
    if let Some(d) = &patch.completed_at {
        v.insert("completedAt".into(), fuzzy(d));
    }
    Value::Object(v)
}

/// Sort key for remote search (SRCH-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// Relevance to the search text (only meaningful with text).
    SearchMatch,
    Title,
    Duration,
    AverageScore,
    Format,
    StartDate,
    Popularity,
    Episodes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

impl Sort {
    pub const fn new(key: SortKey, descending: bool) -> Self {
        Self { key, descending }
    }

    /// AniList `MediaSort` value.
    pub fn as_anilist(self) -> &'static str {
        use SortKey::*;
        match (self.key, self.descending) {
            (SearchMatch, _) => "SEARCH_MATCH",
            (Title, false) => "TITLE_ROMAJI",
            (Title, true) => "TITLE_ROMAJI_DESC",
            (Duration, false) => "DURATION",
            (Duration, true) => "DURATION_DESC",
            (AverageScore, false) => "SCORE",
            (AverageScore, true) => "SCORE_DESC",
            (Format, false) => "FORMAT",
            (Format, true) => "FORMAT_DESC",
            (StartDate, false) => "START_DATE",
            (StartDate, true) => "START_DATE_DESC",
            (Popularity, false) => "POPULARITY",
            (Popularity, true) => "POPULARITY_DESC",
            (Episodes, false) => "EPISODES",
            (Episodes, true) => "EPISODES_DESC",
        }
    }
}

/// AniList's fixed genre list (`GenreCollection`), for the search genre filter (SRCH-04).
pub use seiton_core::query::GENRES;

/// The AniList sort of a collection sort (#107); `None` for keys AniList cannot sort by
/// (list fields such as progress) and for relevance without text.
pub fn anilist_sort(sort: seiton_core::query::Sort, has_text: bool) -> Option<Sort> {
    let key = match sort.key {
        QueryKey::Relevance if has_text => SortKey::SearchMatch,
        QueryKey::Title => SortKey::Title,
        QueryKey::Duration => SortKey::Duration,
        QueryKey::Average => SortKey::AverageScore,
        QueryKey::Type => SortKey::Format,
        QueryKey::Season => SortKey::StartDate,
        QueryKey::Popularity => SortKey::Popularity,
        QueryKey::Episodes => SortKey::Episodes,
        _ => return None,
    };
    Some(Sort::new(key, !sort.ascending))
}

/// Remote search parameters (SRCH-01/02/04).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchParams {
    pub text: Option<String>,
    pub season: Option<SeasonName>,
    pub year: Option<u16>,
    pub formats: Vec<MediaFormat>,
    pub statuses: Vec<AiringStatus>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    /// Minimum weighted average score, 1-100 inclusive (SRCH-04). `None` or 0 = no filter.
    pub min_score: Option<u8>,
    /// `Some(false)` hides adult titles (recommended default), `None` = no filter.
    pub adult: Option<bool>,
    /// `None`: SEARCH_MATCH with text, else START_DATE_DESC.
    pub sort: Option<Sort>,
    /// 1-based.
    pub page: u32,
    /// 0 = default (30).
    pub per_page: u32,
}

impl SearchParams {
    /// The AniList search for a collection query (#107): LIST-13 terms with a pill are lifted
    /// into the filters first, and only the free text is sent as `search`. The list scope and
    /// "next episode on disk" are local: the caller applies them to the results.
    pub fn from_query(q: &AnimeQuery, page: u32, per_page: u32) -> SearchParams {
        let r = q.resolved();
        let text = r.free_text();
        let has_text = !text.is_empty();
        SearchParams {
            text: has_text.then_some(text),
            season: r.season,
            year: r.year,
            formats: r.format.into_iter().collect(),
            statuses: r.status.into_iter().collect(),
            genres: r.genres.clone(),
            tags: r.tags.clone(),
            min_score: r.min_score,
            adult: (!r.adult).then_some(false),
            sort: anilist_sort(r.sort, has_text),
            page,
            per_page,
        }
    }

    pub fn variables(&self) -> Value {
        let mut v = Map::new();
        v.insert("page".into(), json!(self.page.max(1)));
        v.insert(
            "perPage".into(),
            json!(if self.per_page == 0 {
                30
            } else {
                self.per_page.min(50)
            }),
        );
        let text = self
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        if let Some(t) = text {
            v.insert("search".into(), json!(t));
        }
        if let Some(s) = self.season {
            v.insert("season".into(), json!(s.as_str()));
        }
        if let Some(y) = self.year {
            v.insert("seasonYear".into(), json!(y));
        }
        if !self.formats.is_empty() {
            v.insert(
                "formatIn".into(),
                json!(self.formats.iter().map(|f| f.as_str()).collect::<Vec<_>>()),
            );
        }
        if !self.statuses.is_empty() {
            v.insert(
                "statusIn".into(),
                json!(self.statuses.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
            );
        }
        if !self.genres.is_empty() {
            v.insert("genreIn".into(), json!(self.genres));
        }
        if !self.tags.is_empty() {
            v.insert("tagIn".into(), json!(self.tags));
        }
        // AniList only has a strict `averageScore_greater`; one less makes the minimum inclusive.
        if let Some(min) = self.min_score.filter(|m| *m > 0) {
            v.insert("averageScoreGreater".into(), json!(min.min(100) - 1));
        }
        if let Some(a) = self.adult {
            v.insert("isAdult".into(), json!(a));
        }
        let sort = match (self.sort, text.is_some()) {
            (Some(s), _) => s,
            (None, true) => Sort::new(SortKey::SearchMatch, false),
            (None, false) => Sort::new(SortKey::StartDate, true),
        };
        v.insert("sort".into(), json!([sort.as_anilist()]));
        Value::Object(v)
    }
}

/// Airing schedule window query (AIR-*, SYNC-10).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiringQuery {
    /// Restrict to these media (list entries); empty = every airing anime.
    pub media_ids: Vec<AnimeId>,
    /// `airingAt >` (unix seconds).
    pub from: Option<i64>,
    /// `airingAt <` (unix seconds).
    pub to: Option<i64>,
    /// `Some(true)` = upcoming only.
    pub not_yet_aired: Option<bool>,
    /// Newest first (TIME_DESC) instead of TIME.
    pub descending: bool,
    /// Embed a card-sized media block (needed for the "all airing" view).
    pub with_media: bool,
    pub page: u32,
    /// 0 = 50.
    pub per_page: u32,
}

impl AiringQuery {
    pub fn variables(&self) -> Value {
        let mut v = Map::new();
        v.insert("page".into(), json!(self.page.max(1)));
        v.insert(
            "perPage".into(),
            json!(if self.per_page == 0 {
                50
            } else {
                self.per_page.min(50)
            }),
        );
        if !self.media_ids.is_empty() {
            v.insert(
                "mediaIds".into(),
                json!(self.media_ids.iter().map(|i| i.0).collect::<Vec<_>>()),
            );
        }
        if let Some(f) = self.from {
            v.insert("from".into(), json!(f));
        }
        if let Some(t) = self.to {
            v.insert("to".into(), json!(t));
        }
        if let Some(n) = self.not_yet_aired {
            v.insert("notYetAired".into(), json!(n));
        }
        v.insert(
            "sort".into(),
            json!([if self.descending { "TIME_DESC" } else { "TIME" }]),
        );
        v.insert("withMedia".into(), json!(self.with_media));
        Value::Object(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::ListStatus;

    #[test]
    fn only_dirty_fields_are_sent() {
        let p = EntryPatch {
            progress: Some(5),
            ..Default::default()
        };
        let v = save_entry_variables(AnimeId(42), None, &p);
        assert_eq!(v, json!({"mediaId": 42, "progress": 5}));

        let v = save_entry_variables(AnimeId(42), Some(EntryId(900)), &p);
        assert_eq!(v, json!({"mediaId": 42, "id": 900, "progress": 5}));
    }

    #[test]
    fn full_patch_maps_names_and_score_raw() {
        let p = EntryPatch {
            progress: Some(12),
            score: Some(85),
            status: Some(ListStatus::Repeating),
            repeat: Some(2),
            started_at: Some(FuzzyDate::new(2024, 1, 5)),
            completed_at: Some(FuzzyDate::EMPTY),
            notes: Some("nice".into()),
            private: Some(true),
        };
        let v = save_entry_variables(AnimeId(1), Some(EntryId(2)), &p);
        assert_eq!(
            v,
            json!({
                "mediaId": 1, "id": 2, "status": "REPEATING", "scoreRaw": 85, "progress": 12,
                "repeat": 2, "notes": "nice", "private": true,
                "startedAt": {"year": 2024, "month": 1, "day": 5},
                "completedAt": {"year": null, "month": null, "day": null}
            })
        );
        // Score is clamped to the 0-100 scale.
        let p = EntryPatch {
            score: Some(200),
            ..Default::default()
        };
        assert_eq!(save_entry_variables(AnimeId(1), None, &p)["scoreRaw"], 100);
        // Score 0 (clearing) is sent, not dropped.
        let p = EntryPatch {
            score: Some(0),
            ..Default::default()
        };
        assert_eq!(save_entry_variables(AnimeId(1), None, &p)["scoreRaw"], 0);
    }

    #[test]
    fn params_carry_filters_and_sort() {
        use seiton_core::query::Sort as QuerySort;
        let mut q = AnimeQuery {
            year: Some(2026),
            season: Some(SeasonName::Fall),
            format: Some(MediaFormat::Tv),
            sort: QuerySort::new(QueryKey::Average, false),
            ..Default::default()
        };
        let p = SearchParams::from_query(&q, 1, 50);
        assert_eq!(p.year, Some(2026));
        assert_eq!(p.season, Some(SeasonName::Fall));
        assert_eq!(p.formats, vec![MediaFormat::Tv]);
        assert_eq!(p.adult, Some(false));
        assert_eq!(p.sort, Some(Sort::new(SortKey::AverageScore, true)));
        assert_eq!(p.per_page, 50);

        q.text = " frieren ".into();
        q.genres = vec!["Fantasy".into()];
        q.tags = vec!["Elf".into()];
        q.min_score = Some(80);
        q.adult = true;
        q.sort = QuerySort::new(QueryKey::Relevance, true);
        let p = SearchParams::from_query(&q, 2, 50);
        assert_eq!(p.text.as_deref(), Some("frieren"));
        assert_eq!(p.genres, vec!["Fantasy".to_string()]);
        assert_eq!(p.tags, vec!["Elf".to_string()]);
        assert_eq!(p.min_score, Some(80));
        assert_eq!(p.adult, None);
        assert_eq!(p.page, 2);
        assert_eq!(p.sort, Some(Sort::new(SortKey::SearchMatch, false)));

        // Relevance without text and list-only keys leave the sort to AniList.
        q.text.clear();
        assert_eq!(SearchParams::from_query(&q, 1, 50).sort, None);
        q.sort = QuerySort::new(QueryKey::Progress, true);
        assert_eq!(SearchParams::from_query(&q, 1, 50).sort, None);
        q.sort = QuerySort::new(QueryKey::Episodes, false);
        assert_eq!(
            SearchParams::from_query(&q, 1, 50).variables()["sort"],
            json!(["EPISODES_DESC"])
        );
    }

    #[test]
    fn typed_terms_become_filters() {
        let q = AnimeQuery {
            text: "genre:action year:2020 eps:>12 frieren".into(),
            ..Default::default()
        };
        let p = SearchParams::from_query(&q, 1, 30);
        assert_eq!(p.text.as_deref(), Some("frieren"));
        assert_eq!(p.genres, vec!["Action".to_string()]);
        assert_eq!(p.year, Some(2020));
    }

    #[test]
    fn search_variables_defaults_and_filters() {
        let v = SearchParams {
            page: 0,
            ..Default::default()
        }
        .variables();
        assert_eq!(
            v,
            json!({"page": 1, "perPage": 30, "sort": ["START_DATE_DESC"]})
        );

        let p = SearchParams {
            text: Some("  frieren ".into()),
            season: Some(SeasonName::Fall),
            year: Some(2023),
            formats: vec![MediaFormat::Tv, MediaFormat::Ona],
            statuses: vec![AiringStatus::Releasing],
            genres: vec!["Fantasy".into()],
            adult: Some(false),
            page: 2,
            per_page: 100,
            ..Default::default()
        };
        let v = p.variables();
        assert_eq!(v["search"], "frieren");
        assert_eq!(v["perPage"], 50);
        assert_eq!(v["season"], "FALL");
        assert_eq!(v["seasonYear"], 2023);
        assert_eq!(v["formatIn"], json!(["TV", "ONA"]));
        assert_eq!(v["statusIn"], json!(["RELEASING"]));
        assert_eq!(v["genreIn"], json!(["Fantasy"]));
        assert_eq!(v["isAdult"], false);
        assert_eq!(v["sort"], json!(["SEARCH_MATCH"]));
        assert!(v.get("tagIn").is_none());

        let p = SearchParams {
            sort: Some(Sort::new(SortKey::AverageScore, true)),
            ..Default::default()
        };
        assert_eq!(p.variables()["sort"], json!(["SCORE_DESC"]));
        // Blank text is not sent.
        let p = SearchParams {
            text: Some("   ".into()),
            ..Default::default()
        };
        assert!(p.variables().get("search").is_none());
    }

    #[test]
    fn search_variables_extra_filters() {
        let p = SearchParams {
            genres: vec!["Action".into(), "Drama".into()],
            tags: vec!["Isekai".into()],
            min_score: Some(70),
            adult: Some(true),
            page: 3,
            per_page: 50,
            ..Default::default()
        };
        assert_eq!(
            p.variables(),
            json!({"page": 3, "perPage": 50, "genreIn": ["Action", "Drama"],
                   "tagIn": ["Isekai"], "averageScoreGreater": 69, "isAdult": true,
                   "sort": ["START_DATE_DESC"]})
        );
        // No score filter at 0; the top is clamped.
        let p = SearchParams {
            min_score: Some(0),
            ..Default::default()
        };
        assert!(p.variables().get("averageScoreGreater").is_none());
        let p = SearchParams {
            min_score: Some(255),
            ..Default::default()
        };
        assert_eq!(p.variables()["averageScoreGreater"], 99);
        // No adult filter at all when `None`.
        assert!(SearchParams::default().variables().get("isAdult").is_none());
    }

    #[test]
    fn search_query_declares_every_variable() {
        let p = SearchParams {
            text: Some("x".into()),
            season: Some(SeasonName::Winter),
            year: Some(2020),
            formats: vec![MediaFormat::Tv],
            statuses: vec![AiringStatus::Finished],
            genres: vec!["Action".into()],
            tags: vec!["Isekai".into()],
            min_score: Some(50),
            adult: Some(false),
            ..Default::default()
        };
        let query = crate::queries::SEARCH_MEDIA;
        for key in p.variables().as_object().unwrap().keys() {
            assert!(query.contains(&format!("${key}:")), "{key} not declared");
            assert!(query.contains(&format!(": ${key}")), "{key} not used");
        }
    }

    #[test]
    fn airing_variables() {
        let q = AiringQuery {
            media_ids: vec![AnimeId(1), AnimeId(2)],
            from: Some(100),
            to: Some(200),
            not_yet_aired: Some(true),
            with_media: false,
            ..Default::default()
        };
        assert_eq!(
            q.variables(),
            json!({"page": 1, "perPage": 50, "mediaIds": [1, 2], "from": 100, "to": 200,
                   "notYetAired": true, "sort": ["TIME"], "withMedia": false})
        );
        let q = AiringQuery {
            descending: true,
            with_media: true,
            ..Default::default()
        };
        let v = q.variables();
        assert_eq!(v["sort"], json!(["TIME_DESC"]));
        assert!(v.get("mediaIds").is_none());
        assert_eq!(v["withMedia"], true);
    }
}
