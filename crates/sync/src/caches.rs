//! Cache refresh on top of the store: search (SRCH-06), airing schedule (SYNC-10, AIR-04),
//! metadata staleness (SYNC-06), episode mappings (MATCH-23). Stale-while-revalidate: callers
//! render cached data first; these methods refresh when online and never evict while offline.

use crate::engine::SyncService;
use crate::events::{Activity, Result, SyncError, SyncEvent};
use crate::past::{block_range, can_air, in_past, past_missing, past_until};
use futures_util::future::{self, try_join_all};
use futures_util::stream::{self, StreamExt};
use seiton_anilist::{AiringQuery, MediaDetails, SearchParams};
use seiton_core::{AiringStatus, Anime, AnimeId, FuzzyDate, ListEntry, ListStatus};
use seiton_mapping::{AnimeMapping, MappingError};
use seiton_store::{AiringRow, is_stale};
use std::collections::{HashMap, HashSet};

const DAY: i64 = 86_400;
/// What a refresh of the list's schedule fetches: last week through the next three weeks.
pub const SCHEDULE_PAST_SECS: i64 = 7 * DAY;
pub const SCHEDULE_FUTURE_SECS: i64 = 21 * DAY;
const SCHEDULE_MAX_PAGES: u32 = 20;
const SCHEDULE_IDS_PER_QUERY: usize = 100;
/// Fewer for the past: 13 weeks of these fit in the pages of one query.
const PAST_IDS_PER_QUERY: usize = 50;
/// A mapping with an episode airing this close to today (either way) is still changing.
const MAPPING_LIVE_DAYS: i64 = 14;
/// Requests of one kind a library scan's [`SyncService::fetch_missing`] keeps in flight.
const MISSING_FETCHES_AT_ONCE: usize = 4;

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

/// Whether a cached anime satisfies the query offline (SRCH-05/06). `needle` is the lowercased,
/// trimmed search text; genres and tags must all be present (AniList's `genre_in`/`tag_in`
/// semantics are "any", but for a local filter "all" keeps multi-select narrowing).
pub fn matches_local(a: &Anime, p: &SearchParams, needle: &str) -> bool {
    (needle.is_empty() || a.all_titles().any(|t| t.to_lowercase().contains(needle)))
        && (p.formats.is_empty() || a.format.is_some_and(|f| p.formats.contains(&f)))
        && (p.statuses.is_empty() || a.status.is_some_and(|s| p.statuses.contains(&s)))
        && p.year.is_none_or(|y| a.season_year == Some(y))
        && p.season.is_none_or(|s| a.season == Some(s))
        && p.min_score
            .filter(|m| *m > 0)
            .is_none_or(|m| a.average_score.is_some_and(|s| s >= m))
        && p.genres
            .iter()
            .all(|want| a.genres.iter().any(|g| g.eq_ignore_ascii_case(want)))
        && p.tags
            .iter()
            .all(|want| a.tags.iter().any(|t| t.name.eq_ignore_ascii_case(want)))
}

/// Order local results like AniList would (SRCH-02): the query's sort, or relevance to the
/// text (exact title, then prefix, then substring) when it has none. Ties go by title.
pub fn sort_local(anime: &mut [Anime], p: &SearchParams, needle: &str) {
    use seiton_anilist::SortKey;
    let title = |a: &Anime| a.title_safe().to_lowercase();
    let relevance = |a: &Anime| {
        let titles: Vec<String> = a.all_titles().map(|t| t.to_lowercase()).collect();
        if titles.iter().any(|t| t == needle) {
            0
        } else if titles.iter().any(|t| t.starts_with(needle)) {
            1
        } else {
            2
        }
    };
    let sort = match p.sort {
        Some(s) => s,
        None if !needle.is_empty() => seiton_anilist::Sort::new(SortKey::SearchMatch, false),
        None => seiton_anilist::Sort::new(SortKey::Title, false),
    };
    anime.sort_by_cached_key(|a| title(a));
    anime.sort_by(|a, b| {
        // `None` sorts last in both directions.
        fn opt<T: Ord>(x: Option<T>, y: Option<T>, desc: bool) -> std::cmp::Ordering {
            match (x, y) {
                (Some(x), Some(y)) if desc => y.cmp(&x),
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }
        let d = sort.descending;
        match sort.key {
            SortKey::SearchMatch => relevance(a).cmp(&relevance(b)),
            SortKey::Title if d => title(b).cmp(&title(a)),
            SortKey::Title => std::cmp::Ordering::Equal,
            SortKey::Duration => opt(a.duration, b.duration, d),
            SortKey::AverageScore => opt(a.average_score, b.average_score, d),
            SortKey::Format => opt(
                a.format.map(|f| f.as_str()),
                b.format.map(|f| f.as_str()),
                d,
            ),
            SortKey::StartDate => {
                let date = |a: &Anime| (!a.start_date.is_empty()).then_some(a.start_date);
                opt(date(a), date(b), d)
            }
            SortKey::Popularity => opt(a.popularity, b.popularity, d),
            SortKey::Episodes => opt(a.episodes, b.episodes, d),
        }
    });
}

impl SyncService {
    /// Remote search with offline fallback (SRCH-01, SRCH-06). A fresh cached answer (search
    /// TTL) spares AniList the request, unless `force`d.
    pub async fn search(&self, params: &SearchParams, force: bool) -> Result<SearchOutcome> {
        // SYNC-12: adult anime follow the setting, whatever the caller asked.
        let show_adult = self.state().config.show_adult;
        let mut params = params.clone();
        params.adult = (!show_adult).then_some(false);
        let mut out = self.search_inner(&params, force).await?;
        if !show_adult {
            out.anime.retain(|a| !a.is_nsfw());
        }
        Ok(out)
    }

    async fn search_inner(&self, params: &SearchParams, force: bool) -> Result<SearchOutcome> {
        let store = self.store();
        let key = search_key(params);
        let ttl = self.state().config.ttls.search_secs;
        let fresh = !force
            && store
                .search_cache_get(&key)?
                .is_some_and(|c| !is_stale(c.fetched_at, ttl, self.now()));
        if self.is_online() && !fresh {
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
            if self.is_online() {
                return Ok(SearchOutcome {
                    anime,
                    source: SearchSource::Remote,
                    // The cache does not say; a full page has a next one.
                    has_next_page: c.ids.len() >= params.per_page as usize,
                });
            }
            // "Load more" keeps working offline through the pages fetched before.
            let next = SearchParams {
                page: params.page.max(1) + 1,
                ..params.clone()
            };
            let has_next_page = store.search_cache_get(&search_key(&next))?.is_some();
            return Ok(SearchOutcome {
                anime,
                source: SearchSource::Cached {
                    fetched_at: c.fetched_at,
                },
                has_next_page,
            });
        }
        if params.page > 1 {
            // The local fallback has no pages: page 1 already returned every match.
            return Ok(SearchOutcome {
                anime: Vec::new(),
                source: SearchSource::Local,
                has_next_page: false,
            });
        }
        self.search_local(params)
    }

    /// Local-only title search (SRCH-05, and the SRCH-06 offline fallback): every anime stored
    /// on this computer (list entries and cached metadata) that matches the query, never paged.
    /// Adult anime follow the setting (SYNC-12), not `params`.
    pub fn search_local(&self, params: &SearchParams) -> Result<SearchOutcome> {
        let needle = params
            .text
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let show_adult = self.state().config.show_adult;
        let mut anime: Vec<Anime> = self
            .store()
            .all_anime()?
            .into_iter()
            .filter(|a| (show_adult || !a.is_nsfw()) && matches_local(a, params, &needle))
            .collect();
        sort_local(&mut anime, params, &needle);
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

    /// Refresh the cached schedule of the list's Watching/Planning/Rewatching entries, and of
    /// what was just finished, when stale (or `force`). Returns whether it was refreshed. Offline: keeps the cache (the page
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
        let (from, to) = (now - SCHEDULE_PAST_SECS, now + SCHEDULE_FUTURE_SECS);
        let (list, animes) = self.schedule_list()?;
        let finished = |e: &ListEntry| e.status == ListStatus::Completed;
        let asked: Vec<&ListEntry> = list
            .iter()
            // Of a finished show only what already aired is on the Schedule.
            .filter(|e| {
                can_air(
                    animes.get(&e.anime_id),
                    from,
                    if finished(e) { now } else { to },
                )
            })
            .collect();
        let ids: Vec<AnimeId> = asked.iter().map(|e| e.anime_id).collect();
        let done: HashSet<AnimeId> = asked
            .iter()
            .filter(|e| finished(e))
            .map(|e| e.anime_id)
            .collect();
        self.emit(SyncEvent::Activity(Activity::Refreshing));
        let rows = self.airing_rows(&ids, SCHEDULE_IDS_PER_QUERY, from, to);
        let rows = match rows.await {
            Ok(rows) => rows,
            Err(e) => {
                self.emit(SyncEvent::Activity(Activity::Idle));
                return Err(e);
            }
        };
        let ahead = |r: &AiringRow| r.airing_at >= now;
        let rows: Vec<AiringRow> = rows
            .into_iter()
            .filter(|r| !(ahead(r) && done.contains(&r.anime_id)))
            .collect();
        store.airing_refresh(&rows, &ids, from, now)?;
        self.emit(SyncEvent::ScheduleUpdated);
        self.emit(SyncEvent::Activity(Activity::Idle));
        Ok(true)
    }

    /// Load a stretch of the Schedule's past ([`past_block`](crate::past_block)) for the anime it
    /// was not fetched for yet (#435). It is kept, and says nothing about how fresh the schedule
    /// is. No event: who asked reads the cache again.
    pub async fn load_past_schedule(&self, block: i64) -> Result<()> {
        let store = self.store();
        let until = past_until(store.airing_fetched_at()?, self.now());
        let (list, animes) = self.schedule_list()?;
        let list = list
            .iter()
            .map(|e| (e.anime_id, e.status, animes.get(&e.anime_id)));
        let ids = past_missing(&store.airing_past()?, block, until, list);
        if ids.is_empty() {
            return Ok(());
        }
        let (from, end) = block_range(block);
        let until = end.min(until);
        let rows = self
            .airing_rows(&ids, PAST_IDS_PER_QUERY, from, until)
            .await?;
        store.airing_add_past(&rows, &ids, block, from, until)?;
        Ok(())
    }

    /// The entries the Schedule has episodes of, and what is cached of their anime.
    fn schedule_list(&self) -> Result<(Vec<ListEntry>, HashMap<AnimeId, Anime>)> {
        let store = self.store();
        let mut list = store.list_entries()?;
        list.retain(|e| !e.pending_delete && in_past(e.status));
        let ids: Vec<AnimeId> = list.iter().map(|e| e.anime_id).collect();
        let animes = store.get_animes(&ids)?;
        Ok((list, animes.into_iter().map(|a| (a.id, a)).collect()))
    }

    /// The air times of `ids` from `from` to `to`, `per_query` anime in a request.
    async fn airing_rows(
        &self,
        ids: &[AnimeId],
        per_query: usize,
        from: i64,
        to: i64,
    ) -> Result<Vec<AiringRow>> {
        // The chunks do not depend on each other: send them together (the client's rate
        // limiter still paces them) and stop at the first failure.
        let chunks = ids.chunks(per_query).map(|chunk| {
            let q = AiringQuery {
                media_ids: chunk.to_vec(),
                from: Some(from),
                to: Some(to),
                ..Default::default()
            };
            self.inner.api.airing_schedule_all(q, SCHEDULE_MAX_PAGES)
        });
        let entries = match try_join_all(chunks).await {
            Ok(entries) => entries,
            Err(e) => {
                self.note_error(&e);
                return Err(e.into());
            }
        };
        if !entries.is_empty() {
            self.note_success();
        }
        Ok(entries
            .into_iter()
            .flatten()
            .map(|e| AiringRow {
                anime_id: e.media_id,
                episode: e.episode,
                airing_at: e.airing_at,
            })
            .collect())
    }

    /// Every airing anime in a window (AIR-02 "show all"); media not cached yet are stored for
    /// details, the rows are not (the cached schedule holds the list's rows only). The query
    /// carries card fields only, so it never overwrites cached metadata (#242).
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
                self.store().insert_missing_animes(&animes)?;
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

    /// Read a cached AniZip mapping from SQLite without touching the network.
    pub fn cached_mapping(&self, id: AnimeId) -> Option<AnimeMapping> {
        let c = self.store().mapping_get(id).ok()??;
        serde_json::from_value::<AnimeMapping>(c.data)
            .ok()
            .filter(|m| !m.is_empty())
    }

    /// Episode mapping for an anime (AniZip), cached offline for the mapping TTL: the short one
    /// while the anime airs (#177), so a new episode's card fills in. `None` when the provider
    /// has no data and nothing is cached. Errors only when nothing is cached and the fetch fails.
    pub async fn mapping(&self, id: AnimeId) -> Result<Option<AnimeMapping>> {
        let store = self.store();
        let ttls = self.state().config.ttls.clone();
        let now = self.now();
        let cached = store.mapping_get(id)?;
        let parse = |v: &serde_json::Value| {
            serde_json::from_value::<AnimeMapping>(v.clone())
                .ok()
                .filter(|m| !m.is_empty())
        };
        if let Some(c) = &cached {
            let mapping = parse(&c.data);
            let anime = store.get_anime(id).ok().flatten();
            let ttl = if mapping_is_live(anime.as_ref(), mapping.as_ref(), now) {
                ttls.mapping_airing_secs
            } else {
                ttls.mapping_secs
            };
            if !is_stale(c.fetched_at, ttl, now) {
                return Ok(mapping);
            }
        }
        match self.inner.mapping.fetch(id.0).await {
            Ok(f) => {
                // A refetch that lost the TVDB half keeps the stills and titles cached before.
                let old = cached.as_ref().and_then(|c| parse(&c.data));
                let (mapping, v) = match old {
                    Some(old) => {
                        let mut m = f.mapping;
                        m.keep_known(&old);
                        let v = serde_json::to_value(&m).unwrap_or(serde_json::Value::Null);
                        (m, v)
                    }
                    None => (
                        f.mapping,
                        serde_json::from_str(&f.raw_json).unwrap_or(serde_json::Value::Null),
                    ),
                };
                store.mapping_put(id, &v, now)?;
                Ok(Some(mapping))
            }
            Err(MappingError::NotFound(_)) => {
                // Remember the miss for the TTL so it is not refetched on every scan. A good
                // cached mapping is kept with a renewed fetch time instead (#376): a miss on
                // refetch must not wipe the titles, stills and numbering it had.
                match cached.and_then(|c| parse(&c.data).map(|m| (m, c.data))) {
                    Some((old, data)) => {
                        store.mapping_put(id, &data, now)?;
                        Ok(Some(old))
                    }
                    None => {
                        store.mapping_put(id, &serde_json::json!({}), now)?;
                        Ok(None)
                    }
                }
            }
            Err(e) => match cached {
                Some(c) => Ok(parse(&c.data)),
                None => Err(SyncError::Mapping(e)),
            },
        }
    }

    /// Fetch what a library scan is missing (MATCH-23): the metadata of `anime` and the
    /// episode mappings of `mappings`. Both run at the same time, a few requests each at once:
    /// AniList requests are still paced by the client's rate limiter, AniZip ones are not.
    /// Failures are skipped; the scan goes on with what is cached.
    pub async fn fetch_missing(&self, anime: &[AnimeId], mappings: &[AnimeId]) {
        let details = stream::iter(anime.iter().copied())
            .map(|id| self.refresh_anime(id))
            .buffer_unordered(MISSING_FETCHES_AT_ONCE)
            .for_each(|r| {
                if let Err(e) = r {
                    tracing::debug!("library scan: anime: {e}");
                }
                future::ready(())
            });
        let episodes = stream::iter(mappings.iter().copied())
            .map(|id| self.mapping(id))
            .buffer_unordered(MISSING_FETCHES_AT_ONCE)
            .for_each(|r| {
                if let Err(e) = r {
                    tracing::debug!("library scan: mapping: {e}");
                }
                future::ready(())
            });
        future::join(details, episodes).await;
    }
}

/// Whether an anime's mapping still changes from week to week (#177): AniList has it as airing
/// or not yet aired, or the mapping has an episode airing within two weeks of today (a finale
/// before AniList marks the anime finished, or a status that is not cached).
fn mapping_is_live(anime: Option<&Anime>, mapping: Option<&AnimeMapping>, now: i64) -> bool {
    let airing = anime
        .and_then(|a| a.status)
        .is_some_and(|s| matches!(s, AiringStatus::Releasing | AiringStatus::NotYetReleased));
    let today = now.div_euclid(DAY);
    airing
        || mapping.is_some_and(|m| {
            m.episodes.values().any(|e| {
                e.air_date
                    .as_deref()
                    .and_then(|d| FuzzyDate::parse(d).to_days())
                    .is_some_and(|d| (d - today).abs() <= MAPPING_LIVE_DAYS)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiton_anilist::{Sort, SortKey};
    use seiton_core::{MediaFormat, Tag};

    fn anime(id: u32, title: &str) -> Anime {
        let mut a = Anime::new(AnimeId(id));
        a.titles.romaji = title.into();
        a
    }

    #[test]
    fn local_match_applies_every_filter() {
        let mut a = anime(1, "Sousou no Frieren");
        a.format = Some(MediaFormat::Tv);
        a.genres = vec!["Adventure".into(), "Fantasy".into()];
        a.tags = vec![Tag {
            name: "Elf".into(),
            is_spoiler: false,
        }];
        a.average_score = Some(90);
        let p = SearchParams::default();
        assert!(matches_local(&a, &p, "frieren"));
        assert!(!matches_local(&a, &p, "dungeon"));
        let p = SearchParams {
            formats: vec![MediaFormat::Movie],
            ..Default::default()
        };
        assert!(!matches_local(&a, &p, ""));
        let p = SearchParams {
            genres: vec!["fantasy".into(), "Adventure".into()],
            tags: vec!["elf".into()],
            min_score: Some(90),
            ..Default::default()
        };
        assert!(matches_local(&a, &p, ""));
        let p = SearchParams {
            genres: vec!["Fantasy".into(), "Horror".into()],
            ..Default::default()
        };
        assert!(!matches_local(&a, &p, ""), "every genre must be present");
        let p = SearchParams {
            min_score: Some(91),
            ..Default::default()
        };
        assert!(!matches_local(&a, &p, ""));
        a.average_score = None;
        assert!(!matches_local(&a, &p, ""), "unscored fails a score minimum");
        let p = SearchParams {
            tags: vec!["Isekai".into()],
            ..Default::default()
        };
        assert!(!matches_local(&a, &p, ""));
    }

    #[test]
    fn local_sort_by_relevance_and_keys() {
        let mut v = vec![
            anime(1, "Dungeon Meshi Extra"),
            anime(2, "Meshi"),
            anime(3, "Delicious in Dungeon Meshi"),
            anime(4, "Meshi Dungeon"),
        ];
        let ids = |v: &[Anime]| v.iter().map(|a| a.id.0).collect::<Vec<_>>();
        sort_local(&mut v, &SearchParams::default(), "meshi");
        // Exact, then prefix, then substring by title.
        assert_eq!(ids(&v), vec![2, 4, 3, 1]);

        v[0].average_score = Some(70);
        v[1].average_score = Some(85);
        let p = SearchParams {
            sort: Some(Sort::new(SortKey::AverageScore, true)),
            ..Default::default()
        };
        sort_local(&mut v, &p, "meshi");
        // Scored first (descending), unscored last by title.
        assert_eq!(ids(&v), vec![4, 2, 3, 1]);

        let p = SearchParams {
            sort: Some(Sort::new(SortKey::Title, true)),
            ..Default::default()
        };
        sort_local(&mut v, &p, "");
        assert_eq!(ids(&v), vec![4, 2, 1, 3]);
        // No text and no sort: by title.
        sort_local(&mut v, &SearchParams::default(), "");
        assert_eq!(ids(&v), vec![3, 1, 2, 4]);
    }

    #[test]
    fn airing_or_recently_aired_mappings_are_live() {
        // 2026-10-25 00:00 UTC.
        let now = seiton_core::date::days_from_civil(2026, 10, 25) * DAY;
        let aired = |date: &str| {
            let mut m = AnimeMapping::default();
            m.episodes.insert(
                "1".into(),
                seiton_mapping::EpisodeMeta {
                    air_date: Some(date.into()),
                    ..Default::default()
                },
            );
            m
        };
        let with_status = |s| {
            let mut a = anime(1, "Frieren");
            a.status = Some(s);
            a
        };
        let releasing = with_status(AiringStatus::Releasing);
        let finished = with_status(AiringStatus::Finished);
        assert!(mapping_is_live(Some(&releasing), None, now));
        assert!(!mapping_is_live(Some(&finished), None, now));
        assert!(!mapping_is_live(None, None, now));
        // A finale a few days ago, an episode next week: still changing.
        assert!(mapping_is_live(
            Some(&finished),
            Some(&aired("2026-10-20")),
            now
        ));
        assert!(mapping_is_live(None, Some(&aired("2026-11-01")), now));
        assert!(!mapping_is_live(
            Some(&finished),
            Some(&aired("2026-09-01")),
            now
        ));
        assert!(!mapping_is_live(None, Some(&aired("2026-00-00")), now));
    }
}
