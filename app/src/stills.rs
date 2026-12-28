//! Pictures of the episode cards (#144): AniZip stills (#145), then frames grabbed from the
//! user's files with mpv (#147, opt-in), else the page draws the banner backdrop. Only the
//! visible page asks for them, and leaving the page cancels what has not started.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{App, AppContext as _, Context, Entity, ImageSource};
use seiton_core::{Anime, AnimeId};
use seiton_sync::ImageCache;
use seiton_ui::episode::{ART_ASPECT, EpisodeArt};

use crate::posters::Job;
use crate::state::AppState;

/// An episode still or mpv thumbnail finished loading. Only the anime page and Now Playing draw
/// them, so they hear this instead of a notify of all of `AppState`, which would draw the Shell, its
/// titlebar and sidebar again for every card (#301).
#[derive(Clone, Copy, Debug)]
pub struct EpisodeImagesChanged;

impl gpui::EventEmitter<EpisodeImagesChanged> for AppState {}

/// mpv processes at once: each decodes video, so keep it gentle.
const THUMB_WORKERS: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Thumb {
    Queued,
    Running,
    /// The saved frame on disk.
    Ready(PathBuf),
    /// No frame: mpv failed, timed out or is missing. Not tried again this session.
    Failed,
}

/// mpv thumbnails per episode, by anime and episode number.
#[derive(Default)]
pub struct Thumbnails {
    states: HashMap<(AnimeId, u32), Thumb>,
    /// Waiting for a free mpv: the episode and its file. Taken newest first.
    queue: Vec<(AnimeId, u32, PathBuf)>,
    running: usize,
    /// Scratch directories handed out, so two jobs never share one.
    jobs: u64,
}

impl Thumbnails {
    fn ready(&self, id: AnimeId, n: u32) -> Option<&PathBuf> {
        match self.states.get(&(id, n)) {
            Some(Thumb::Ready(p)) => Some(p),
            _ => None,
        }
    }

    fn is_unknown(&self, id: AnimeId, n: u32) -> bool {
        !self.states.contains_key(&(id, n))
    }

    fn enqueue(&mut self, id: AnimeId, n: u32, file: PathBuf) {
        self.states.insert((id, n), Thumb::Queued);
        self.queue.push((id, n, file));
    }

    fn next_job(&mut self) -> Option<(AnimeId, u32, PathBuf, u64)> {
        if self.running >= THUMB_WORKERS {
            return None;
        }
        let (id, n, file) = self.queue.pop()?;
        self.states.insert((id, n), Thumb::Running);
        self.running += 1;
        self.jobs += 1;
        Some((id, n, file, self.jobs))
    }

    fn cancel_queued(&mut self) {
        for (id, n, _) in self.queue.drain(..) {
            self.states.remove(&(id, n));
        }
    }

    /// Forget everything (the library or the image cache changed).
    pub fn clear(&mut self) {
        self.queue.clear();
        self.states.retain(|_, t| *t == Thumb::Running);
    }

    /// Forget cached thumbnail states for `eps` of `id` so newly completed files extract fresh
    /// frames without clearing unrelated thumbnails.
    pub fn forget_episodes(&mut self, id: AnimeId, eps: &[u32]) {
        self.queue.retain(|(a, n, _)| *a != id || !eps.contains(n));
        for &ep in eps {
            if self.states.get(&(id, ep)) != Some(&Thumb::Running) {
                self.states.remove(&(id, ep));
            }
        }
    }
}

/// Decode key of a still or thumbnail; blurred and large copies are separate entries.
fn key(source: &str, blur: bool, large: bool) -> String {
    match (blur, large) {
        // Blurred, the size makes no difference.
        (true, _) => format!("{source}#blur"),
        (false, true) => format!("{source}#large"),
        (false, false) => source.to_owned(),
    }
}

impl AppState {
    /// Cancel queued still and thumbnail work (the anime page closed or changed anime), and
    /// let stills that failed be asked for again: one that missed while offline would
    /// otherwise stay a backdrop for the rest of the session.
    pub fn cancel_episode_images(&mut self) {
        self.stills.cancel_queued();
        self.stills.forget_missing();
        self.thumbs.cancel_queued();
    }

    fn request_still(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.stills.is_pending_or_ready(&job.key) {
            return;
        }
        self.stills_enqueue(job, cx);
    }

    fn stills_enqueue(&mut self, job: Job, cx: &mut Context<Self>) {
        self.stills.enqueue_job(job);
        self.pump_stills(cx);
    }

    /// Start queued stills, newest first. Stills never change at their URL, so a cached one
    /// is never revalidated: one request per still, ever (#145).
    fn pump_stills(&mut self, cx: &mut Context<Self>) {
        let online = self.connectivity != seiton_sync::Connectivity::Offline;
        while let Some(job) = self.stills.next_job() {
            let images = self.services.images.clone();
            let width = self.stills.thumb_width();
            let Job {
                key,
                url,
                cached,
                blur,
                large,
            } = job;
            // Blurred stills are decoded tiny; the upscale does most of the blurring, so only
            // colours and rough shapes are left of a spoiler.
            let width = match (blur, large) {
                (true, _) => (width / 8).max(16),
                (false, true) => width * 2,
                (false, false) => width,
            };
            let fetch = gpui_tokio::Tokio::spawn(cx, async move {
                let path = match (cached, url) {
                    (Some(p), _) => p,
                    (None, Some(url)) => {
                        let images_c = images.clone();
                        let url_c = url.clone();
                        let hit = tokio::task::spawn_blocking(move || images_c.cached(&url_c))
                            .await
                            .ok()
                            .flatten();
                        match hit {
                            Some(p) => p,
                            None if online => images.get_kept(&url, true).await?,
                            None => return None,
                        }
                    }
                    (None, None) => return None,
                };
                tokio::task::spawn_blocking(move || {
                    crate::posters::decode_scaled(&path, width, blur)
                })
                .await
                .ok()
                .flatten()
            });
            cx.spawn(async move |this, cx| {
                let result = fetch.await.ok().flatten();
                let _ = this.update(cx, |s, cx| {
                    s.stills.job_done();
                    match result {
                        Some(image) => s.stills.insert(key, image, cx),
                        None => s.stills.set_missing(key),
                    }
                    s.pump_stills(cx);
                    cx.emit(EpisodeImagesChanged);
                });
            })
            .detach();
        }
    }

    fn request_thumbnail(&mut self, id: AnimeId, n: u32, cx: &mut Context<Self>) {
        if !self.thumbs.is_unknown(id, n) {
            return;
        }
        let Some(file) = self
            .library()
            .and_then(|l| l.find_episode(id, n))
            .map(PathBuf::from)
        else {
            return;
        };
        self.thumbs.enqueue(id, n, file);
        self.pump_thumbnails(cx);
    }

    /// Run queued mpv thumbnails, two at a time. A frame is made once per file version and
    /// kept with the downloaded images; a failure is remembered the same way (#147).
    fn pump_thumbnails(&mut self, cx: &mut Context<Self>) {
        while let Some((id, n, file, job)) = self.thumbs.next_job() {
            let images = self.services.images.clone();
            let mpv = self.settings.mpv.path.clone();
            let task = cx.background_spawn(async move { make_thumbnail(&images, mpv, &file, job) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |s, cx| {
                    s.thumbs.running = s.thumbs.running.saturating_sub(1);
                    let state = result.map_or(Thumb::Failed, Thumb::Ready);
                    s.thumbs.states.insert((id, n), state);
                    s.pump_thumbnails(cx);
                    cx.emit(EpisodeImagesChanged);
                });
            })
            .detach();
        }
    }
}

/// The saved frame of `file`, making it with mpv when there is none yet.
fn make_thumbnail(
    images: &ImageCache,
    mpv: Option<PathBuf>,
    file: &std::path::Path,
    job: u64,
) -> Option<PathBuf> {
    let meta = std::fs::metadata(file).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    let key = ImageCache::thumbnail_key(file, meta.len(), mtime);
    if let Some(p) = images.cached(&key) {
        return Some(p);
    }
    if images.thumbnail_failed(&key) {
        return None;
    }
    let dir = images.scratch_dir(&format!("thumb-{}-{job}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok()?;
    let made = seiton_player::thumbnail::make(mpv.as_deref(), file, &dir);
    let kept = match made {
        Ok(frame) => images.put_thumbnail(&key, &frame),
        Err(e) => {
            tracing::debug!("no thumbnail for {}: {e}", file.display());
            // A missing mpv is not the file's fault: try again once it is installed.
            if e.kind() != std::io::ErrorKind::NotFound {
                images.mark_thumbnail_failed(&key);
            }
            None
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    kept
}

/// What a card's picture is made from, in the order of #144: the AniZip still, then an mpv
/// thumbnail of the episode's file.
pub struct EpisodeImage<'a> {
    pub id: AnimeId,
    pub n: u32,
    pub still_url: Option<&'a str>,
    /// The episode's file is in the library (for mpv thumbnails).
    pub has_file: bool,
    pub blur: bool,
    /// For a picture larger than a card of the grid.
    pub large: bool,
}

/// The decoded picture of an episode card, or `None` for the banner backdrop. Unknown pictures
/// are requested after this frame.
pub fn episode_image(
    state: &Entity<AppState>,
    e: EpisodeImage<'_>,
    cx: &mut App,
) -> Option<ImageSource> {
    let s = state.read(cx);
    let look = &s.settings.appearance;
    let still = e.still_url.filter(|_| look.episode_stills);
    if let Some(url) = still {
        let k = key(url, e.blur, e.large);
        if let Some(img) = s.stills.get(&k) {
            return Some(img);
        }
        if s.stills.is_unknown(&k) {
            let job = Job {
                key: k,
                url: Some(url.to_owned()),
                cached: None,
                blur: e.blur,
                large: e.large,
            };
            let state = state.clone();
            cx.defer(move |cx| state.update(cx, |s, cx| s.request_still(job, cx)));
            return None;
        }
        if !s.stills.is_missing(&k) {
            return None;
        }
    }
    if !(look.mpv_thumbnails && e.has_file) {
        return None;
    }
    let Some(path) = s.thumbs.ready(e.id, e.n) else {
        if s.thumbs.is_unknown(e.id, e.n) {
            let (state, id, n) = (state.clone(), e.id, e.n);
            cx.defer(move |cx| state.update(cx, |s, cx| s.request_thumbnail(id, n, cx)));
        }
        return None;
    };
    let k = key(&path.to_string_lossy(), e.blur, e.large);
    if let Some(img) = s.stills.get(&k) {
        return Some(img);
    }
    if s.stills.is_unknown(&k) {
        let job = Job {
            key: k,
            url: None,
            cached: Some(path.clone()),
            blur: e.blur,
            large: e.large,
        };
        let state = state.clone();
        cx.defer(move |cx| state.update(cx, |s, cx| s.request_still(job, cx)));
    }
    None
}

/// What a large episode picture shows without a still: the banner, else the blurred cover when
/// that is the one on the page (#144).
pub fn large_backdrop(state: &Entity<AppState>, anime: &Anime, cx: &mut App) -> EpisodeArt {
    let s = state.read(cx);
    let image = if let Some(url) = &anime.banner_url {
        let k = key(url, false, true);
        if s.stills.is_unknown(&k) {
            let job = Job {
                key: k.clone(),
                url: Some(url.clone()),
                cached: None,
                blur: false,
                large: true,
            };
            let state = state.clone();
            cx.defer(move |cx| state.update(cx, |s, cx| s.request_still(job, cx)));
            return EpisodeArt::Empty;
        }
        s.stills.get(&k)
    } else {
        let cover = anime.cover_url.as_deref();
        cover.and_then(|url| s.banner.get(url, true))
    };
    let Some(image) = image else {
        return EpisodeArt::Empty;
    };
    let aspect = match &image {
        ImageSource::Render(data) => {
            let size = data.size(0);
            size.width.0 as f32 / size.height.0.max(1) as f32
        }
        _ => 1.0 / ART_ASPECT,
    };
    EpisodeArt::Backdrop {
        image,
        aspect,
        slice: 0.5,
        span: 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_thumbnails_at_a_time_newest_first() {
        let mut t = Thumbnails::default();
        for n in 1..=4 {
            t.enqueue(AnimeId(1), n, PathBuf::from(format!("{n}.mkv")));
        }
        let a = t.next_job().unwrap();
        let b = t.next_job().unwrap();
        assert_eq!((a.1, b.1), (4, 3));
        assert_ne!(a.3, b.3);
        assert!(t.next_job().is_none());
        t.cancel_queued();
        assert!(t.is_unknown(AnimeId(1), 1));
        assert!(!t.is_unknown(AnimeId(1), 4));
    }

    #[test]
    fn blurred_and_large_copies_have_their_own_key() {
        assert_eq!(key("https://x/1.jpg", false, false), "https://x/1.jpg");
        assert_eq!(key("https://x/1.jpg", true, false), "https://x/1.jpg#blur");
        assert_eq!(key("https://x/1.jpg", false, true), "https://x/1.jpg#large");
    }
}
