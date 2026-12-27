//! Smart search for the "Find torrents" drawer (12.3).

use super::check::feed_error_text;
use super::{SearchRequest, SearchResponse, TorrentService};
use crate::feed::{extract_all, parse_rss};
use crate::lookup::mapping_offset;
use crate::model::{FeedSource, TorrentItem};
use crate::net::{FeedFetch, fetch_feed};
use crate::repo::Snapshot;
use crate::search::{
    ProviderTorrent, QuerySyntax, SearchMedia, TorrentPreview, animetosho_url, merge_results,
    nekobt_english_query, nekobt_url, nyaa_url, preview, provider_settings, search_cache_ttl,
    search_url, simple_cache_key, smart_cache_key, smart_query,
};
use crate::util::sha1_hex;
use futures_util::future::join_all;
use seiton_core::AiringStatus;
use std::collections::HashSet;

/// The query provider `p` is searched with; [`TorrentService::provider_search`] builds its
/// URLs from the same text. A smart search's absolute-number fallback is not included.
fn provider_query(p: &FeedSource, media: &SearchMedia, req: &SearchRequest) -> String {
    if req.smart && provider_settings(&p.id, p.search_url.is_some()).can_smart_search {
        return smart_query(media, &req.options, QuerySyntax::for_provider(&p.id)).0;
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

impl TorrentService {
    // ---- smart search (12.3) ----------------------------------------------------------------

    /// The Feed tab query for "Search the feed for this anime" (#103 item 6, #196): the
    /// drawer's smart query rebuilt in the feed source's syntax, so the episode and the other
    /// titles carry over. A plain search or a source without smart search gets the typed query,
    /// else the anime's search title.
    pub fn feed_search_query(&self, req: &SearchRequest) -> String {
        let Some(anime) = self.anime_view(req.media_id) else {
            return req.options.query.trim().to_string();
        };
        let smart_source = self
            .feed_search_source()
            .filter(|p| provider_settings(&p.id, p.search_url.is_some()).can_smart_search);
        if req.smart
            && let Some(p) = smart_source
        {
            let offset = mapping_offset(self.inner.db.store(), req.media_id);
            let media = SearchMedia::from_view(&anime, offset);
            return smart_query(&media, &req.options, QuerySyntax::for_provider(&p.id)).0;
        }
        let typed = req.options.query.trim();
        if typed.is_empty() {
            anime.search_title()
        } else {
            typed.to_string()
        }
    }

    /// Search torrents for an anime (the "Find torrents" drawer).
    pub async fn search_torrents(&self, req: SearchRequest) -> Result<SearchResponse, String> {
        let anime = self.anime_view(req.media_id).ok_or("Unknown anime")?;
        let offset = mapping_offset(self.inner.db.store(), req.media_id);
        let media = SearchMedia::from_view(&anime, offset);
        let sources = self.sources();
        let mut providers: Vec<FeedSource> = req
            .providers
            .iter()
            .filter_map(|id| sources.iter().find(|s| &s.id == id).cloned())
            .collect();
        if providers.is_empty() {
            let default = self.settings_snapshot().discovery.search_source_id;
            providers.extend(sources.iter().find(|s| s.id == default).cloned());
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
        let response = SearchResponse {
            torrents,
            stale: false,
            fetched_at: now,
            query,
            broadened,
        };
        let releasing = media.status == Some(AiringStatus::Releasing);
        // Keyed off the request, so a broadened result keeps the 1-minute TTL (12.3).
        let no_previews = req.smart && response.torrents.iter().all(|t| t.episode.is_none());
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
        torrents
            .into_iter()
            .map(|mut t| {
                let parsed = crate::model::ParsedRelease::parse(&t.name);
                let mut range = None;
                if let Some(i) = ident.identify(&parsed, &t.name)
                    && i.media_id == anime.id
                {
                    t.confirmed = wanted == 0 || i.episode.is_some_and(|e| e.1 == wanted);
                    range = i.episode;
                }
                let p = if req.smart {
                    preview(t, media, wanted, media.absolute_season_offset > 0)
                } else {
                    TorrentPreview {
                        torrent: t,
                        episode: None,
                        range: None,
                    }
                };
                TorrentPreview { range, ..p }
            })
            .collect()
    }

    pub(super) async fn provider_search(
        &self,
        p: &FeedSource,
        media: &SearchMedia,
        req: &SearchRequest,
    ) -> Result<Vec<TorrentItem>, String> {
        let settings = provider_settings(&p.id, p.search_url.is_some());
        let mut urls = Vec::new();
        // The absolute-number fallback only runs when the searches before it found little.
        let mut fallback = None;
        if req.smart && settings.can_smart_search {
            let (q, abs) = smart_query(media, &req.options, QuerySyntax::for_provider(&p.id));
            let mk = |q: &str| match p.id.as_str() {
                "nyaa" => nyaa_url(q),
                "nekobt" => nekobt_url(q),
                _ => animetosho_url(q),
            };
            urls.push(mk(&q));
            if p.id == "nekobt" {
                urls.extend(nekobt_english_query(media, &req.options).map(|q| mk(&q)));
            }
            fallback = abs.map(|q| mk(&q));
        } else if let Some(t) = p.search_url.as_ref().filter(|t| t.contains("%title%")) {
            urls.push(search_url(t, &provider_query(p, media, req)));
        } else {
            let latest = self.fetch_latest_items(p).await?;
            let q = provider_query(p, media, req);
            return Ok(crate::search::filter_latest(&latest, &q));
        }
        let mut out: Vec<TorrentItem> = Vec::new();
        for url in &urls {
            out.extend(self.fetch_items(p, url).await?);
        }
        if let Some(url) = fallback.filter(|_| out.len() < 3) {
            out.extend(self.fetch_items(p, &url).await?);
        }
        let mut seen = HashSet::new();
        out.retain(|t| seen.insert(t.key.clone()));
        Ok(out)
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
                let raw = parse_rss(&body).map_err(|e| feed_error_text(&e, url))?;
                Ok(extract_all(&raw, p, url, &self.trackers()))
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
