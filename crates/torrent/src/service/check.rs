//! Feed checks: fetching, examining and showing the feed (2, 7).

use super::{FeedData, TorrentEvent, TorrentService};
use crate::download::{DownloadOrigin, sort_for_download};
use crate::examine::{ExamineContext, ReleaseIdentifier, apply_marks, examine};
use crate::feed::{FeedError, extract_all, parse_rss};
use crate::lookup::StoreSnapshot;
use crate::model::{ExaminedFeed, FeedSource, SnapshotLookup};
use crate::net::{FeedFetch, fetch_feed};
use crate::notify;
use crate::repo::Snapshot;
use crate::search::search_url;
use crate::settings::NewAction;
use crate::util::url_host;
use seiton_core::FuzzyDate;
use std::collections::HashSet;
use std::sync::Arc;

impl TorrentService {
    // ---- lookup / examine ------------------------------------------------------------------

    pub(super) fn store_snapshot(&self) -> StoreSnapshot {
        StoreSnapshot::read(
            self.inner.db.store(),
            self.inner.db.all_anime_prefs().unwrap_or_default(),
        )
    }

    /// Current anime views (built from the store).
    pub fn anime_lookup(&self) -> SnapshotLookup {
        let (lang, available) = {
            let st = self.state();
            (st.config.title_language, st.available.clone())
        };
        self.store_snapshot().lookup(lang, &available)
    }

    pub(super) fn today(&self) -> FuzzyDate {
        let off = self.state().config.utc_offset_secs;
        seiton_core::date::local_today(self.now(), off)
    }

    pub(super) fn identifier(&self, snap: &StoreSnapshot) -> Arc<dyn ReleaseIdentifier> {
        if let Some(i) = self.state().identifier.clone() {
            return i;
        }
        let include = self.state().settings.identify.include_cached_airing;
        let id: Arc<dyn ReleaseIdentifier> =
            Arc::new(snap.identifier(self.inner.db.store(), include, self.today()));
        self.state().identifier = Some(id.clone());
        id
    }

    pub(super) fn examine_data(&self, data: &FeedData) -> ExaminedFeed {
        let snap = self.store_snapshot();
        let (lang, available, user, s) = {
            let st = self.state();
            (
                st.config.title_language,
                st.available.clone(),
                st.config.username.clone(),
                st.settings.clone(),
            )
        };
        let lookup = snap.lookup(lang, &available);
        let ident = self.identifier(&snap);
        let filters = self.filters();
        let archive = self.archive_set();
        let ctx = ExamineContext {
            anime: &lookup,
            identifier: ident.as_ref(),
            filters: &filters,
            filters_enabled: s.filter.enabled,
            archive: &archive,
            debug_trace: s.filter.debug_trace,
            user: &user,
        };
        let mut items = examine(&data.items, &ctx);
        self.note_released_episodes(&items, &lookup);
        let marks = self.state().marks.clone();
        apply_marks(&mut items, &marks);
        ExaminedFeed {
            source_id: data.source_id.clone(),
            query: data.query.clone(),
            channel_title: data.channel_title.clone(),
            fetched_at: data.fetched_at,
            from_cache: data.from_cache,
            error: data.error.clone(),
            items,
        }
    }

    pub(super) fn show(&self, feed: ExaminedFeed) {
        self.state().feed = Arc::new(feed);
        self.emit(TorrentEvent::FeedChanged);
    }

    /// Re-examine the visible data without network (7.8).
    pub(super) fn reexamine(&self) {
        let data = {
            let st = self.state();
            st.search.clone().or_else(|| st.latest.clone())
        };
        let data = match data {
            Some(d) => d,
            None => match self.cached_latest() {
                Some(d) => {
                    self.state().latest = Some(d.clone());
                    d
                }
                None => return,
            },
        };
        let feed = self.examine_data(&data);
        self.show(feed);
    }

    pub(super) fn current_source(&self) -> Option<FeedSource> {
        let id = self.state().settings.discovery.source_id.clone();
        let sources = self.sources();
        sources
            .iter()
            .find(|s| s.id == id)
            .or_else(|| sources.iter().find(|s| s.enabled))
            .cloned()
    }

    pub(super) fn trackers(&self) -> Vec<String> {
        self.state().settings.download.trackers.clone()
    }

    pub(super) fn cached_latest(&self) -> Option<FeedData> {
        let source = self.current_source()?;
        let snap = self.inner.db.snapshot(&source.id, "").ok().flatten()?;
        Some(self.data_from_snapshot(&source, &snap, None))
    }

    pub(super) fn data_from_snapshot(
        &self,
        source: &FeedSource,
        snap: &Snapshot,
        query: Option<String>,
    ) -> FeedData {
        let raw = crate::model::RawFeed {
            title: snap.channel_title.clone(),
            link: snap.channel_link.clone(),
            description: String::new(),
            items: snap.items.clone(),
        };
        FeedData {
            source_id: source.id.clone(),
            query,
            channel_title: snap.channel_title.clone(),
            items: extract_all(&raw, source, &source.latest_url, &self.trackers()),
            fetched_at: Some(snap.fetched_at),
            from_cache: true,
            error: None,
        }
    }

    // ---- fetching --------------------------------------------------------------------------

    /// Fetch `url` for `(source, query_key)`, storing the snapshot. On failure the cached
    /// snapshot (if any) is returned with the error text.
    pub(super) async fn fetch_source(
        &self,
        source: &FeedSource,
        url: &str,
        query_key: &str,
        query: Option<String>,
    ) -> Result<FeedData, (String, Option<Box<FeedData>>)> {
        let snap = self.inner.db.snapshot(&source.id, query_key).ok().flatten();
        let now = self.now();
        let cached = |err: String| {
            let d = snap.as_ref().map(|s| FeedData {
                error: Some(err.clone()),
                ..self.data_from_snapshot(source, s, query.clone())
            });
            (err, d.map(Box::new))
        };
        let fetched = fetch_feed(
            self.inner.http.as_ref(),
            url,
            snap.as_ref().and_then(|s| s.etag.as_deref()),
            snap.as_ref().and_then(|s| s.last_modified.as_deref()),
        )
        .await;
        match fetched {
            Err(e) => Err(cached(e.message)),
            Ok(FeedFetch::NotModified) => match &snap {
                Some(s) => {
                    self.report(self.inner.db.touch_snapshot(&source.id, query_key, now));
                    Ok(FeedData {
                        fetched_at: Some(now),
                        from_cache: false,
                        ..self.data_from_snapshot(source, s, query.clone())
                    })
                }
                None => Err(cached(format!("{} returned no data.", url_host(url)))),
            },
            Ok(FeedFetch::Body {
                body,
                etag,
                last_modified,
                status,
            }) => {
                let raw = parse_rss(&body).map_err(|e| cached(feed_error_text(&e, url)))?;
                let snapshot = Snapshot {
                    source_id: source.id.clone(),
                    query_key: query_key.into(),
                    fetched_at: now,
                    http_status: Some(status),
                    etag,
                    last_modified,
                    channel_title: raw.title.clone(),
                    channel_link: raw.link.clone(),
                    items: raw.items.clone(),
                };
                self.report(self.inner.db.put_snapshot(&snapshot));
                Ok(FeedData {
                    source_id: source.id.clone(),
                    query,
                    channel_title: raw.title.clone(),
                    items: extract_all(&raw, source, url, &self.trackers()),
                    fetched_at: Some(now),
                    from_cache: false,
                    error: None,
                })
            }
        }
    }

    /// One feed check (6.5).
    pub(super) async fn check_feed(&self, manual: bool) {
        let Some(source) = self.current_source() else {
            return;
        };
        let host = url_host(&source.latest_url);
        if manual {
            self.emit(TorrentEvent::Status(format!(
                "Checking new torrents via {host}..."
            )));
        }
        self.emit(TorrentEvent::CheckStarted {
            host: host.clone(),
            manual,
        });
        let result = self
            .fetch_source(&source, &source.latest_url, "", None)
            .await;
        let showing_search = self.state().search.is_some();
        match result {
            Ok(data) => {
                self.state().latest = Some(data.clone());
                let feed = self.examine_data(&data);
                let success = feed.marked().next().is_some();
                let message = if success {
                    "There are new torrents available!"
                } else {
                    "No new torrents found."
                };
                if !manual {
                    self.after_automatic_check(&feed).await;
                }
                if showing_search {
                    self.emit(TorrentEvent::NewResultsAvailable);
                } else {
                    self.show(feed);
                }
                self.emit(TorrentEvent::Status(message.into()));
                self.emit(TorrentEvent::CheckFinished {
                    ok: true,
                    message: message.into(),
                });
            }
            Err((message, cached)) => {
                if let Some(d) = cached {
                    self.state().latest = Some((*d).clone());
                    if !showing_search {
                        let feed = self.examine_data(&d);
                        self.show(feed);
                    }
                }
                self.emit(TorrentEvent::Status(message.clone()));
                self.emit(TorrentEvent::CheckFinished { ok: false, message });
            }
        }
    }

    /// Automatic check side effects: notify or download selected items (18.1, D-14).
    pub(super) async fn after_automatic_check(&self, feed: &ExaminedFeed) {
        let s = self.settings_snapshot();
        let keys: Vec<String> = feed.marked().map(|i| i.item.key.clone()).collect();
        if keys.is_empty() {
            return;
        }
        match s.discovery.new_action {
            NewAction::Notify => {
                let fresh: HashSet<String> = self
                    .report(self.inner.db.notify_new(&keys, self.now()))
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let items: Vec<_> = feed
                    .marked()
                    .filter(|i| fresh.contains(&i.item.key))
                    .collect();
                let lookup = self.anime_lookup();
                if let Some(n) = notify::new_torrents(&items, &lookup) {
                    self.emit(TorrentEvent::Notify(n));
                }
            }
            NewAction::Download => {
                let mut items: Vec<_> = feed.marked().collect();
                sort_for_download(&mut items, &s.download);
                self.enqueue_examined(&items, DownloadOrigin::FilterAuto);
            }
        }
    }

    pub(super) async fn run_search(&self, title: String) {
        let s = self.settings_snapshot();
        let sources = self.sources();
        let source = sources
            .iter()
            .find(|x| x.id == s.discovery.search_source_id)
            .or_else(|| sources.first())
            .cloned();
        let Some(mut source) = source else { return };
        let template = if s.discovery.search_url_override.trim().is_empty() {
            source.search_url.clone().unwrap_or_default()
        } else {
            s.discovery.search_url_override.clone()
        };
        if !s.discovery.search_url_override.trim().is_empty() {
            source.kind = None;
        }
        let query_key = format!("q:{}", title.trim().to_lowercase());
        let result = if template.contains("%title%") {
            let url = search_url(&template, &title);
            self.fetch_source(&source, &url, &query_key, Some(title.clone()))
                .await
        } else {
            // No search URL (SubsPlease): filter the latest feed.
            let latest = self.state().latest.clone().or_else(|| self.cached_latest());
            match latest {
                Some(l) => Ok(FeedData {
                    query: Some(title.clone()),
                    items: crate::search::filter_latest(&l.items, &title),
                    ..l
                }),
                None => Err(("No feed to search.".to_string(), None)),
            }
        };
        let data = match result {
            Ok(d) => d,
            Err((msg, cached)) => {
                self.emit(TorrentEvent::Status(msg.clone()));
                cached.map(|d| *d).unwrap_or(FeedData {
                    source_id: source.id.clone(),
                    query: Some(title.clone()),
                    error: Some(msg),
                    ..Default::default()
                })
            }
        };
        self.state().search = Some(data.clone());
        let feed = self.examine_data(&data);
        let success = feed.marked().next().is_some();
        self.show(feed);
        self.emit(TorrentEvent::Status(
            if success {
                "There are new torrents available!"
            } else {
                "No new torrents found."
            }
            .into(),
        ));
    }
}

pub(super) fn feed_error_text(e: &FeedError, url: &str) -> String {
    match e {
        FeedError::HtmlResponse | FeedError::NotRss => {
            format!("{} did not return a valid RSS feed.", url_host(url))
        }
    }
}
