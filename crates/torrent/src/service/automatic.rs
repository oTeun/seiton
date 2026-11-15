//! Automatic downloads (8.11, #165): group searches during a check, the planner after it, and
//! waiting releases that come due. The decisions are in [`crate::automatic`].

use super::feed::archive_entry;
use super::{TorrentEvent, TorrentService};
use crate::automatic::{
    CheckSummary, DueStep, Plan, PlanInput, Rank, Step, VIA_SEARCH, Waiting, due, episode_title,
    group_queries, next_due, plan, summarize,
};
use crate::download::{DownloadOrigin, DownloadState, sort_for_download};
use crate::filter::EvalCtx;
use crate::model::{ExaminedFeed, ExaminedItem, FeedSource, MediaId, SnapshotLookup, TorrentItem};
use crate::notify;
use crate::search::search_url;
use std::collections::HashSet;
use std::time::Duration;

impl TorrentService {
    /// Releases waiting for a better one (8.11.2), soonest first.
    pub fn waiting(&self) -> Vec<Waiting> {
        self.inner.db.waiting().unwrap_or_default()
    }

    /// The last check's outcome (8.11.4).
    pub fn last_check(&self) -> Option<CheckSummary> {
        self.inner.db.last_check()
    }

    /// Downloads > Waiting > "Download now": stop waiting and download the best release so far.
    pub fn download_waiting_now(&self, id: i64) {
        let Some(w) = self.waiting().into_iter().find(|w| w.id == id) else {
            return;
        };
        self.report(self.inner.db.delete_waiting(id));
        self.enqueue_examined(&[&w.item], DownloadOrigin::FilterAuto);
        self.emit(TorrentEvent::AutomaticChanged);
    }

    /// Downloads > Waiting > "Skip": drop the episode's waiting release and archive it as
    /// discarded, so the next check does not pick it up again.
    pub fn skip_waiting(&self, id: i64) {
        let Some(w) = self.waiting().into_iter().find(|w| w.id == id) else {
            return;
        };
        self.report(self.inner.db.delete_waiting(id));
        let entry = archive_entry(
            &w.item.item,
            w.item.media_id,
            w.item.episode,
            "discarded",
            self.now(),
        );
        self.archive_add(&[entry]);
        let mut st = self.state();
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
        self.emit(TorrentEvent::AutomaticChanged);
        self.wake();
    }

    /// 8.11.3: search `source` for the release groups named in filters. Returns the new items
    /// (tagged with [`VIA_SEARCH`]) and how many searches ran. Failures are skipped.
    pub(super) async fn group_search_items(
        &self,
        source: &FeedSource,
        known: &[TorrentItem],
    ) -> (Vec<TorrentItem>, usize) {
        let s = self.settings_snapshot();
        let Some(template) = source
            .search_url
            .clone()
            .filter(|t| s.automatic.group_searches && t.contains("%title%"))
        else {
            return (Vec::new(), 0);
        };
        let mut keys: HashSet<String> = known.iter().map(|i| i.key.clone()).collect();
        let mut out = Vec::new();
        let mut searches = 0;
        for (n, q) in group_queries(&self.filters()).into_iter().enumerate() {
            if n > 0 {
                // Two requests a second per source, as the auto-downloader did (13.4).
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            searches += 1;
            match self.fetch_items(source, &search_url(&template, &q)).await {
                Ok(items) => {
                    for mut it in items {
                        if keys.insert(it.key.clone()) {
                            it.extra.insert(VIA_SEARCH.into(), q.clone());
                            out.push(it);
                        }
                    }
                }
                Err(e) => tracing::warn!("group search {q:?}: {e}"),
            }
        }
        (out, searches)
    }

    /// Episode ranges of downloads that are queued, being added or in the client (#37).
    pub(super) fn active_download_ranges(&self) -> Vec<(MediaId, u32, u32)> {
        self.downloads()
            .into_iter()
            .filter(|d| !matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
            .filter_map(|d| Some((d.media_id?, d.episode?.0, d.episode?.1)))
            .collect()
    }

    /// Lowercase hashes the torrent client has (empty when it cannot be reached).
    async fn client_hashes(&self) -> HashSet<String> {
        let kind = self.settings_snapshot().download.client;
        let Some(c) = self.client_for(kind) else {
            return HashSet::new();
        };
        match c.list().await {
            Ok(list) => list
                .into_iter()
                .map(|t| t.hash.to_ascii_lowercase())
                .collect(),
            Err(e) => {
                tracing::warn!("automatic downloads: could not list client torrents: {e}");
                HashSet::new()
            }
        }
    }

    /// After every successful latest check (8.11.1): with automatic downloads on, download what
    /// the filters selected; with them off, notify on automatic checks as before (18.1). Writes
    /// only after the last await, so a preempted check leaves nothing half-done (2.3). `lookup`
    /// is the one the feed was examined against (#255).
    pub(super) async fn after_check(
        &self,
        feed: &ExaminedFeed,
        lookup: &SnapshotLookup,
        manual: bool,
        searches: usize,
    ) {
        let s = self.settings_snapshot();
        let filters = self.filters();
        let now = self.now();
        if !s.automatic.enabled {
            if !manual && s.automatic.notify {
                self.notify_new(feed, lookup);
            }
            let summary = summarize(&feed.items, None, &[], &filters, lookup, searches, now);
            self.save_summary(summary);
            return;
        }
        let waiting = self.waiting();
        let client_hashes = if feed.marked().next().is_some() || !waiting.is_empty() {
            self.client_hashes().await
        } else {
            HashSet::new()
        };
        let downloading = self.active_download_ranges();
        let user = self.state().config.username.clone();
        let ctx = EvalCtx {
            lookup,
            user: &user,
        };
        let rank = |it: &ExaminedItem| Rank::of(&filters, it, &ctx);
        // Stored ranks lack the Rank filter values and may predate a filter edit (#194).
        let waiting: Vec<Waiting> = waiting
            .into_iter()
            .map(|w| Waiting {
                rank: rank(&w.item),
                ..w
            })
            .collect();
        let p = plan(&PlanInput {
            feed: &feed.items,
            lookup,
            rank: &rank,
            downloading: &downloading,
            client_hashes: &client_hashes,
            waiting: &waiting,
            wait_minutes: s.automatic.wait_minutes,
            now,
        });
        let mut downloaded = self.execute_plan(&p, lookup);
        let due_items = self.execute_due(lookup, &client_hashes, &downloading, now);
        downloaded.extend(due_items.iter().map(|it| episode_title(it, lookup)));
        let waiting = self.waiting();
        let mut summary = summarize(
            &feed.items,
            Some(&p),
            &waiting,
            &filters,
            lookup,
            searches,
            now,
        );
        summary.downloaded = downloaded;
        summary.held = self.queue_held();
        summary
            .waiting
            .retain(|(t, _)| !summary.downloaded.contains(t));
        if s.automatic.notify
            && let Some(n) = notify::automatic_downloads(&summary.downloaded, summary.held)
        {
            self.emit(TorrentEvent::Notify(n));
        }
        self.save_summary(summary);
    }

    /// 18.1 "New torrents available" for selected items not notified before (D-14).
    fn notify_new(&self, feed: &ExaminedFeed, lookup: &SnapshotLookup) {
        let keys: Vec<String> = feed.marked().map(|i| i.item.key.clone()).collect();
        if keys.is_empty() {
            return;
        }
        let fresh: HashSet<String> = self
            .report(self.inner.db.notify_new(&keys, self.now()))
            .unwrap_or_default()
            .into_iter()
            .collect();
        let items: Vec<_> = feed
            .marked()
            .filter(|i| fresh.contains(&i.item.key))
            .collect();
        if let Some(n) = notify::new_torrents(&items, lookup) {
            self.emit(TorrentEvent::Notify(n));
        }
    }

    /// Store the waiting releases and enqueue the downloads (queue order 14.1). Returns the
    /// downloaded episodes as "Title · 19".
    fn execute_plan(&self, p: &Plan, lookup: &SnapshotLookup) -> Vec<String> {
        let mut items: Vec<&ExaminedItem> = Vec::new();
        for step in &p.steps {
            match step {
                Step::Download(it) => items.push(it),
                Step::Wait(w) => {
                    self.report(self.inner.db.save_waiting(w));
                }
                Step::Upgrade { id, item, rank } => {
                    if let Some(w) = self.waiting().into_iter().find(|w| w.id == *id) {
                        let w = Waiting {
                            item: item.clone(),
                            rank: rank.clone(),
                            ..w
                        };
                        self.report(self.inner.db.save_waiting(&w));
                    }
                }
            }
        }
        sort_for_download(&mut items, &self.settings_snapshot().download);
        let titles = items.iter().map(|it| episode_title(it, lookup)).collect();
        self.enqueue_examined_with(&items, DownloadOrigin::FilterAuto, lookup);
        if !p.steps.is_empty() {
            self.emit(TorrentEvent::AutomaticChanged);
        }
        titles
    }

    /// Download or drop the waiting releases that are due. Returns the downloaded items.
    fn execute_due(
        &self,
        lookup: &SnapshotLookup,
        client_hashes: &HashSet<String>,
        downloading: &[(MediaId, u32, u32)],
        now: i64,
    ) -> Vec<ExaminedItem> {
        let s = self.settings_snapshot();
        let steps = due(
            &self.waiting(),
            lookup,
            downloading,
            client_hashes,
            s.automatic.wait_minutes,
            now,
        );
        let mut out = Vec::new();
        for step in &steps {
            match step {
                DueStep::Download { id, item } => {
                    self.report(self.inner.db.delete_waiting(*id));
                    out.push((**item).clone());
                }
                DueStep::Drop { id, .. } => {
                    self.report(self.inner.db.delete_waiting(*id));
                }
            }
        }
        let refs: Vec<&ExaminedItem> = out.iter().collect();
        self.enqueue_examined_with(&refs, DownloadOrigin::FilterAuto, lookup);
        if !steps.is_empty() {
            self.emit(TorrentEvent::AutomaticChanged);
        }
        out
    }

    /// Timer path: waiting releases came due between checks (no feed fetch).
    pub(super) async fn run_due_waiting(&self) {
        let client_hashes = self.client_hashes().await;
        let downloading = self.active_download_ranges();
        let now = self.now();
        let lookup = self.anime_lookup();
        let done = self.execute_due(&lookup, &client_hashes, &downloading, now);
        if done.is_empty() {
            return;
        }
        let titles: Vec<String> = done.iter().map(|it| episode_title(it, &lookup)).collect();
        let held = self.queue_held();
        if let Some(mut summary) = self.last_check() {
            summary.waiting.retain(|(t, _)| !titles.contains(t));
            summary.downloaded.extend(titles.iter().cloned());
            summary.held |= held;
            self.save_summary(summary);
        }
        if self.settings_snapshot().automatic.notify
            && let Some(n) = notify::automatic_downloads(&titles, held)
        {
            self.emit(TorrentEvent::Notify(n));
        }
    }

    /// When the next waiting release is due, while automatic downloads are on.
    pub(super) fn next_waiting_due(&self) -> Option<i64> {
        if !self.settings_snapshot().automatic.enabled {
            return None;
        }
        next_due(&self.waiting())
    }

    fn save_summary(&self, summary: CheckSummary) {
        self.report(self.inner.db.set_last_check(&summary));
        self.emit(TorrentEvent::AutomaticChanged);
    }
}
