//! Feed page commands, filters and the archive.

use super::{TorrentEvent, TorrentService};
use crate::download::{DownloadOrigin, DownloadRequest, download_path, sort_for_download};
use crate::examine::{ExamineContext, apply_marks, refilter};
use crate::filter::{self, Filter};
use crate::model::{
    AnimeLookup, AnimeView, ArchiveSet, ExaminedFeed, MediaId, SnapshotLookup, TorrentItem,
};
use crate::repo::ArchiveEntry;
use std::path::PathBuf;
use std::sync::Arc;

impl TorrentService {
    // ---- feed page commands ----------------------------------------------------------------

    /// The visible feed (latest or search results).
    pub fn feed(&self) -> Arc<ExaminedFeed> {
        self.state().feed.clone()
    }

    /// "Check new torrents" (manual; clears a search view).
    /// Preempts a running automatic check or auto-downloader run; a press while a manual check
    /// runs is coalesced into it (2.3).
    pub fn check_now(&self) {
        let mut st = self.state();
        st.search = None;
        if st.manual_running {
            return;
        }
        st.pending.manual_check = true;
        drop(st);
        self.wake_preempting();
    }

    /// Ctrl+click: show the cached latest feed without network.
    pub fn reload_cached(&self) {
        let mut st = self.state();
        st.search = None;
        st.latest = None;
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// Feed search for a title (9.6).
    pub fn search(&self, title: &str) {
        let title = title.trim().to_string();
        if title.is_empty() {
            return self.clear_search();
        }
        self.emit(TorrentEvent::Status(format!(
            "Searching torrents for \"{title}\"..."
        )));
        self.state().pending.search = Some(title);
        self.wake_preempting();
    }

    /// Feed search with the anime's search title (6.3, MEDIA-13).
    pub fn search_anime(&self, id: MediaId) {
        let title = self.anime_lookup().anime(id).map(|a| a.search_title());
        if let Some(t) = title {
            self.search(&t);
        }
    }

    /// Close the search chip: back to the latest feed.
    pub fn clear_search(&self) {
        let mut st = self.state();
        st.search = None;
        st.pending.reexamine = true;
        drop(st);
        self.wake();
    }

    /// Check (`true`) or uncheck rows (session only).
    pub fn mark(&self, keys: &[String], checked: bool) {
        let mut st = self.state();
        for k in keys {
            st.marks.insert(k.clone(), checked);
        }
        let mut feed = (*st.feed).clone();
        apply_marks(&mut feed.items, &st.marks);
        st.feed = Arc::new(feed);
        let n = st.feed.marked().count();
        drop(st);
        self.emit(TorrentEvent::FeedChanged);
        self.emit(TorrentEvent::Status(if n == 1 {
            "Marked 1 torrent.".into()
        } else {
            format!("Marked {n} torrents.")
        }));
    }

    /// "Discard" (context menu) / "Discard marked" (toolbar): archive and uncheck.
    pub fn discard(&self, keys: &[String]) {
        let items: Vec<_> = {
            let st = self.state();
            keys.iter()
                .filter_map(|k| st.feed.find(k).cloned())
                .collect()
        };
        if items.is_empty() {
            return;
        }
        let now = self.now();
        let entries: Vec<ArchiveEntry> = items
            .iter()
            .map(|i| archive_entry(&i.item, i.media_id, i.episode, "discarded", now))
            .collect();
        self.archive_add(&entries);
        let mut st = self.state();
        for k in keys {
            st.marks.remove(k);
        }
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    pub fn discard_marked(&self) {
        let keys: Vec<String> = self.feed().marked().map(|i| i.item.key.clone()).collect();
        self.discard(&keys);
    }

    /// Quick filter "Discard all torrents for this anime" (D-17: the clicked row's anime).
    pub fn discard_all_for_anime(&self, key: &str) {
        let Some(id) = self.feed().find(key).and_then(|i| i.media_id) else {
            return;
        };
        let mut filters = self.filters();
        let lookup = self.anime_lookup();
        if filter::add_discard_filter(&mut filters, id, &lookup) {
            self.set_filters(filters);
        }
    }

    /// Quick filter "Select this fansub group for this anime".
    pub fn select_fansub(&self, key: &str) {
        let Some(item) = self.feed().find(key).cloned() else {
            return;
        };
        let (Some(id), group) = (item.media_id, item.parsed.release_group.clone()) else {
            return;
        };
        if group.is_empty() {
            return;
        }
        // The anime's Torrent preferences take this release's group and resolution (8.12).
        let mut p = self.torrent_prefs(id).prefs;
        p.group = group;
        p.resolution = item.parsed.video_resolution.clone();
        if p.new_episodes == crate::prefs::NewEpisodes::Never {
            p.new_episodes = crate::prefs::NewEpisodes::LikeOthers;
        }
        self.set_torrent_prefs(id, &p);
    }

    /// Download items by key (Enter / double-click / context menu), whatever their state.
    pub fn download(&self, keys: &[String]) {
        let feed = self.feed();
        let items: Vec<_> = keys.iter().filter_map(|k| feed.find(k)).collect();
        self.enqueue_examined(&items, DownloadOrigin::Manual);
    }

    /// "Download marked torrents" (14.1 ordering).
    pub fn download_marked(&self) {
        let feed = self.feed();
        let mut items: Vec<_> = feed.marked().collect();
        sort_for_download(&mut items, &self.settings_snapshot().download);
        self.enqueue_examined(&items, DownloadOrigin::Manual);
    }

    /// Where a download of `anime` goes (14.3, [`download_path`]); the drawer shows the same.
    pub fn destination(&self, anime: Option<&AnimeView>, title: &str) -> Option<(PathBuf, bool)> {
        let st = self.state();
        download_path(anime, title, &st.settings.download, &st.library.roots)
    }

    pub(super) fn enqueue_examined(
        &self,
        items: &[&crate::model::ExaminedItem],
        origin: DownloadOrigin,
    ) {
        self.enqueue_examined_with(items, origin, &self.anime_lookup());
    }

    /// [`Self::enqueue_examined`] against anime views the caller already has (#255).
    pub(super) fn enqueue_examined_with(
        &self,
        items: &[&crate::model::ExaminedItem],
        origin: DownloadOrigin,
        lookup: &SnapshotLookup,
    ) {
        let s = self.settings_snapshot();
        let now = self.now();
        let mut n = 0;
        for it in items {
            let anime = it.media_id.and_then(|id| lookup.anime(id));
            let mut req = DownloadRequest::from_item(&it.item, it.media_id, it.episode, origin);
            if let Some((p, assign)) = self.destination(anime, &it.parsed.title) {
                req.destination = Some(p);
                req.assign_folder = assign;
            }
            req.client = s.download.client;
            if self
                .report(self.inner.db.enqueue_download(&req, now))
                .flatten()
                .is_some()
            {
                n += 1;
            }
        }
        if n > 0 {
            self.emit(TorrentEvent::DownloadsChanged);
            self.wake();
        }
    }

    // ---- filters ---------------------------------------------------------------------------

    pub fn filters(&self) -> Vec<Filter> {
        self.inner.db.filters().unwrap_or_default()
    }

    /// Replace the filter list (settings OK, import). Re-examines.
    pub fn set_filters(&self, filters: Vec<Filter>) {
        let filters: Vec<Filter> = filters.into_iter().map(Filter::normalized).collect();
        self.report(self.inner.db.replace_filters(&filters));
        let mut st = self.state();
        if !st.settings.filter.filters_initialized {
            st.settings.filter.filters_initialized = true;
            let s = st.settings.clone();
            drop(st);
            self.report(self.inner.db.save_settings(&s));
            st = self.state();
        }
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::FiltersChanged);
        self.wake();
    }

    /// "Reset filters": the six defaults.
    pub fn reset_filters(&self) {
        self.set_filters(filter::default_filters());
    }

    /// An anime's Torrent preferences (8.12) and the other filters that name it.
    pub fn torrent_prefs(&self, id: MediaId) -> crate::prefs::PrefsInFilters {
        crate::prefs::find(&self.filters(), id)
    }

    /// Save an anime's Torrent preferences as its "[Show]" filter. Returns whether the filter
    /// list changed.
    pub fn set_torrent_prefs(&self, id: MediaId, prefs: &crate::prefs::TorrentPrefs) -> bool {
        let mut filters = self.filters();
        let lookup = self.anime_lookup();
        let changed = crate::prefs::save(&mut filters, id, prefs, &lookup);
        if changed {
            self.set_filters(filters);
        }
        changed
    }

    /// Decision trace for one item ("Why is this item selected?").
    pub fn explain(&self, key: &str) -> Vec<crate::model::FilterTrace> {
        let feed = self.feed();
        let Some(item) = feed.find(key) else {
            return Vec::new();
        };
        let lookup = self.anime_lookup();
        let filters = self.filters();
        let archive = self.archive_set();
        let s = self.settings_snapshot();
        let user = self.state().config.username.clone();
        let ident = crate::examine::NoIdentifier;
        let ctx = ExamineContext {
            anime: &lookup,
            identifier: &ident,
            filters: &filters,
            filters_enabled: s.filter.enabled,
            archive: &archive,
            debug_trace: true,
            user: &user,
        };
        // Re-run the whole feed so preferences see their siblings.
        let mut items = feed.items.clone();
        refilter(&mut items, &ctx);
        items
            .into_iter()
            .find(|i| i.item.key == key)
            .map(|i| i.trace)
            .unwrap_or_else(|| item.trace.clone())
    }

    // ---- archive ---------------------------------------------------------------------------

    pub fn archive(&self) -> Vec<ArchiveEntry> {
        self.inner.db.archive().unwrap_or_default()
    }

    pub fn archive_remove(&self, ids: &[i64]) {
        self.report(self.inner.db.archive_remove(ids));
        self.state().pending.reexamine = true;
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    pub fn archive_clear(&self) {
        self.report(self.inner.db.archive_clear());
        let mut st = self.state();
        st.memory_archive = ArchiveSet::default();
        st.pending.reexamine = true;
        drop(st);
        self.emit(TorrentEvent::ArchiveChanged);
        self.wake();
    }

    pub(super) fn archive_add(&self, entries: &[ArchiveEntry]) {
        let limit = self.state().settings.filter.archive_limit;
        if limit == 0 {
            let mut st = self.state();
            for e in entries {
                st.memory_archive.titles.insert(e.title.clone());
                if let Some(h) = &e.info_hash {
                    st.memory_archive.hashes.insert(h.to_ascii_lowercase());
                }
            }
        } else {
            self.report(self.inner.db.archive_add(entries, limit));
        }
    }

    pub(super) fn archive_set(&self) -> ArchiveSet {
        let mut s = self.inner.db.archive_set().unwrap_or_default();
        let st = self.state();
        s.titles.extend(st.memory_archive.titles.iter().cloned());
        s.hashes.extend(st.memory_archive.hashes.iter().cloned());
        s
    }
}

pub(super) fn archive_entry(
    item: &TorrentItem,
    media: Option<MediaId>,
    episode: Option<(u32, u32)>,
    reason: &str,
    now: i64,
) -> ArchiveEntry {
    ArchiveEntry {
        id: 0,
        title: item.title.clone(),
        info_hash: item.info_hash.clone(),
        media_id: media,
        episode: episode.map(|e| e.1),
        source_id: Some(item.source_id.clone()).filter(|s| !s.is_empty()),
        reason: reason.into(),
        created_at: now,
    }
}
