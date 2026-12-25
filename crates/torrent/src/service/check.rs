//! Feed checks: fetching, examining and showing the feed (2, 7).

use super::{FeedData, TorrentEvent, TorrentService};
use crate::examine::{ExamineContext, ReleaseIdentifier, apply_marks, examine};
use crate::feed::{FeedError, extract_all, parse_rss};
use crate::lookup::StoreSnapshot;
use crate::model::{AnimeView, ExaminedFeed, FeedSource, MediaId, SnapshotLookup};
use crate::net::{FeedFetch, fetch_feed};
use crate::repo::Snapshot;
use crate::search::search_url;
use crate::util::url_host;
use seiton_core::FuzzyDate;
use std::sync::Arc;

impl TorrentService {
    // ---- lookup / examine ------------------------------------------------------------------

    pub(super) fn store_snapshot(&self) -> StoreSnapshot {
        StoreSnapshot::read(
            self.inner.db.store(),
            self.inner.db.all_anime_prefs().unwrap_or_default(),
        )
    }

    /// Current anime views (built from the store). Reads the whole anime cache and list, so
    /// never call it on the UI thread (#254); [`Self::anime_views`] is for a few anime.
    pub fn anime_lookup(&self) -> SnapshotLookup {
        self.lookup_from(&self.store_snapshot())
    }

    /// The views of `ids` only, read by id.
    pub fn anime_views(&self, ids: &[MediaId]) -> SnapshotLookup {
        let db = &self.inner.db;
        let prefs = ids
            .iter()
            .filter_map(|id| Some((*id, db.anime_prefs(*id).ok()?)))
            .collect();
        self.lookup_from(&StoreSnapshot::read_ids(db.store(), ids, prefs))
    }

    /// The view of one anime, `None` when it is not cached.
    pub fn anime_view(&self, id: MediaId) -> Option<AnimeView> {
        let db = &self.inner.db;
        let anime = db.store().get_anime(id).ok()??;
        let entry = db.store().get_entry(id).ok().flatten();
        let user = db.store().get_anime_user(id).ok().flatten();
        let prefs = db.anime_prefs(id).ok();
        let (lang, folder) = {
            let st = self.state();
            (
                st.config.title_language,
                st.library.folders.get(&id).cloned(),
            )
        };
        let mut view =
            crate::lookup::anime_view(&anime, entry.as_ref(), user.as_ref(), prefs.as_ref(), lang);
        if view.folder.is_none() {
            view.folder = folder;
        }
        Some(view)
    }

    fn lookup_from(&self, snap: &StoreSnapshot) -> SnapshotLookup {
        let (lang, library) = {
            let st = self.state();
            (st.config.title_language, st.library.clone())
        };
        snap.lookup(lang, &library)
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
        self.examine_with_lookup(data).0
    }

    /// [`Self::examine_data`], with the anime views it was examined against. A feed check hands
    /// them on to the automatic downloads, so the store is read once per check (#255).
    pub(super) fn examine_with_lookup(&self, data: &FeedData) -> (ExaminedFeed, SnapshotLookup) {
        let snap = self.store_snapshot();
        let (lang, library, user, s) = {
            let st = self.state();
            (
                st.config.title_language,
                st.library.clone(),
                st.config.username.clone(),
                st.settings.clone(),
            )
        };
        let lookup = snap.lookup(lang, &library);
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
        let feed = ExaminedFeed {
            source_id: data.source_id.clone(),
            query: data.query.clone(),
            channel_title: data.channel_title.clone(),
            fetched_at: data.fetched_at,
            from_cache: data.from_cache,
            error: data.error.clone(),
            items,
        };
        (feed, lookup)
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

    /// The feed the user chose. None until they choose one: no preset is contacted on its own
    /// (Decisions 21).
    pub(super) fn current_source(&self) -> Option<FeedSource> {
        let id = self.state().settings.discovery.source_id.clone();
        self.sources().into_iter().find(|s| s.id == id)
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
        self.emit(TorrentEvent::CheckStarted {
            host: host.clone(),
            manual,
        });
        let result = self
            .fetch_source(&source, &source.latest_url, "", None)
            .await;
        let showing_search = self.state().search.is_some();
        match result {
            Ok(mut data) => {
                // 8.11.3: releases of the groups filters name, also when they left the newest page.
                let (found, searches) = self.group_search_items(&source, &data.items).await;
                data.items.extend(found);
                self.state().latest = Some(data.clone());
                let (feed, lookup) = self.examine_with_lookup(&data);
                let success = feed.marked().next().is_some();
                let message = if success {
                    "New torrents available."
                } else {
                    "No new torrents found."
                };
                self.after_check(&feed, &lookup, manual, searches).await;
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
                } else if !showing_search {
                    let feed = self.examine_data(&FeedData {
                        source_id: source.id.clone(),
                        error: Some(message.clone()),
                        ..Default::default()
                    });
                    self.show(feed);
                }
                self.emit(TorrentEvent::CheckFinished { ok: false, message });
            }
        }
    }

    /// The source feed searches run on, and the search URL override if one is set (it
    /// replaces the source's own template).
    pub(super) fn feed_search_source(&self) -> Option<(FeedSource, Option<String>)> {
        let s = self.settings_snapshot();
        let sources = self.sources();
        let source = sources
            .iter()
            .find(|x| x.id == s.discovery.search_source_id)
            .or_else(|| sources.iter().find(|x| x.id == s.discovery.source_id))
            .cloned()?;
        let custom = Some(s.discovery.search_url_override).filter(|t| !t.trim().is_empty());
        Some((source, custom))
    }

    pub(super) async fn run_search(&self, title: String) {
        let Some((mut source, custom)) = self.feed_search_source() else {
            return;
        };
        let template = match custom {
            Some(t) => {
                source.kind = None;
                t
            }
            None => source.search_url.clone().unwrap_or_default(),
        };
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
                None => Err((
                    "Check the feed first before searching this source.".to_string(),
                    None,
                )),
            }
        };
        let mut had_error = false;
        let data = match result {
            Ok(d) => d,
            Err((msg, cached)) => {
                had_error = true;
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
        let success = !feed.items.is_empty();
        self.show(feed);
        if !had_error {
            self.emit(TorrentEvent::Status(
                if success {
                    "Matching torrents found."
                } else {
                    "No matching torrents found."
                }
                .into(),
            ));
        }
    }
}

pub(super) fn feed_error_text(e: &FeedError, url: &str) -> String {
    match e {
        FeedError::HtmlResponse | FeedError::NotRss => {
            format!("{} did not return a valid RSS feed.", url_host(url))
        }
    }
}
