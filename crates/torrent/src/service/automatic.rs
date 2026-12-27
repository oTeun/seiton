//! Downloads from the Schedule (#438): the episodes that are out, searched for and queued by
//! themselves or by a click. What is due is decided in [`crate::follow`], which release is
//! taken in [`crate::pick`].

use super::{SearchRequest, SearchResponse, TorrentEvent, TorrentService};
use crate::carry::{CarryOver, carry_over};
use crate::download::{DownloadOrigin, DownloadRequest, DownloadState, download_path};
use crate::follow::{self, EpisodeState, Show, Tracked, Wanted};
use crate::model::{AnimeLookup, AnimeView, MediaId, MyStatus};
use crate::notify;
use crate::pick::{Pick, Want, Wishes, best_first, pick};
use crate::search::{SmartSearchOptions, TorrentPreview, provider_settings};
use crate::settings::TorrentSettings;
use seiton_core::schedule::on_schedule;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

const DAY: i64 = 86_400;

/// What a search for one episode came to.
enum Found {
    Take(Box<TorrentPreview>),
    /// It is out, but nothing fits.
    Choose,
    NotOut,
}

impl Want {
    /// The episodes a download for it has.
    fn range(self) -> (u32, u32) {
        match self {
            Want::Episode(n) => (n, n),
            Want::Movie => (1, 1),
            Want::Show(last) => (1, last),
        }
    }
}

impl TorrentService {
    // ---- what a show has of its own -------------------------------------------------------------

    pub fn shows(&self) -> HashMap<MediaId, Show> {
        self.inner.db.shows().unwrap_or_default()
    }

    /// Change what a show has of its own; downloads and the searches follow at once.
    pub fn edit_show(&self, id: MediaId, f: impl FnOnce(&mut Show)) {
        let before = self.shows().remove(&id).unwrap_or_default();
        let mut show = before.clone();
        f(&mut show);
        if show == before {
            return;
        }
        if show.downloads && !before.downloads && show.since.is_some() {
            // Not what came out while they were off.
            show.since = Some(self.now());
        }
        self.report(self.inner.db.save_shows([(&id, &show)]));
        self.report(self.inner.db.search_again(Some(id)));
        self.follow_again();
        self.emit(TorrentEvent::AutomaticChanged);
    }

    /// Take this group and quality for a show from now on (the star).
    pub fn prefer_release(&self, id: MediaId, group: &str, quality: &str) {
        self.edit_show(id, |show| {
            show.wishes.groups = vec![group.trim().to_string()];
            show.wishes.groups.retain(|g| !g.is_empty());
            show.wishes.quality = quality.trim().to_string();
        });
    }

    /// The releases a show takes: its own wishes, then those of Settings > Torrents.
    pub fn wishes(&self, id: MediaId) -> Wishes {
        let own = self.shows().remove(&id).unwrap_or_default().wishes;
        own.or_general(&self.state().settings.automatic.wishes)
    }

    // ---- the Schedule ---------------------------------------------------------------------------

    /// The list, the schedule, the settings or the library changed: look again at what is due.
    pub(super) fn follow_again(&self) {
        self.state().followed_at = Some(0);
        self.wake();
    }

    /// The air times changed.
    pub fn schedule_changed(&self) {
        self.follow_again();
    }

    /// The shows, after noting which came on the Schedule and which left it.
    fn sync_shows(&self) -> HashMap<MediaId, Show> {
        let now = self.now();
        let s = self.settings_snapshot().automatic;
        let adult_hidden = !self.state().config.show_adult;
        let store = self.inner.db.store();
        let mut shows = self.shows();
        let is_adult = |id| {
            let anime = store.get_anime(id).ok().flatten();
            anime.is_some_and(|a| a.is_nsfw())
        };
        let mut on: HashSet<MediaId> = HashSet::new();
        if s.enabled {
            // An unreadable list is not an empty one.
            let Some(entries) = self.report(store.list_entries()) else {
                return HashMap::new();
            };
            for e in entries {
                if on_schedule(e.status, &s.hidden_statuses, false)
                    && !(adult_hidden && is_adult(e.anime_id))
                {
                    on.insert(e.anime_id);
                }
            }
        }
        let mut changed: HashSet<MediaId> = HashSet::new();
        for id in &on {
            let show = shows.entry(*id).or_default();
            if show.since.is_none() {
                show.since = Some(now);
                changed.insert(*id);
            }
        }
        for (id, show) in &mut shows {
            if show.since.is_some() && !on.contains(id) {
                show.since = None;
                changed.insert(*id);
            }
        }
        if !changed.is_empty() {
            let rows = shows.iter().filter(|(id, _)| changed.contains(id));
            self.report(self.inner.db.save_shows(rows));
            self.emit(TorrentEvent::AutomaticChanged);
        }
        shows
    }

    /// The episodes to search for, the soonest first.
    pub(super) fn followed(&self) -> Vec<Wanted> {
        let shows = self.sync_shows();
        if self.search_source().is_none() || shows.values().all(|s| s.since.is_none()) {
            return Vec::new();
        }
        let now = self.now();
        let store = self.inner.db.store();
        let past = now - follow::FILM_GIVE_UP_SECS - i64::from(follow::MAX_OFFSET_HOURS) * 3600;
        let rows = self.report(store.airing_between(past, now + 60 * DAY));
        let rows = rows.unwrap_or_default();
        let ids: HashSet<MediaId> = rows
            .iter()
            .filter(|r| {
                let since = shows.get(&r.anime_id).and_then(|s| s.since);
                since.is_some_and(|since| r.airing_at >= since)
            })
            .map(|r| r.anime_id)
            .collect();
        let ids: Vec<MediaId> = ids.into_iter().collect();
        let Some(tracked) = self.report(self.inner.db.tracked()) else {
            return Vec::new();
        };
        let mut lookup = self.anime_views(&ids);
        lookup.available = self.state().library.available.clone();
        follow::wanted(
            &rows,
            &shows,
            &lookup,
            &tracked,
            &self.covered_episodes(),
            now,
        )
    }

    /// Episode ranges with a download, also one that failed: that is for the user to retry.
    fn covered_episodes(&self) -> Vec<(MediaId, u32, u32)> {
        self.downloads()
            .into_iter()
            .filter(|d| d.state != DownloadState::Cancelled)
            .filter_map(|d| Some((d.media_id?, d.episode?.0, d.episode?.1)))
            .collect()
    }

    /// Search for every episode that is due and queue what is found. The app closing leaves the
    /// rest due.
    pub(super) async fn run_followed(&self) {
        let now = self.now();
        let due: Vec<Wanted> = self
            .followed()
            .into_iter()
            .take_while(|w| w.at <= now)
            .collect();
        let mut titles = Vec::new();
        let mut interrupted = false;
        for (n, w) in due.iter().enumerate() {
            if n > 0 {
                // Two requests a second per source.
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let search = self.find_release(w.id, w.want, true);
            let Some(found) = self.unless_closing(search).await else {
                interrupted = true;
                break;
            };
            // Switched off, watched or downloaded by hand meanwhile.
            let same = |f: &Wanted| (f.id, f.episode) == (w.id, w.episode);
            if !self.followed().iter().any(same) {
                continue;
            }
            let now = self.now();
            let again = w.again(now).unwrap_or(i64::MAX);
            let before = self.inner.db.tracked().unwrap_or_default();
            let before = before.get(&(w.id, w.episode)).map(|t| t.state);
            let mut range = (w.episode, w.episode);
            let (state, next_at) = match found {
                Ok(Found::Take(t)) => {
                    range = self.enqueue_release(w.id, w.want, &t, DownloadOrigin::FilterAuto);
                    titles.push(self.episode_title(w.id, w.want));
                    (EpisodeState::Taken, now)
                }
                Ok(Found::Choose) => (EpisodeState::Choose, again),
                Ok(Found::NotOut) => (before.unwrap_or(EpisodeState::Searching), again),
                Err(e) => {
                    tracing::warn!("automatic downloads: {e}");
                    // Not a search a film had: its next one can be months away.
                    let again = again.min(now + 6 * 3600);
                    (before.unwrap_or(EpisodeState::Searching), again)
                }
            };
            let track = Tracked { state, next_at };
            // A release that was taken can have more episodes.
            self.report(self.inner.db.track(w.id, range, track, now));
            if before != Some(state) {
                self.emit(TorrentEvent::AutomaticChanged);
            }
        }
        if let Some(n) = notify::automatic_downloads(&titles, self.queue_held()) {
            self.emit(TorrentEvent::Notify(n));
        }
        if !titles.is_empty() {
            self.emit(TorrentEvent::DownloadsChanged);
        }
        let next = if interrupted {
            Some(self.now())
        } else {
            self.followed().first().map(|w| w.at)
        };
        self.state().followed_at = next;
        let choices = self.find_choices();
        if std::mem::replace(&mut self.state().choices, choices.clone()) != choices {
            self.emit(TorrentEvent::AutomaticChanged);
        }
    }

    /// Episodes that are out, but only in releases that do not fit: the user has to choose.
    /// As the last search left it.
    pub fn needs_choice(&self) -> Vec<(MediaId, u32)> {
        self.state().choices.clone()
    }

    fn find_choices(&self) -> Vec<(MediaId, u32)> {
        let tracked = self.inner.db.tracked().unwrap_or_default();
        if !tracked.values().any(|t| t.state == EpisodeState::Choose) {
            return Vec::new();
        }
        let now = self.now();
        self.followed()
            .iter()
            .filter(|w| {
                tracked
                    .get(&(w.id, w.episode))
                    .is_some_and(|t| follow::needs_choice(t.state, w.start, w.aired_at, now))
            })
            .map(|w| (w.id, w.episode))
            .collect()
    }

    // ---- one release ----------------------------------------------------------------------------

    async fn search_for(
        &self,
        id: MediaId,
        want: Want,
        fresh: bool,
    ) -> Result<SearchResponse, String> {
        let source = self
            .search_source()
            .ok_or("Choose where to search in Settings \u{203a} Torrents.")?;
        let smart = provider_settings(&source.id, source.search_url.is_some()).can_smart_search;
        self.search_torrents(SearchRequest {
            media_id: id,
            providers: vec![source.id],
            smart,
            options: SmartSearchOptions {
                batch: matches!(want, Want::Show(_)),
                episode_number: want.search_episode(),
                ..Default::default()
            },
            fresh,
        })
        .await
    }

    /// Search for `want` and choose: the only way a release downloads without being picked.
    async fn find_release(&self, id: MediaId, want: Want, fresh: bool) -> Result<Found, String> {
        let mut r = self.search_for(id, want, fresh).await?;
        if r.stale {
            return Err("You are offline.".into());
        }
        Ok(match pick(&r.torrents, want, &self.wishes(id)) {
            Pick::Take(ix) => Found::Take(Box::new(r.torrents.swap_remove(ix))),
            Pick::Choose => Found::Choose,
            Pick::NotOut => Found::NotOut,
        })
    }

    /// Every release that certainly is `want`, the one Seiton would take first.
    pub async fn releases(&self, id: MediaId, want: Want) -> Result<Vec<TorrentPreview>, String> {
        let r = self.search_for(id, want, false).await?;
        Ok(best_first(r.torrents, want, &self.wishes(id)))
    }

    /// What a click on episode `n` looks for: the film, or the episode.
    pub fn want_episode(&self, id: MediaId, n: u32) -> Want {
        self.anime_view(id)
            .map_or(Want::Episode(n), |a| follow::want_of(&a, n))
    }

    /// A click on an episode without a file: download the release an automatic download would
    /// take. `false`: there is none, or nowhere to search, so the user has to look.
    pub async fn download_episode(&self, id: MediaId, want: Want) -> Result<bool, String> {
        if self.search_source().is_none() {
            return Ok(false);
        }
        let Found::Take(t) = self.find_release(id, want, false).await? else {
            return Ok(false);
        };
        self.download_release(id, want, &t);
        Ok(true)
    }

    /// Download a release the user picked for `want`.
    pub fn download_release(&self, id: MediaId, want: Want, t: &TorrentPreview) {
        let range = self.enqueue_release(id, want, t, DownloadOrigin::Search);
        self.taken(id, range);
        self.emit(TorrentEvent::DownloadsChanged);
    }

    /// The user chose or queued a release: its episodes are not searched for any more.
    pub(super) fn taken(&self, id: MediaId, episodes: (u32, u32)) {
        let now = self.now();
        let track = Tracked {
            state: EpisodeState::Taken,
            next_at: now,
        };
        self.report(self.inner.db.track(id, episodes, track, now));
        self.follow_again();
        self.emit(TorrentEvent::AutomaticChanged);
    }

    /// Where a download of `anime` goes (14.3, [`download_path`]); the drawer shows the same.
    pub fn destination(&self, anime: Option<&AnimeView>, title: &str) -> Option<(PathBuf, bool)> {
        let st = self.state();
        let found = anime.and_then(|a| st.library.folders.get(&a.id));
        let found = found.map(PathBuf::as_path);
        download_path(
            anime,
            title,
            &st.settings.download,
            &st.library.roots,
            found,
        )
    }

    /// The episodes inside.
    fn enqueue_release(
        &self,
        id: MediaId,
        want: Want,
        t: &TorrentPreview,
        origin: DownloadOrigin,
    ) -> (u32, u32) {
        let item = &t.torrent.item;
        let range = match want {
            Want::Episode(_) => t.range.unwrap_or(want.range()),
            Want::Movie | Want::Show(_) => want.range(),
        };
        let mut req = DownloadRequest::from_item(item, Some(id), Some(range), origin);
        if let Some((p, assign)) = self.destination(self.anime_view(id).as_ref(), "") {
            req.destination = Some(p);
            req.assign_folder = assign;
        }
        req.client = self.settings_snapshot().download.client;
        self.enqueue(req, self.now());
        self.wake();
        range
    }

    /// "Title · 19" for notifications.
    fn episode_title(&self, id: MediaId, want: Want) -> String {
        let title = self
            .anime_view(id)
            .map_or_else(|| format!("Anime {}", id.0), |a| a.preferred_title);
        match want {
            Want::Episode(n) => format!("{title} \u{b7} {n}"),
            Want::Movie => title,
            Want::Show(last) => format!("{title} \u{b7} 1\u{2013}{last}"),
        }
    }

    // ---- once, after the update -------------------------------------------------------------------

    /// The filters decided what downloaded; now the Schedule does. What they said about
    /// releases comes along, and nothing downloads that did not before.
    pub(super) fn carry_filters(&self, mut s: TorrentSettings) {
        let db = &self.inner.db;
        let (Some(filters), Some(mut shows)) = (self.report(db.filters()), self.report(db.shows()))
        else {
            return; // The next start tries again.
        };
        let lookup = self.anime_lookup();
        // A new install has no filters and nothing to take along.
        let carried = if filters.is_empty() && !s.filter.filters_initialized {
            CarryOver::default()
        } else {
            carry_over(&filters, &lookup)
        };
        s.automatic.wishes = carried.wishes;
        for (id, show) in carried.shows {
            let since = shows.get(&id).and_then(|s| s.since);
            shows.insert(id, Show { since, ..show });
        }
        if s.automatic.enabled {
            // An episode of the last day may not have been checked for before the update.
            let since = self.now() - DAY;
            for id in lookup.list_ids() {
                if lookup
                    .anime(id)
                    .is_some_and(|a| a.my_status == MyStatus::Watching)
                {
                    shows.entry(id).or_default().since.get_or_insert(since);
                }
            }
            if !carried.dropped.is_empty() {
                let mut notice = db.rules_notice().unwrap_or_default();
                notice.dropped = carried.dropped;
                self.report(db.set_rules_notice(Some(&notice)));
            }
        }
        if self.report(db.save_shows(&shows)).is_none() {
            return;
        }
        s.automatic.filters_migrated = true;
        self.report(db.save_settings(&s));
        self.state().settings = s;
        self.emit(TorrentEvent::SettingsChanged);
    }
}
