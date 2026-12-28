//! Smart search for the "Find torrents" drawer (12.3).

use super::{SearchRequest, SearchResponse, TorrentService};
use crate::clients::ClientFile;
use crate::download::validate_torrent_response;
use crate::examine::is_invalid_anime_type;
use crate::feed::{FeedError, parse_items};
use crate::lookup::{EpisodeIds, analyze_files, analyzer_media, episode_ids, search_media};
use crate::magnet::{TorrentFileEntry, normalize_hash};
use crate::model::{FeedSource, MediaId, TorrentItem};
use crate::net::{FeedFetch, HttpRequest, fetch_feed};
use crate::repo::Snapshot;
use crate::search::{
    FOUND_BY_EPISODE_ID, ProviderTorrent, QuerySyntax, SearchMedia, TorrentPreview,
    animetosho_episode_url, animetosho_url, merge_results, nekobt_english_query,
    nekobt_episode_url, nekobt_url, nyaa_url, preview, provider_settings, search_cache_ttl,
    search_url, simple_cache_key, smart_cache_key, smart_query,
};
use crate::stated::{Names, Says};
use crate::util::{sha1_hex, url_host};
use futures_util::future::join_all;
use seiton_core::AiringStatus;
use std::collections::HashSet;
use std::time::Duration;

/// How long a search waits for the episode mapping before it goes on without.
const MAPPING_TIMEOUT: Duration = Duration::from_secs(8);

/// Concurrent `.torrent` file-list fetches for Find torrents inspection.
pub const INSPECT_CONCURRENCY: usize = 2;
/// Pause between batches of `.torrent` fetches (matches automatic search's 2 req/s limit).
pub const INSPECT_PAUSE: Duration = Duration::from_millis(500);

/// Result of inspecting a single `.torrent`'s file list for a target anime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectOutcome {
    /// File list was parsed (from cache or HTTP) and episodes resolved for the anime.
    Resolved {
        episodes: Vec<u32>,
        video_count: usize,
        from_cache: bool,
    },
    /// HTTP 429 Too Many Requests: stop inspecting remaining rows and keep title answers.
    RateLimited,
    /// Magnet, offline, invalid `.torrent`, or other error: silently keep the title answer.
    Skipped,
}

/// The query provider `p` is searched with; [`TorrentService::provider_search`] builds its
/// URLs from the same text. A smart search's absolute-number fallback is not included.
fn provider_query(p: &FeedSource, media: &SearchMedia, req: &SearchRequest) -> String {
    if req.smart && provider_settings(&p.id, p.search_url.is_some()).can_smart_search {
        return smart_query(media, &req.options, QuerySyntax::for_provider(&p.id)).main;
    }
    if !req.options.query.trim().is_empty() {
        return req.options.query.clone();
    }
    if p.search_url.as_ref().is_some_and(|t| t.contains("%title%")) {
        crate::search::clean_media_title(&media.romaji_title)
    } else {
        media.romaji_title.clone()
    }
}

fn feed_error_text(e: &FeedError, url: &str) -> String {
    match e {
        FeedError::HtmlResponse | FeedError::NotRss => {
            format!("{} did not return a valid RSS feed.", url_host(url))
        }
        FeedError::NotJson => format!("{} did not return search results.", url_host(url)),
    }
}

impl TorrentService {
    // ---- smart search (12.3) ----------------------------------------------------------------

    /// Search torrents for an anime (the "Find torrents" drawer).
    pub async fn search_torrents(&self, req: SearchRequest) -> Result<SearchResponse, String> {
        let anime = self.anime_view(req.media_id).ok_or("Unknown anime")?;
        self.refresh_mapping(req.media_id).await;
        let media = search_media(self.inner.db.store(), &anime, req.options.episode_number);
        let sources = self.sources();
        let mut providers: Vec<FeedSource> = req
            .providers
            .iter()
            .filter_map(|id| sources.iter().find(|s| &s.id == id).cloned())
            .collect();
        if providers.is_empty() {
            providers.extend(self.search_source());
        }
        if providers.is_empty() {
            return Err("Torrent source not found.".into());
        }
        let main = providers[0].id.clone();
        if req.smart
            && !provider_settings(&main, providers[0].search_url.is_some()).can_smart_search
        {
            return Err(format!(
                "{} does not support smart search.",
                providers[0].name
            ));
        }
        let key = format!(
            "{}|{}",
            providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>()
                .join(","),
            if req.smart {
                smart_cache_key(media.id, &req.options)
            } else {
                simple_cache_key(media.id, &req.options.query)
            }
        );
        let now = self.now();
        if !req.fresh
            && let Some((at, ttl, r)) = self.state().search_cache.get(&key).cloned()
            && now - at < ttl
        {
            return Ok(r);
        }
        let mut lists = Vec::new();
        let mut main_error = None;
        let mut raw_items: Vec<TorrentItem> = Vec::new();
        // The request actually run: a smart search that finds nothing is retried once as the
        // plain title search (issue #50).
        let mut run = req.clone();
        let mut broadened = false;
        loop {
            // Every provider is its own site: ask them all at once. Results stay in provider
            // order, so the merge's "first wins" dedupe keeps the main provider's copy.
            let results = join_all(
                providers
                    .iter()
                    .map(|p| self.provider_search(p, &media, &run)),
            )
            .await;
            for (i, result) in results.into_iter().enumerate() {
                match result {
                    Ok(items) => {
                        raw_items.extend(items.iter().cloned());
                        lists.push(
                            items
                                .iter()
                                .map(ProviderTorrent::from_item)
                                .collect::<Vec<_>>(),
                        );
                    }
                    Err(e) if i == 0 => main_error = Some(e),
                    Err(_) => {}
                }
            }
            if run.smart && main_error.is_none() && lists.iter().all(Vec::is_empty) {
                run.smart = false;
                broadened = true;
                lists.clear();
                continue;
            }
            break;
        }
        // After a fallback the drawer shows the plain query that actually ran.
        let query = provider_query(&providers[0], &media, &run);
        let query_key = format!("s:{}", sha1_hex(key.as_bytes()));
        if let Some(e) = main_error {
            // Offline / failure: cached result regardless of TTL (D-29).
            if let Some(snap) = self.inner.db.snapshot(&main, &query_key).ok().flatten() {
                let items: Vec<TorrentItem> = snap
                    .items
                    .iter()
                    .filter_map(|r| serde_json::from_str::<TorrentItem>(&r.description).ok())
                    .collect();
                let torrents = self.previews(
                    items.iter().map(ProviderTorrent::from_item).collect(),
                    &media,
                    &anime,
                    &req,
                );
                return Ok(SearchResponse {
                    torrents,
                    stale: true,
                    fetched_at: snap.fetched_at,
                    query,
                    broadened: false,
                });
            }
            return Err(e);
        }
        let merged = merge_results(lists, &media);
        let torrents = self.previews(merged, &media, &anime, &run);
        self.note_released(&anime, &torrents);
        let response = SearchResponse {
            torrents,
            stale: false,
            fetched_at: now,
            query,
            broadened,
        };
        let releasing = media.status == Some(AiringStatus::Releasing);
        // Keyed off the request, so a broadened result keeps the 1-minute TTL (12.3).
        let no_previews =
            broadened || (req.smart && response.torrents.iter().all(|t| t.episode.is_none()));
        let ttl = search_cache_ttl(response.torrents.is_empty(), no_previews, releasing);
        self.state()
            .search_cache
            .insert(key, (now, ttl, response.clone()));
        // Persist the items for offline use (stored as JSON in the raw description field).
        let snap = Snapshot {
            source_id: main,
            query_key,
            fetched_at: now,
            items: raw_items
                .iter()
                .map(|t| crate::model::RawItem {
                    title: t.title.clone(),
                    description: serde_json::to_string(t).unwrap_or_default(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        self.report(self.inner.db.put_snapshot(&snap));
        Ok(response)
    }

    /// Have the app fetch the episode mapping when it is missing or old: the episode ids, and
    /// names that number the episodes of all seasons through, cannot be placed without it.
    async fn refresh_mapping(&self, id: MediaId) {
        let Some(fetch) = self.state().mapping_fetch.clone() else {
            return;
        };
        if tokio::time::timeout(MAPPING_TIMEOUT, fetch(id))
            .await
            .is_err()
        {
            tracing::debug!("torrent search: no episode mapping in time");
        }
    }

    pub(super) fn previews(
        &self,
        torrents: Vec<ProviderTorrent>,
        media: &SearchMedia,
        anime: &crate::model::AnimeView,
        req: &SearchRequest,
    ) -> Vec<TorrentPreview> {
        let snap = self.store_snapshot();
        let ident = self.identifier(&snap);
        let wanted = req.options.episode_number;
        let (match_media, ep_data) = analyzer_media(self.inner.db.store(), Some(anime.id));
        let names = Names::of(media);
        let mut found: Vec<TorrentPreview> = torrents
            .into_iter()
            .map(|mut t| {
                let parsed = crate::model::ParsedRelease::parse(&t.name);
                let found = ident.identify(&parsed, &t.name);
                let says = names.says(&parsed, wanted);
                t.other = says == Says::Other;
                // The site's own episode decides only when the name does not say which it is: a
                // name that is clearly another episode or anime was filed wrongly.
                let by_id = wanted > 0
                    && t.item.extra.get(FOUND_BY_EPISODE_ID) == Some(&wanted.to_string())
                    && found
                        .as_ref()
                        .is_none_or(|i| i.media_id == anime.id && i.episode.is_none())
                    && !t.other
                    && !parsed.anime_type.iter().any(|t| is_invalid_anime_type(t));
                let mut range = None;
                if by_id {
                    t.confirmed = true;
                } else if let Says::Episode(episodes) = says {
                    t.confirmed = true;
                    range = Some(episodes);
                } else if let Some(i) = found
                    && i.media_id == anime.id
                    && says != Says::Unsure
                {
                    t.confirmed = !t.other
                        && (wanted == 0
                            || i.episode.is_some_and(|e| {
                                e.1 == wanted || crate::search::is_episode(e, wanted)
                            }));
                    range = i.episode;
                }
                // Always run preview() so broadened and non-smart searches still populate batch,
                // group, resolution, and single-episode info from the title.
                let mut p = preview(t, media, wanted, media.absolute_season_offset > 0);
                if by_id {
                    // Several numbers or none: more than the one episode can be inside.
                    if p.torrent.is_batch {
                        p.torrent.confirmed = false;
                    } else {
                        p.episode = Some(wanted);
                        range = Some((wanted, wanted));
                    }
                }
                if let Says::Episode((first, last)) = says
                    && first == last
                {
                    p.episode = Some(first);
                }
                p.range = range;
                // A single-episode result found by episode id needs no .torrent read.
                if (!by_id || p.torrent.is_batch)
                    && let Some(hash) = normalize_hash(&p.torrent.info_hash)
                    && let Ok(Some(files)) = self.inner.db.cached_torrent_files(&hash)
                {
                    let client_files = to_client_files(&files);
                    let analysis = analyze_files(&client_files, &match_media, &ep_data);
                    p.apply_file_episodes(analysis.episodes, analysis.video_count, wanted);
                }
                p
            })
            .collect();
        // Another season is often the better seeded one.
        found.sort_by_key(|p| p.torrent.other);
        found
    }

    /// Inspect a `.torrent` file list (checking the SQLite cache by info hash first) and resolve
    /// the episodes for `media_id`. Never reports errors to the user; stops on HTTP 429.
    pub async fn inspect_torrent_episodes(
        &self,
        media_id: MediaId,
        info_hash: &str,
        link: &str,
    ) -> InspectOutcome {
        let norm = normalize_hash(info_hash);
        if let Some(hash) = &norm
            && let Ok(Some(files)) = self.inner.db.cached_torrent_files(hash)
        {
            let (match_media, ep_data) = analyzer_media(self.inner.db.store(), Some(media_id));
            let analysis = analyze_files(&to_client_files(&files), &match_media, &ep_data);
            return InspectOutcome::Resolved {
                episodes: analysis.episodes,
                video_count: analysis.video_count,
                from_cache: true,
            };
        }
        if link.is_empty() || link.starts_with("magnet:") {
            return InspectOutcome::Skipped;
        }
        let req = HttpRequest {
            max_bytes: 5 * 1024 * 1024,
            timeout: Duration::from_secs(15),
            ..HttpRequest::get(link).header("Accept", "application/x-bittorrent, */*")
        };
        let Ok(resp) = self.inner.http.send(req).await else {
            return InspectOutcome::Skipped;
        };
        if resp.status == 429 {
            return InspectOutcome::RateLimited;
        }
        let Ok(meta) = validate_torrent_response(
            link,
            resp.status,
            resp.header("content-type"),
            resp.header("content-disposition").is_some(),
            &resp.body,
        ) else {
            return InspectOutcome::Skipped;
        };
        let now = self.now();
        let _ = self
            .inner
            .db
            .put_torrent_files_cache(&meta.info_hash, &meta.files, now);
        if let Some(hash) = &norm
            && *hash != meta.info_hash
        {
            let _ = self
                .inner
                .db
                .put_torrent_files_cache(hash, &meta.files, now);
        }
        let (match_media, ep_data) = analyzer_media(self.inner.db.store(), Some(media_id));
        let analysis = analyze_files(&to_client_files(&meta.files), &match_media, &ep_data);
        InspectOutcome::Resolved {
            episodes: analysis.episodes,
            video_count: analysis.video_count,
            from_cache: false,
        }
    }

    /// Inspect up to [`INSPECT_CONCURRENCY`] torrents concurrently, optionally pausing
    /// [`INSPECT_PAUSE`] beforehand (interrupted immediately when `cancelled` / `cancel` fire).
    pub async fn inspect_torrent_batch(
        &self,
        media_id: MediaId,
        items: Vec<(String, String, String)>,
        pause_first: bool,
        cancel: std::sync::Arc<tokio::sync::Notify>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Vec<(String, InspectOutcome)> {
        use std::sync::atomic::Ordering;
        if cancelled.load(Ordering::SeqCst) {
            return Vec::new();
        }
        if pause_first {
            let mut notified = std::pin::pin!(cancel.notified());
            notified.as_mut().enable();
            if cancelled.load(Ordering::SeqCst) {
                return Vec::new();
            }
            tokio::select! {
                _ = tokio::time::sleep(INSPECT_PAUSE) => {}
                _ = notified => return Vec::new(),
            }
        }
        if cancelled.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let futs = items.into_iter().map(|(key, hash, link)| async move {
            let outcome = self.inspect_torrent_episodes(media_id, &hash, &link).await;
            (key, outcome)
        });
        let mut notified = std::pin::pin!(cancel.notified());
        notified.as_mut().enable();
        if cancelled.load(Ordering::SeqCst) {
            return Vec::new();
        }
        tokio::select! {
            out = join_all(futs) => out,
            _ = notified => Vec::new(),
        }
    }

    /// Inspect all `previews` that need file-list resolution in rate-limited batches of
    /// [`INSPECT_CONCURRENCY`], pausing [`INSPECT_PAUSE`] between HTTP batches and stopping on
    /// HTTP 429. Returns `true` if rate-limited.
    pub async fn inspect_previews(
        &self,
        media_id: MediaId,
        wanted: u32,
        previews: &mut [TorrentPreview],
    ) -> bool {
        let targets: Vec<usize> = previews
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.needs_file_inspection().then_some(i))
            .collect();
        let mut fetched_any_http = false;
        for chunk in targets.chunks(INSPECT_CONCURRENCY) {
            if fetched_any_http {
                tokio::time::sleep(INSPECT_PAUSE).await;
            }
            let futs = chunk.iter().map(|&idx| {
                let t = &previews[idx].torrent;
                let hash = t.info_hash.clone();
                let link = t.item.link.clone();
                async move {
                    (
                        idx,
                        self.inspect_torrent_episodes(media_id, &hash, &link).await,
                    )
                }
            });
            let outcomes = join_all(futs).await;
            let mut rate_limited = false;
            fetched_any_http = false;
            for (idx, outcome) in outcomes {
                match outcome {
                    InspectOutcome::Resolved {
                        episodes,
                        video_count,
                        from_cache,
                    } => {
                        if !from_cache {
                            fetched_any_http = true;
                        }
                        previews[idx].apply_file_episodes(episodes, video_count, wanted);
                    }
                    InspectOutcome::RateLimited => {
                        rate_limited = true;
                    }
                    InspectOutcome::Skipped => {}
                }
            }
            if rate_limited {
                return true;
            }
        }
        false
    }

    pub(super) async fn provider_search(
        &self,
        p: &FeedSource,
        media: &SearchMedia,
        req: &SearchRequest,
    ) -> Result<Vec<TorrentItem>, String> {
        let settings = provider_settings(&p.id, p.search_url.is_some());
        let mut urls = Vec::new();
        let mut fallback = None;
        let mut ids = EpisodeIds::default();
        if req.smart && settings.can_smart_search {
            let q = smart_query(media, &req.options, QuerySyntax::for_provider(&p.id));
            let mk = |q: &str| match p.id.as_str() {
                "nyaa" => nyaa_url(q),
                "nekobt" => nekobt_url(q),
                _ => animetosho_url(q),
            };
            urls.push(mk(&q.main));
            urls.extend(q.also.map(|q| mk(&q)));
            if p.id == "nekobt" {
                urls.extend(nekobt_english_query(media, &req.options).map(|q| mk(&q)));
            }
            fallback = q.fallback.map(|q| mk(&q));
            // A typed title is the user's own search.
            let o = &req.options;
            if !o.batch && o.episode_number > 0 && o.query.trim().is_empty() {
                ids = episode_ids(self.inner.db.store(), req.media_id, o.episode_number);
            }
        } else if let Some(t) = p.search_url.as_ref().filter(|t| t.contains("%title%")) {
            urls.push(search_url(t, &provider_query(p, media, req)));
        } else {
            let latest = self.fetch_latest_items(p).await?;
            let q = provider_query(p, media, req);
            return Ok(crate::search::filter_latest(&latest, &q));
        }
        let mut out: Vec<TorrentItem> = Vec::new();
        match p.id.as_str() {
            "animetosho" => {
                if let Some(id) = ids.anidb {
                    out = self.fetch_by_id(p, &animetosho_episode_url(id)).await;
                    let episode = req.options.episode_number.to_string();
                    for t in &mut out {
                        t.extra.insert(FOUND_BY_EPISODE_ID.into(), episode.clone());
                    }
                }
                // Every release of the episode, and nothing else: no need to look by title.
                if !out.is_empty() {
                    return Ok(out);
                }
            }
            "nekobt" => {
                if let Some(id) = ids.tvdb {
                    out = self.fetch_by_id(p, &nekobt_episode_url(id)).await;
                }
            }
            _ => {}
        }
        for url in &urls {
            out.extend(self.fetch_items(p, url).await?);
        }
        let mut seen = HashSet::new();
        out.retain(|t| seen.insert(t.key.clone()));
        if let Some(url) = fallback.filter(|_| out.len() < 3) {
            out.extend(self.fetch_items(p, &url).await?);
            let mut seen = HashSet::new();
            out.retain(|t| seen.insert(t.key.clone()));
        }
        Ok(out)
    }

    /// A search by episode id. A failure finds nothing: the search by title follows, and it
    /// reports a site that is down.
    async fn fetch_by_id(&self, p: &FeedSource, url: &str) -> Vec<TorrentItem> {
        self.fetch_items(p, url).await.unwrap_or_else(|e| {
            tracing::debug!("search by episode id: {e}");
            Vec::new()
        })
    }

    pub(super) async fn fetch_items(
        &self,
        p: &FeedSource,
        url: &str,
    ) -> Result<Vec<TorrentItem>, String> {
        match fetch_feed(self.inner.http.as_ref(), url, None, None)
            .await
            .map_err(|e| e.message)?
        {
            FeedFetch::Body { body, .. } => {
                parse_items(&body, p, url, &self.trackers()).map_err(|e| feed_error_text(&e, url))
            }
            FeedFetch::NotModified => Ok(Vec::new()),
        }
    }

    pub(super) async fn fetch_latest_items(
        &self,
        p: &FeedSource,
    ) -> Result<Vec<TorrentItem>, String> {
        self.fetch_items(p, &p.latest_url).await
    }
}

fn to_client_files(files: &[TorrentFileEntry]) -> Vec<ClientFile> {
    files
        .iter()
        .map(|f| ClientFile {
            index: f.index,
            path: f.path.clone(),
            size: f.size,
        })
        .collect()
}
