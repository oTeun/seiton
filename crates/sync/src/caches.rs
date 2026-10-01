//! Cache refresh on top of the store: search (SRCH-06), airing schedule (SYNC-10, AIR-04),
//! metadata staleness (SYNC-06), episode mappings (MATCH-23). Stale-while-revalidate: callers
//! render cached data first; these methods refresh when online and never evict while offline.

use crate::engine::SyncService;
use crate::events::{Activity, Result, SyncError, SyncEvent};
use seiton_anilist::{AiringQuery, MediaDetails, SearchParams};
use seiton_core::{Anime, AnimeId, ListStatus};
use seiton_mapping::{AnimeMapping, MappingError};
use seiton_store::{AiringRow, is_stale};

const DAY: i64 = 86_400;
/// Schedule window cached for the list: last week through the next three weeks.
pub const SCHEDULE_PAST_SECS: i64 = 7 * DAY;
pub const SCHEDULE_FUTURE_SECS: i64 = 21 * DAY;
const SCHEDULE_MAX_PAGES: u32 = 20;
const SCHEDULE_IDS_PER_QUERY: usize = 100;

/// Where search results came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchSource {
    Remote,
    /// Cached results of the same query (offline); `fetched_at` for an "as of" note.
    Cached {
        fetched_at: i64,
    },
    /// Offline and never searched: the text matched against every cached anime.
    Local,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchOutcome {
    pub anime: Vec<Anime>,
    pub source: SearchSource,
    pub has_next_page: bool,
}

/// Cache key of a query: its GraphQL variables (serde_json maps are sorted, so stable).
pub fn search_key(params: &SearchParams) -> String {
    params.variables().to_string()
}

fn matches_local(a: &Anime, p: &SearchParams, needle: &str) -> bool {
    (needle.is_empty() || a.all_titles().any(|t| t.to_lowercase().contains(needle)))
        && (p.formats.is_empty() || a.format.is_some_and(|f| p.formats.contains(&f)))
        && (p.statuses.is_empty() || a.status.is_some_and(|s| p.statuses.contains(&s)))
        && p.year.is_none_or(|y| a.season_year == Some(y))
        && p.season.is_none_or(|s| a.season == Some(s))
        && p.adult.is_none_or(|adult| a.is_adult == adult)
}

impl SyncService {
    /// Remote search with offline fallback (SRCH-01, SRCH-06).
    pub async fn search(&self, params: &SearchParams) -> Result<SearchOutcome> {
        // SYNC-12: the adult filter follows the setting, whatever the caller asked.
        let show_adult = self.state().config.show_adult;
        let mut params = params.clone();
        params.adult = (!show_adult).then_some(false);
        let mut out = self.search_inner(&params).await?;
        if !show_adult {
            out.anime.retain(|a| !a.is_nsfw());
        }
        Ok(out)
    }

    async fn search_inner(&self, params: &SearchParams) -> Result<SearchOutcome> {
        let store = self.store();
        let key = search_key(params);
        if self.is_online() {
            match self.inner.api.search(params.clone()).await {
                Ok(page) => {
                    self.note_success();
                    let now = self.now();
                    store.upsert_animes(&page.items, now)?;
                    let ids: Vec<AnimeId> = page.items.iter().map(|a| a.id).collect();
                    store.search_cache_put(&key, &ids, now)?;
                    return Ok(SearchOutcome {
                        anime: page.items,
                        source: SearchSource::Remote,
                        has_next_page: page.has_next_page,
                    });
                }
                Err(e) if e.is_offline() => self.note_offline(),
                Err(e) => {
                    self.note_error(&e);
                    return Err(e.into());
                }
            }
        }
        if let Some(c) = store.search_cache_get(&key)? {
            let found = store.get_animes(&c.ids)?;
            // Keep the server's order.
            let anime = c
                .ids
                .iter()
                .filter_map(|id| found.iter().find(|a| a.id == *id).cloned())
                .collect();
            return Ok(SearchOutcome {
                anime,
                source: SearchSource::Cached {
                    fetched_at: c.fetched_at,
                },
                has_next_page: false,
            });
        }
        let needle = params
            .text
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let mut anime: Vec<Anime> = store
            .all_anime()?
            .into_iter()
            .filter(|a| matches_local(a, params, &needle))
            .collect();
        anime.sort_by(|a, b| a.title_safe().cmp(b.title_safe()));
        Ok(SearchOutcome {
            anime,
            source: SearchSource::Local,
            has_next_page: false,
        })
    }

    /// Complete details for the dialog (MEDIA-09/12); refreshes the cache. Offline callers
    /// keep showing the cached `Anime`.
    pub async fn refresh_anime(&self, id: AnimeId) -> Result<MediaDetails> {
        match self.inner.api.media_details(id).await {
            Ok(d) => {
                self.note_success();
                self.store().upsert_anime(&d.anime, self.now())?;
                self.emit(SyncEvent::AnimeUpdated(vec![id]));
                Ok(d)
            }
            Err(seiton_anilist::Error::NotFound) => {
                self.invalidate(id)?;
                Err(seiton_anilist::Error::NotFound.into())
            }
            Err(e) => {
                self.note_error(&e);
                Err(e.into())
            }
        }
    }

    /// 404: drop the anime unless an edit for it is queued (SYNC-06).
    fn invalidate(&self, id: AnimeId) -> Result<()> {
        let title = self
            .store()
            .get_anime(id)?
            .map(|a| a.title_safe().to_owned())
            .unwrap_or_else(|| format!("#{id}"));
        if self.store().invalidate_anime(id)? {
            self.emit(SyncEvent::AnimeRemoved { id, title });
        }
        Ok(())
    }

    /// Refresh list anime whose metadata is past its TTL (airing 1 h, finished 7 d), at most
    /// `metadata_batch` per call. Returns how many were refreshed. No-op offline.
    pub async fn refresh_stale_metadata(&self) -> Result<usize> {
        if !self.is_online() {
            return Ok(0);
        }
        let (ttls, batch) = {
            let s = self.state();
            (s.config.ttls.clone(), s.config.metadata_batch)
        };
        let store = self.store();
        let listed: std::collections::HashSet<AnimeId> = store
            .list_entries()?
            .into_iter()
            .map(|e| e.anime_id)
            .collect();
        let ids: Vec<AnimeId> = store
            .stale_anime_ids(self.now(), &ttls)?
            .into_iter()
            .filter(|id| listed.contains(id))
            .take(batch)
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        self.emit(SyncEvent::Activity(Activity::Refreshing));
        let mut updated = Vec::new();
        for id in ids {
            match self.inner.api.media_details(id).await {
                Ok(d) => {
                    self.note_success();
                    store.upsert_anime(&d.anime, self.now())?;
                    updated.push(id);
                }
                Err(seiton_anilist::Error::NotFound) => self.invalidate(id)?,
                Err(e) => {
                    self.note_error(&e);
                    if !e.is_transient() {
                        continue;
                    }
                    break;
                }
            }
        }
        let n = updated.len();
        if n > 0 {
            self.emit(SyncEvent::AnimeUpdated(updated));
        }
        self.emit(SyncEvent::Activity(Activity::Idle));
        Ok(n)
    }

    /// Refresh the cached schedule of the list's Watching/Planning/Rewatching entries when
    /// stale (or `force`). Returns whether it was refreshed. Offline: keeps the cache (the page
    /// shows it with an "as of" stamp from `Store::airing_fetched_at`).
    pub async fn refresh_schedule(&self, force: bool) -> Result<bool> {
        let store = self.store();
        let now = self.now();
        let ttl = self.state().config.ttls.schedule_secs;
        let fetched = store.airing_fetched_at()?.unwrap_or(0);
        if !force && !is_stale(fetched, ttl, now) {
            return Ok(false);
        }
        if !self.is_online() {
            return Ok(false);
        }
        let ids: Vec<AnimeId> = store
            .list_entries()?
            .into_iter()
            .filter(|e| {
                !e.pending_delete
                    && matches!(
                        e.status,
                        ListStatus::Current | ListStatus::Planning | ListStatus::Repeating
                    )
            })
            .map(|e| e.anime_id)
            .collect();
        self.emit(SyncEvent::Activity(Activity::Refreshing));
        let mut rows = Vec::new();
        for chunk in ids.chunks(SCHEDULE_IDS_PER_QUERY) {
            let q = AiringQuery {
                media_ids: chunk.to_vec(),
                from: Some(now - SCHEDULE_PAST_SECS),
                to: Some(now + SCHEDULE_FUTURE_SECS),
                ..Default::default()
            };
            match self
                .inner
                .api
                .airing_schedule_all(q, SCHEDULE_MAX_PAGES)
                .await
            {
                Ok(entries) => {
                    self.note_success();
                    rows.extend(entries.into_iter().map(|e| AiringRow {
                        anime_id: e.media_id,
                        episode: e.episode,
                        airing_at: e.airing_at,
                    }));
                }
                Err(e) => {
                    self.note_error(&e);
                    self.emit(SyncEvent::Activity(Activity::Idle));
                    return Err(e.into());
                }
            }
        }
        store.airing_replace(&rows, now)?;
        self.emit(SyncEvent::ScheduleUpdated);
        self.emit(SyncEvent::Activity(Activity::Idle));
        Ok(true)
    }

    /// Every airing anime in a window (AIR-02 "show all"); media are cached for details, the
    /// rows are not (the cached schedule holds the list's rows only).
    pub async fn airing_all(&self, from: i64, to: i64) -> Result<Vec<seiton_anilist::AiringEntry>> {
        let q = AiringQuery {
            from: Some(from),
            to: Some(to),
            with_media: true,
            ..Default::default()
        };
        match self
            .inner
            .api
            .airing_schedule_all(q, SCHEDULE_MAX_PAGES)
            .await
        {
            Ok(entries) => {
                self.note_success();
                let animes: Vec<Anime> = entries.iter().filter_map(|e| e.anime.clone()).collect();
                self.store().upsert_animes(&animes, self.now())?;
                let mut entries = entries;
                if !self.state().config.show_adult {
                    // SYNC-12: adult anime stay visible only when they are on the list.
                    let store = self.store();
                    entries.retain(|e| {
                        !e.anime.as_ref().is_some_and(|a| a.is_nsfw())
                            || store.get_entry(e.media_id).ok().flatten().is_some()
                    });
                }
                Ok(entries)
            }
            Err(e) => {
                self.note_error(&e);
                Err(e.into())
            }
        }
    }

    /// Episode mapping for an anime (AniZip), cached offline for the mapping TTL. `None` when
    /// the provider has no data. Errors only when nothing is cached and the fetch fails.
    pub async fn mapping(&self, id: AnimeId) -> Result<Option<AnimeMapping>> {
        let store = self.store();
        let ttl = self.state().config.ttls.mapping_secs;
        let now = self.now();
        let cached = store.mapping_get(id)?;
        let parse = |v: &serde_json::Value| {
            serde_json::from_value::<AnimeMapping>(v.clone())
                .ok()
                .filter(|m| !m.is_empty())
        };
        if let Some(c) = &cached
            && !is_stale(c.fetched_at, ttl, now)
        {
            return Ok(parse(&c.data));
        }
        match self.inner.mapping.fetch(id.0).await {
            Ok(f) => {
                let v: serde_json::Value =
                    serde_json::from_str(&f.raw_json).unwrap_or(serde_json::Value::Null);
                store.mapping_put(id, &v, now)?;
                Ok(Some(f.mapping))
            }
            Err(MappingError::NotFound(_)) => {
                // Remember the miss for the TTL so it is not refetched on every scan.
                store.mapping_put(id, &serde_json::json!({}), now)?;
                Ok(None)
            }
            Err(e) => match cached {
                Some(c) => Ok(parse(&c.data)),
                None => Err(SyncError::Mapping(e)),
            },
        }
    }
}
