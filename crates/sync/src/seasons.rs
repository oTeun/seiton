//! Season browsing (SEAS-02/05): every anime of one AniList season, fetched page by page and
//! cached (the ids under a `season:` search-cache key, the metadata in the anime table) so
//! the Seasons page renders offline. Results are reviewed like Taiga v1's
//! `SeasonDatabase::Review`: NSFW titles and titles whose start date lies outside the season
//! are dropped, and cached anime that start in the season (list entries, earlier searches)
//! are added.

use crate::engine::SyncService;
use crate::events::{Activity, Result, SyncEvent};
use seiton_anilist::{SearchParams, Sort, SortKey};
use seiton_core::{Anime, AnimeId, Season};
use seiton_store::is_stale;
use std::collections::HashSet;

const SEASON_PER_PAGE: u32 = 50;
/// Upper bound on pages per season (1000 anime); real seasons need 3-6.
const SEASON_MAX_PAGES: u32 = 20;
/// Taiga `kMaxMissingItems`: a season needs a refresh when more items than this lack a start
/// date or a synopsis.
pub const SEASON_MAX_MISSING: usize = 20;
/// Incomplete data triggers a refresh at most this often.
const INCOMPLETE_RETRY_SECS: i64 = 3600;

/// A season's anime and where they came from.
#[derive(Clone, Debug, PartialEq)]
pub struct SeasonOutcome {
    /// Reviewed anime, in AniList's popularity order, then cached additions.
    pub anime: Vec<Anime>,
    /// When the season was last downloaded (`None` = never).
    pub fetched_at: Option<i64>,
    /// Downloaded from AniList by this call.
    pub remote: bool,
}

/// Search-cache key of a season's id list.
pub fn season_key(season: Season) -> String {
    format!("season:{}", season.to_key().unwrap_or_default())
}

/// Whether `anime` belongs in `season`: a start date with a month decides; otherwise
/// AniList's own season fields must match.
pub fn in_season(season: Season, anime: &Anime) -> bool {
    match season.contains(&anime.start_date) {
        Some(inside) => inside,
        None => anime.season == season.name && anime.season_year == Some(season.year),
    }
}

/// Taiga's season review: dedupe, drop NSFW (`hide_nsfw`), drop titles outside the season,
/// then add `local` anime (the cache) that belong to it. Order is kept.
pub fn review_season(
    season: Season,
    fetched: Vec<Anime>,
    local: Vec<Anime>,
    hide_nsfw: bool,
) -> Vec<Anime> {
    let mut seen: HashSet<AnimeId> = HashSet::new();
    fetched
        .into_iter()
        .chain(local)
        .filter(|a| seen.insert(a.id))
        .filter(|a| !(hide_nsfw && a.is_nsfw()))
        .filter(|a| in_season(season, a))
        .collect()
}

/// Taiga `IsRefreshRequired`: more than [`SEASON_MAX_MISSING`] items lack a start date or a
/// synopsis.
pub fn season_needs_refresh(anime: &[Anime]) -> bool {
    anime
        .iter()
        .filter(|a| a.start_date.year == 0 || a.description.is_empty())
        .count()
        > SEASON_MAX_MISSING
}

impl SyncService {
    /// The cached season, reviewed; never touches the network.
    pub fn season_cached(&self, season: Season) -> Result<SeasonOutcome> {
        let store = self.store();
        let cached = store.search_cache_get(&season_key(season))?;
        let fetched = match &cached {
            Some(c) => store.get_animes(&c.ids)?,
            None => Vec::new(),
        };
        Ok(SeasonOutcome {
            anime: review_season(season, fetched, self.season_local(season)?, true),
            fetched_at: cached.map(|c| c.fetched_at),
            remote: false,
        })
    }

    /// Cached anime from the years the season spans (Winter starts in December).
    fn season_local(&self, season: Season) -> Result<Vec<Anime>> {
        let Some((from, to)) = season.date_range() else {
            return Ok(Vec::new());
        };
        let mut years = vec![from.year, to.year];
        years.dedup();
        Ok(self.store().anime_in_years(&years)?)
    }

    /// Download the season when its cache is stale (search TTL), when too many items lack
    /// data, or when `force`d; otherwise, and whenever offline, return the cache.
    pub async fn refresh_season(&self, season: Season, force: bool) -> Result<SeasonOutcome> {
        let cached = self.season_cached(season)?;
        let now = self.now();
        let ttl = self.state().config.ttls.search_secs;
        let fetched_at = cached.fetched_at.unwrap_or(0);
        let wanted = force
            || is_stale(fetched_at, ttl, now)
            || (season_needs_refresh(&cached.anime)
                && is_stale(fetched_at, INCOMPLETE_RETRY_SECS, now));
        if !wanted || !season.is_known() || !self.is_online() {
            return Ok(cached);
        }
        self.emit(SyncEvent::Activity(Activity::Refreshing));
        let mut all: Vec<Anime> = Vec::new();
        for page in 1..=SEASON_MAX_PAGES {
            let params = SearchParams {
                season: season.name,
                year: Some(season.year),
                adult: Some(false),
                sort: Some(Sort::new(SortKey::Popularity, true)),
                page,
                per_page: SEASON_PER_PAGE,
                ..Default::default()
            };
            match self.inner.api.search(params).await {
                Ok(p) => {
                    self.note_success();
                    let more = p.has_next_page;
                    all.extend(p.items);
                    if !more {
                        break;
                    }
                }
                Err(e) => {
                    self.emit(SyncEvent::Activity(Activity::Idle));
                    if e.is_offline() {
                        self.note_offline();
                        return Ok(cached);
                    }
                    self.note_error(&e);
                    return Err(e.into());
                }
            }
        }
        let store = self.store();
        store.upsert_animes(&all, now)?;
        let mut seen = HashSet::new();
        let ids: Vec<AnimeId> = all
            .iter()
            .map(|a| a.id)
            .filter(|id| seen.insert(*id))
            .collect();
        store.search_cache_put(&season_key(season), &ids, now)?;
        self.emit(SyncEvent::Activity(Activity::Idle));
        Ok(SeasonOutcome {
            anime: review_season(season, all, self.season_local(season)?, true),
            fetched_at: Some(now),
            remote: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_core::{FuzzyDate, SeasonName};

    fn anime(id: u32, start: FuzzyDate, season: Option<(SeasonName, u16)>) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.start_date = start;
        if let Some((n, y)) = season {
            a.season = Some(n);
            a.season_year = Some(y);
        }
        a
    }

    #[test]
    fn review_drops_nsfw_out_of_range_and_duplicates() {
        let winter = Season::new(SeasonName::Winter, 2024);
        let w = Some((SeasonName::Winter, 2024));
        let mut adult = anime(3, FuzzyDate::new(2024, 1, 5), w);
        adult.is_adult = true;
        let mut hentai = anime(4, FuzzyDate::new(2024, 1, 5), w);
        hentai.genres = vec!["Hentai".into()];
        let fetched = vec![
            anime(1, FuzzyDate::new(2023, 12, 28), w), // December counts as Winter
            anime(2, FuzzyDate::new(2024, 4, 1), w),   // listed, but starts in Spring
            adult,
            hentai,
            anime(5, FuzzyDate::EMPTY, w), // no date: trust AniList
            anime(6, FuzzyDate::new(2024, 0, 0), w), // year only: trust AniList
            anime(1, FuzzyDate::new(2023, 12, 28), w), // duplicate
            anime(7, FuzzyDate::EMPTY, None), // nothing known
            anime(8, FuzzyDate::new(2024, 0, 0), None), // year only, no season
        ];
        let local = vec![
            anime(9, FuzzyDate::new(2024, 2, 10), None), // cached list item in range
            anime(10, FuzzyDate::new(2024, 3, 10), None), // Spring
            anime(5, FuzzyDate::EMPTY, w),               // already there
        ];
        let ids: Vec<u32> = review_season(winter, fetched.clone(), local, true)
            .iter()
            .map(|a| a.id.0)
            .collect();
        assert_eq!(ids, vec![1, 5, 6, 9]);
        let with_nsfw: Vec<u32> = review_season(winter, fetched, Vec::new(), false)
            .iter()
            .map(|a| a.id.0)
            .collect();
        assert_eq!(with_nsfw, vec![1, 3, 4, 5, 6]);
    }

    #[test]
    fn refresh_needed_when_many_items_lack_data() {
        let s = Season::new(SeasonName::Fall, 2024);
        let complete = |id| {
            let mut a = anime(id, FuzzyDate::new(2024, 10, 1), None);
            a.description = "x".into();
            a
        };
        let mut v: Vec<Anime> = (0..30).map(complete).collect();
        assert!(!season_needs_refresh(&v));
        for a in v.iter_mut().take(SEASON_MAX_MISSING) {
            a.description.clear();
        }
        assert!(!season_needs_refresh(&v));
        v[25].start_date = FuzzyDate::EMPTY;
        assert!(season_needs_refresh(&v));
        assert_eq!(season_key(s), "season:FALL 2024");
    }
}
