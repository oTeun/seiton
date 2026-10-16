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

// The review itself is pure and lives in seiton-core (#113); re-exported for callers.
pub use seiton_core::season_review::{
    SEASON_MAX_MISSING, in_season, review_season, season_needs_refresh,
};

const SEASON_PER_PAGE: u32 = 50;
/// Upper bound on pages per season (1000 anime); real seasons need 3-6.
const SEASON_MAX_PAGES: u32 = 20;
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
    use seiton_core::SeasonName;

    #[test]
    fn season_key_names_the_season() {
        assert_eq!(
            season_key(Season::new(SeasonName::Fall, 2024)),
            "season:FALL 2024"
        );
    }
}
