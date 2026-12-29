//! Downloads from the Schedule (#438): the episodes that are out, searched for and queued by
//! themselves or by a click. What is due is decided in [`crate::follow`], which release is
//! taken in [`crate::pick`].

use super::{DownloadResult, SearchRequest, SearchResponse, TorrentEvent, TorrentService};
use crate::carry::{CarryOver, carry_over};
use crate::download::{
    DownloadIntent, DownloadOrigin, DownloadRequest, DownloadState, download_path,
};
use crate::follow::{self, EpisodeState, Show, Tracked, Wanted};
use crate::model::{AnimeLookup, AnimeView, MediaId, MyStatus};
use crate::notify;
use crate::pick::{Kind, Pick, Want, Wishes, best_first, pick};
use crate::search::{ProviderTorrent, SmartSearchOptions, TorrentPreview, provider_settings};
use crate::settings::TorrentSettings;
use seiton_core::schedule::on_schedule;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

const DAY: i64 = 86_400;

/// Clears `searching_now` even if the task is dropped on shutdown.
struct SearchingGuard<'a>(&'a TorrentService);

impl Drop for SearchingGuard<'_> {
    fn drop(&mut self) {
        if self.0.state().searching_now.take().is_some() {
            self.0.emit(TorrentEvent::AutomaticChanged);
        }
    }
}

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

    /// The star: take releases like this one for a show from now on. `Wishes::starred` says
    /// which ones have it, and `prefer_release(id, "", "")` takes it off.
    pub fn prefer_like(&self, id: MediaId, t: &ProviderTorrent) {
        self.edit_show(id, |show| show.wishes.star(t));
    }

    /// Take this group and quality for a show from now on, of any kind.
    pub fn prefer_release(&self, id: MediaId, group: &str, quality: &str) {
        self.edit_show(id, |show| {
            show.wishes.kind = Kind::default();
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
        let past = now - follow::FILM_GIVE_UP_SECS;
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

    /// Episodes with a download, also one that failed: that is for the user to retry.
    fn covered_episodes(&self) -> HashSet<(MediaId, u32)> {
        self.downloads()
            .into_iter()
            .filter(|d| d.state != DownloadState::Cancelled)
            .flat_map(|d| {
                let id = d.media_id;
                d.episodes_list()
                    .into_iter()
                    .filter_map(move |ep| Some((id?, ep)))
            })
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
            let (first, last) = w.want.range();
            self.state().searching_now = Some((w.id, first, last));
            self.emit(TorrentEvent::AutomaticChanged);
            let _guard = SearchingGuard(self);
            let search = self.find_release(w.id, w.want, true);
            let Some(found) = self.unless_closing(search).await else {
                interrupted = true;
                break;
            };
            drop(_guard);
            // Switched off, watched or downloaded by hand meanwhile.
            let same = |f: &Wanted| (f.id, f.episode) == (w.id, w.episode);
            if !self.followed().iter().any(same) {
                continue;
            }
            let now = self.now();
            let again = w.again(now).unwrap_or(i64::MAX);
            let before = self.inner.db.tracked().unwrap_or_default();
            let before = before.get(&(w.id, w.episode)).map(|t| t.state);
            let mut episodes = vec![w.episode];
            let (state, next_at) = match found {
                Ok(Found::Take(t)) => {
                    match self.enqueue_release(
                        w.id,
                        w.want,
                        &t,
                        DownloadOrigin::FilterAuto,
                        DownloadIntent::Automatic,
                    ) {
                        super::downloads::EnqueueOutcome::Added { episodes: eps, .. } => {
                            episodes = eps;
                            titles.push(self.episode_title(w.id, w.want));
                            (EpisodeState::Taken, now)
                        }
                        // Skipped (e.g. same torrent already runs with unknown episodes): advance
                        // the next check time like NotOut so the loop does not spin.
                        _ => (before.unwrap_or(EpisodeState::Searching), again),
                    }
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
            self.report(self.inner.db.track_episodes(w.id, &episodes, track, now));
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
        self.refresh_followed_state(interrupted);
    }

    /// Recompute `followed_now`, `choices` and the next wake boundary (search due, patience
    /// boundary, or give-up boundary) without a polling timer.
    fn refresh_followed_state(&self, interrupted: bool) {
        let now = self.now();
        let tracked = self.inner.db.tracked().unwrap_or_default();
        let followed = self.followed();
        let choices: Vec<(MediaId, u32)> = followed
            .iter()
            .filter(|w| {
                tracked
                    .get(&(w.id, w.episode))
                    .is_some_and(|t| follow::needs_choice(t.state, w.aired_at, now))
            })
            .map(|w| (w.id, w.episode))
            .collect();
        let choice_set: HashSet<(MediaId, u32)> = choices.iter().copied().collect();
        let online = self.state().online;
        let followed_now: Vec<(MediaId, u32, u32)> = if online {
            followed
                .iter()
                .filter(|w| w.aired_at <= now && !choice_set.contains(&(w.id, w.episode)))
                .map(|w| {
                    let (lo, hi) = w.want.range();
                    (w.id, lo, hi)
                })
                .collect()
        } else {
            Vec::new()
        };
        let next = if interrupted {
            Some(now)
        } else {
            followed
                .iter()
                .flat_map(|w| {
                    let give_up = w.aired_at + follow::give_up_secs(w.want);
                    let choose_at = tracked
                        .get(&(w.id, w.episode))
                        .filter(|t| t.state == EpisodeState::Choose)
                        .map(|_| w.aired_at + follow::PATIENCE_SECS)
                        .filter(|&at| at > now);
                    let choose_end = tracked
                        .get(&(w.id, w.episode))
                        .filter(|t| t.state == EpisodeState::Choose)
                        .map(|_| w.aired_at + follow::GIVE_UP_SECS)
                        .filter(|&at| at > now && at < give_up);
                    let search_at = (w.at < i64::MAX).then_some(w.at);
                    [search_at, choose_at, choose_end, Some(give_up)]
                        .into_iter()
                        .flatten()
                })
                .min()
        };
        let changed = {
            let mut st = self.state();
            st.followed_at = next;
            let c1 = std::mem::replace(&mut st.choices, choices.clone()) != choices;
            let c2 = std::mem::replace(&mut st.followed_now, followed_now.clone()) != followed_now;
            c1 || c2
        };
        if changed {
            self.emit(TorrentEvent::AutomaticChanged);
        }
    }

    /// Episodes that are out, but only in releases that do not fit: the user has to choose.
    /// As the last search left it.
    pub fn needs_choice(&self) -> Vec<(MediaId, u32)> {
        self.state().choices.clone()
    }

    /// Episodes Seiton is currently looking for by itself (search window open, no pick needed,
    /// online), as `(media_id, first_episode, last_episode)`.
    pub fn followed_episodes(&self) -> Vec<(MediaId, u32, u32)> {
        self.state().followed_now.clone()
    }

    /// Automatic search request currently running, if any.
    pub fn searching_now(&self) -> Option<(MediaId, u32, u32)> {
        self.state().searching_now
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
}

/// Outcome of searching for an undownloaded episode to stream immediately (#400).
#[derive(Clone, Debug)]
pub enum StreamSearchOutcome {
    /// No torrent site configured (Decision 21: ask once, no silent default).
    NoProvider,
    /// One clear best release was queued automatically; start streaming it as soon as ready.
    Started(Box<TorrentPreview>),
    /// Multiple plausible releases; show a short picker and remember the user's choice.
    Choose(Vec<TorrentPreview>),
    /// No viable seeded release found.
    NotFound,
}

/// What there is to stream an episode from.
enum StreamPick {
    Clear(Box<TorrentPreview>),
    Ask(Vec<TorrentPreview>),
    None,
}

impl TorrentService {
    /// Search for an undownloaded episode to play right away (#400):
    /// - Requires the built-in torrent client so playback can stream over `FileStream`.
    /// - If no torrent site is configured, returns [`StreamSearchOutcome::NoProvider`].
    /// - Uses Seiton's real release picker ([`pick`]) plus [`crate::stream_play::pick_clear_release`]
    ///   to auto-start one unambiguous release (calling `taken_episodes` and handling every
    ///   `EnqueueOutcome`), or returns [`StreamSearchOutcome::Choose`] / `NotFound`.
    pub async fn search_and_start_stream(
        &self,
        id: MediaId,
        n: u32,
    ) -> Result<StreamSearchOutcome, String> {
        if self.settings().download.client != crate::settings::ClientKind::Builtin {
            return Err("Streaming requires the built-in torrent client.".into());
        }
        if self.search_source().is_none() {
            return Ok(StreamSearchOutcome::NoProvider);
        }
        let want = self.want_episode(id, n);
        // Seiton picked it before, and has half of it.
        let preloaded = self.preloaded_release(id, n);
        let picked = match preloaded {
            Some(release) => StreamPick::Clear(Box::new(release)),
            None => self.pick_for_stream(id, want).await?,
        };
        match picked {
            StreamPick::Clear(chosen) => {
                let chosen = *chosen;
                let after_id = self.downloads().iter().map(|d| d.id).max().unwrap_or(0);
                match self.enqueue_release(
                    id,
                    want,
                    &chosen,
                    DownloadOrigin::Search,
                    DownloadIntent::ClickSearch { after_id },
                ) {
                    super::downloads::EnqueueOutcome::Added { id: job, episodes }
                    | super::downloads::EnqueueOutcome::Replaced { id: job, episodes } => {
                        // Also with "Start downloads: Manually": it is about to be watched.
                        self.start_download(job);
                        self.taken_episodes(id, &episodes);
                        self.emit(TorrentEvent::DownloadsChanged);
                        Ok(StreamSearchOutcome::Started(Box::new(chosen)))
                    }
                    super::downloads::EnqueueOutcome::StartedHeld(job_id) => {
                        if let Some(d) = self.inner.db.download(job_id).ok().flatten() {
                            self.taken_episodes(id, &d.episodes_list());
                        }
                        self.emit(TorrentEvent::DownloadsChanged);
                        Ok(StreamSearchOutcome::Started(Box::new(chosen)))
                    }
                    super::downloads::EnqueueOutcome::NeedsConfirmReplace => {
                        Ok(StreamSearchOutcome::Choose(vec![chosen]))
                    }
                    super::downloads::EnqueueOutcome::Skipped => Ok(StreamSearchOutcome::NotFound),
                }
            }
            StreamPick::Ask(picks) => Ok(StreamSearchOutcome::Choose(picks)),
            StreamPick::None => Ok(StreamSearchOutcome::NotFound),
        }
    }

    /// The release an episode streams from.
    async fn pick_for_stream(&self, id: MediaId, want: Want) -> Result<StreamPick, String> {
        let list = self.releases(id, want).await?;
        if list.is_empty() {
            return Ok(StreamPick::None);
        }
        let wishes = self.wishes(id);
        let auto_pick = match pick(&list, want, &wishes) {
            Pick::Take(ix) => Some(ix),
            Pick::Choose | Pick::NotOut => None,
        };
        let candidates: Vec<crate::stream_play::StreamCandidate> = list
            .iter()
            .enumerate()
            .map(|(ix, p)| {
                let t = &p.torrent;
                let group = t.release_group.trim();
                let matches_group = !wishes.groups.is_empty()
                    && wishes
                        .groups
                        .iter()
                        .any(|g| g.trim().eq_ignore_ascii_case(group));
                let matches_quality = wishes.quality.is_empty()
                    || crate::util::resolution_height(&wishes.quality)
                        == crate::util::resolution_height(&t.resolution);
                // Give Seiton's real `pick()` winner a decisive lead so unambiguous releases
                // actually start without asking; keep close unpicked runners-up in `Ask`.
                let base = 100_i32.saturating_sub((ix as i32) * 5);
                let pick_bonus = if auto_pick == Some(ix) { 25 } else { 0 };
                let rank_score = base + pick_bonus + if wishes.starred(t) { 15 } else { 0 };
                crate::stream_play::StreamCandidate {
                    title: t.name.clone(),
                    group: group.to_string(),
                    quality: t.resolution.clone(),
                    seeders: t.seeders.max(0) as u32,
                    matches_preferred_group: matches_group,
                    matches_preferred_quality: matches_quality,
                    rank_score,
                }
            })
            .collect();

        Ok(match crate::stream_play::pick_clear_release(&candidates) {
            crate::stream_play::ReleasePick::Clear(ix) => {
                StreamPick::Clear(Box::new(list[ix].clone()))
            }
            crate::stream_play::ReleasePick::Ask(indices) => {
                StreamPick::Ask(indices.into_iter().map(|i| list[i].clone()).collect())
            }
            crate::stream_play::ReleasePick::None => StreamPick::None,
        })
    }

    /// The release of which the first half is there already (#415).
    pub fn preloaded_release(&self, id: MediaId, n: u32) -> Option<TorrentPreview> {
        #[cfg(feature = "builtin-client")]
        return Some(self.inner.builtin.preloaded(id, n)?.preload?.release);
        #[cfg(not(feature = "builtin-client"))]
        {
            let _ = (id, n);
            None
        }
    }

    /// Fetch the first half of an episode that may be watched next (#415), when one release is
    /// the clear choice: this never asks. `false`: there is none, or it downloads anyway.
    #[cfg(feature = "builtin-client")]
    pub async fn preload_episode(&self, id: MediaId, n: u32) -> Result<bool, String> {
        let covered = || self.covered_episodes().contains(&(id, n));
        if self.settings().download.client != crate::settings::ClientKind::Builtin
            || self.search_source().is_none()
            || covered()
        {
            return Ok(false);
        }
        if self.preloaded_release(id, n).is_some() {
            // It can have been waiting when Seiton was closed.
            self.pause_preload(id, n, false);
            return Ok(true);
        }
        let want = self.want_episode(id, n);
        let StreamPick::Clear(release) = self.pick_for_stream(id, want).await? else {
            return Ok(false);
        };
        if release.torrent.is_batch {
            return Ok(false);
        }
        let mut job = self.release_request(id, want, &release, DownloadOrigin::Search);
        self.preload_release(&mut job, n, *release, covered).await
    }

    /// The user lets the preload `hash` go on: from now on it is their download, all of it.
    /// `false`: it is none.
    pub(super) fn keep_preload(&self, hash: &str) -> bool {
        let Some((id, n)) = self.inner.builtin.preload_of(hash) else {
            return false;
        };
        let Some(release) = self.preloaded_release(id, n) else {
            return false;
        };
        let after_id = self.downloads().iter().map(|d| d.id).max().unwrap_or(0);
        let outcome = self.enqueue_release(
            id,
            self.want_episode(id, n),
            &release,
            DownloadOrigin::Search,
            DownloadIntent::ClickSearch { after_id },
        );
        let super::downloads::EnqueueOutcome::Added { id: job, episodes } = outcome else {
            return false;
        };
        self.start_download(job);
        self.taken_episodes(id, &episodes);
        self.emit(TorrentEvent::DownloadsChanged);
        true
    }

    /// Let the preload of an episode wait, or go on.
    #[cfg(feature = "builtin-client")]
    pub fn pause_preload(&self, id: MediaId, n: u32, paused: bool) {
        self.inner.builtin.pause_preload(id, n, paused);
    }
}

impl TorrentService {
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
        let after_id = self.downloads().iter().map(|d| d.id).max().unwrap_or(0);
        let preloaded = match want {
            Want::Episode(n) => self.preloaded_release(id, n),
            Want::Movie | Want::Show(_) => None,
        };
        let t = match preloaded {
            Some(release) => Box::new(release),
            None => match self.find_release(id, want, false).await? {
                Found::Take(t) => t,
                Found::Choose | Found::NotOut => return Ok(false),
            },
        };
        match self.enqueue_release(
            id,
            want,
            &t,
            DownloadOrigin::Search,
            DownloadIntent::ClickSearch { after_id },
        ) {
            super::downloads::EnqueueOutcome::Added { episodes, .. } => {
                self.taken_episodes(id, &episodes);
                self.emit(TorrentEvent::DownloadsChanged);
                Ok(true)
            }
            // Already got a download or came on disk while searching: add nothing and do not
            // open Find torrents.
            super::downloads::EnqueueOutcome::Skipped
            | super::downloads::EnqueueOutcome::StartedHeld(_)
            | super::downloads::EnqueueOutcome::NeedsConfirmReplace
            | super::downloads::EnqueueOutcome::Replaced { .. } => Ok(true),
        }
    }

    /// Download a release the user picked for `want`, checking whether replacement was allowed.
    pub fn download_release_checked(
        &self,
        id: MediaId,
        want: Want,
        t: &TorrentPreview,
        allow_replace: bool,
    ) -> DownloadResult {
        match self.enqueue_release(
            id,
            want,
            t,
            DownloadOrigin::Search,
            DownloadIntent::UserPick { allow_replace },
        ) {
            super::downloads::EnqueueOutcome::Added { episodes, .. }
            | super::downloads::EnqueueOutcome::Replaced { episodes, .. } => {
                self.taken_episodes(id, &episodes);
                self.emit(TorrentEvent::DownloadsChanged);
                DownloadResult::Queued(1)
            }
            super::downloads::EnqueueOutcome::StartedHeld(job_id) => {
                if let Some(d) = self.inner.db.download(job_id).ok().flatten() {
                    self.taken_episodes(id, &d.episodes_list());
                }
                self.emit(TorrentEvent::DownloadsChanged);
                DownloadResult::Queued(1)
            }
            super::downloads::EnqueueOutcome::Skipped => DownloadResult::AlreadyActive,
            super::downloads::EnqueueOutcome::NeedsConfirmReplace => {
                DownloadResult::NeedsConfirmReplace
            }
        }
    }

    /// The user chose or queued a release: its episodes are not searched for any more, and any
    /// pending "pick one" clears immediately (even offline).
    pub(super) fn taken_episodes(&self, id: MediaId, episodes: &[u32]) {
        if episodes.is_empty() {
            return;
        }
        let now = self.now();
        let track = Tracked {
            state: EpisodeState::Taken,
            next_at: now,
        };
        self.report(self.inner.db.track_episodes(id, episodes, track, now));
        {
            let mut st = self.state();
            st.choices
                .retain(|&(mid, ep)| mid != id || !episodes.contains(&ep));
            st.followed_now
                .retain(|&(mid, lo, hi)| mid != id || !(lo..=hi).all(|ep| episodes.contains(&ep)));
        }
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

    /// Enqueue one release through the unified download rule.
    fn enqueue_release(
        &self,
        id: MediaId,
        want: Want,
        t: &TorrentPreview,
        origin: DownloadOrigin,
        intent: DownloadIntent,
    ) -> super::downloads::EnqueueOutcome {
        let req = self.release_request(id, want, t, origin);
        let outcome = self.enqueue_planned(req, intent, &[]);
        self.wake();
        outcome
    }

    fn release_request(
        &self,
        id: MediaId,
        want: Want,
        t: &TorrentPreview,
        origin: DownloadOrigin,
    ) -> DownloadRequest {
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
        req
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
