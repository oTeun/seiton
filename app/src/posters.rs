//! Decoded poster thumbnails. AniList covers are ~460x650; gpui would keep every decoded
//! full-size image for the life of the process (1000 covers is over 1 GB). Posters are
//! decoded off the UI thread, downscaled to the largest size the UI draws them at, and kept
//! in a byte-bounded LRU whose evictions also free the GPU atlas. Episode stills (#145) use a
//! second, smaller LRU of the same kind.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context, Entity, ImageSource, RenderImage};
use seiton_core::Anime;

use crate::shell::Shell;
use crate::state::AppState;

/// Widest poster the UI draws, in logical pixels (the anime page).
pub const MAX_POSTER_W: f32 = 150.0;
/// Banners are decoded at most this wide (logical pixels); AniList's are 1900 wide.
const BANNER_W: f32 = 1400.0;
/// The blurred cover standing in for a missing banner is decoded this small and stretched:
/// the upscale does most of the blurring.
const BLUR_W: u32 = 48;
/// Banners are also decoded this small and blurred, as the backdrop of episode cards without a
/// still (#144): one wide image spread over a row of cards.
const BACKDROP_W: u32 = 320;

/// Sizes of one decoded-image LRU.
#[derive(Clone, Copy, Debug)]
pub struct CacheSpec {
    /// Widest the UI draws an image, in logical pixels.
    pub width: f32,
    /// Height over width, for the budget's minimum.
    pub aspect: f32,
    /// Bytes kept, but never fewer than `min_items` images so a large high-DPI window never
    /// evicts what it is still showing.
    pub budget: usize,
    pub min_items: usize,
    /// Images fetched and decoded at once.
    pub workers: usize,
}

/// Posters: 24 MB. At 1x a poster is ~135 KB (~180 fit), at 2x ~540 KB (100 kept, 54 MB).
pub const POSTERS: CacheSpec = CacheSpec {
    width: MAX_POSTER_W,
    aspect: 1.5,
    budget: 24 * 1024 * 1024,
    min_items: 100,
    workers: 6,
};

/// Episode stills (#145): 8 MB. A 280 px still is ~175 KB at 1x (~45 fit), ~700 KB at 2x; one
/// page of cards (24) is always kept.
pub const STILLS: CacheSpec = CacheSpec {
    width: 280.0,
    aspect: 9.0 / 16.0,
    budget: 8 * 1024 * 1024,
    min_items: 24,
    workers: 4,
};

/// How a queued image is decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub key: String,
    /// Where to download it from; `None` for local files (mpv thumbnails).
    pub url: Option<String>,
    /// The file on disk, when it is there already.
    pub cached: Option<PathBuf>,
    /// Decoded small and blurred (stills of unwatched episodes, #145).
    pub blur: bool,
    /// Decoded twice as wide, for one large picture instead of a grid of cards.
    pub large: bool,
}

enum Entry {
    Loading,
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
        used: Cell<u64>,
    },
    /// Failed or offline; a later request retries.
    Missing,
}

pub struct PosterCache {
    spec: CacheSpec,
    entries: HashMap<String, Entry>,
    /// Requested but not started. Taken newest first.
    queue: Vec<Job>,
    running: usize,
    bytes: usize,
    tick: Cell<u64>,
    pub(crate) scale: f32,
}

impl Default for PosterCache {
    fn default() -> Self {
        Self::new(POSTERS)
    }
}

impl PosterCache {
    pub fn new(spec: CacheSpec) -> Self {
        Self {
            spec,
            entries: HashMap::new(),
            queue: Vec::new(),
            running: 0,
            bytes: 0,
            tick: Cell::new(0),
            scale: 1.0,
        }
    }

    /// The decoded image for `url`, marking it recently used.
    pub fn get(&self, url: &str) -> Option<ImageSource> {
        match self.entries.get(url) {
            Some(Entry::Ready { image, used, .. }) => {
                let t = self.tick.get() + 1;
                self.tick.set(t);
                used.set(t);
                Some(ImageSource::Render(image.clone()))
            }
            _ => None,
        }
    }

    /// Nothing is known about `url` yet (never requested, or evicted).
    pub fn is_unknown(&self, url: &str) -> bool {
        !self.entries.contains_key(url)
    }

    /// Whether `url` failed (or was offline) since the last [`Self::forget_missing`].
    pub fn is_missing(&self, url: &str) -> bool {
        matches!(self.entries.get(url), Some(Entry::Missing))
    }

    /// Whether `url` is decoded or on its way.
    pub fn is_pending_or_ready(&self, url: &str) -> bool {
        matches!(
            self.entries.get(url),
            Some(Entry::Ready { .. } | Entry::Loading)
        )
    }

    /// Mark `url` loading and queue its fetch/decode.
    pub fn enqueue(&mut self, url: String, cached: Option<PathBuf>) {
        self.enqueue_job(Job {
            key: url.clone(),
            url: Some(url),
            cached,
            blur: false,
            large: false,
        });
    }

    /// Mark the job's key loading and queue it.
    pub fn enqueue_job(&mut self, job: Job) {
        self.entries.insert(job.key.clone(), Entry::Loading);
        self.queue.push(job);
    }

    /// Forget queued jobs that have not started (the page they were for was left), so their
    /// keys can be requested again.
    pub fn cancel_queued(&mut self) {
        for job in self.queue.drain(..) {
            self.entries.remove(&job.key);
        }
    }

    /// The newest queued job when a worker is free.
    pub fn next_job(&mut self) -> Option<Job> {
        if self.running >= self.spec.workers {
            return None;
        }
        let job = self.queue.pop()?;
        self.running += 1;
        Some(job)
    }

    pub fn job_done(&mut self) {
        self.running = self.running.saturating_sub(1);
    }

    pub fn set_missing(&mut self, url: String) {
        self.entries.insert(url, Entry::Missing);
    }

    /// Let failed posters be requested again (page shown, back online).
    pub fn forget_missing(&mut self) {
        self.entries.retain(|_, e| !matches!(e, Entry::Missing));
    }

    /// Store a decoded thumbnail and evict the least recently used ones over budget.
    pub fn insert(&mut self, url: String, image: Arc<RenderImage>, cx: &mut App) {
        let bytes = image_bytes(&image);
        let t = self.tick.get() + 1;
        self.tick.set(t);
        if let Some(Entry::Ready {
            image: old,
            bytes: b,
            ..
        }) = self.entries.insert(
            url,
            Entry::Ready {
                image,
                bytes,
                used: Cell::new(t),
            },
        ) {
            self.bytes -= b;
            cx.drop_image(old, None);
        }
        self.bytes += bytes;
        self.evict(cx);
    }

    fn evict(&mut self, cx: &mut App) {
        let budget = self.budget();
        while self.bytes > budget {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(k, e)| match e {
                    Entry::Ready { used, .. } => Some((used.get(), k)),
                    _ => None,
                })
                .min()
                .map(|(_, k)| k.clone());
            let Some(key) = oldest else { break };
            if let Some(Entry::Ready { image, bytes, .. }) = self.entries.remove(&key) {
                self.bytes -= bytes;
                // Frees the atlas texture; if the image is still on screen it re-uploads.
                cx.drop_image(image, None);
            }
        }
    }

    /// Drop everything (cache cleared, display scale changed).
    pub fn clear(&mut self, cx: &mut App) {
        self.queue.clear();
        for (_, e) in self.entries.drain() {
            if let Entry::Ready { image, .. } = e {
                cx.drop_image(image, None);
            }
        }
        self.bytes = 0;
    }

    fn budget(&self) -> usize {
        let w = self.thumb_width() as usize;
        let image = w * (w as f32 * self.spec.aspect) as usize * 4;
        self.spec.budget.max(self.spec.min_items * image)
    }

    /// Thumbnail width in device pixels for the current display scale.
    pub fn thumb_width(&self) -> u32 {
        (self.spec.width * self.scale).ceil() as u32
    }

    /// Follow the window's scale factor; returns true when the cache was reset.
    pub fn set_scale(&mut self, scale: f32, cx: &mut App) -> bool {
        if (scale - self.scale).abs() < 0.01 {
            return false;
        }
        self.scale = scale;
        self.clear(cx);
        true
    }
}

impl Shell {
    /// The poster for `anime`, requesting it after this frame when it is not known yet.
    /// Posters load lazily as they are drawn, so an evicted one comes back on scroll.
    pub(crate) fn poster_of(&self, anime: &Anime, cx: &mut Context<Self>) -> Option<ImageSource> {
        poster_for(&self.state, anime, cx)
    }
}

/// The poster for `anime` from any view, requesting it after this frame when unknown.
pub fn poster_for(state: &Entity<AppState>, anime: &Anime, cx: &mut App) -> Option<ImageSource> {
    poster_for_url(state, anime.cover_url.as_deref()?, cx)
}

/// Batched poster URLs collected during a frame and flushed in one `cx.defer`.
#[derive(Default)]
struct PendingPosters {
    urls: Vec<String>,
    scheduled: bool,
}

impl gpui::Global for PendingPosters {}

/// [`poster_for`] by cover url, for views that keep the url rather than the anime.
pub fn poster_for_url(state: &Entity<AppState>, url: &str, cx: &mut App) -> Option<ImageSource> {
    let posters = &state.read(cx).posters;
    if let Some(source) = posters.get(url) {
        return Some(source);
    }
    if posters.is_unknown(url) {
        let pending = cx.default_global::<PendingPosters>();
        pending.urls.push(url.to_owned());
        if !pending.scheduled {
            pending.scheduled = true;
            let state = state.clone();
            cx.defer(move |cx| {
                let urls = {
                    let pending = cx.default_global::<PendingPosters>();
                    pending.scheduled = false;
                    std::mem::take(&mut pending.urls)
                };
                if !urls.is_empty() {
                    state.update(cx, |s, cx| s.request_poster_urls(urls, cx));
                }
            });
        }
    }
    None
}

/// The anime page banner (issue #2): one image at a time, replaced when another anime opens,
/// so wide banners never pile up next to the poster budget.
#[derive(Default)]
pub struct Banner {
    /// Image url, and whether it is the blurred-cover fallback.
    key: Option<(String, bool)>,
    image: Option<Arc<RenderImage>>,
    /// Small blurred copy for episode cards without a still (#144); the blurred cover is its
    /// own backdrop.
    backdrop: Option<Arc<RenderImage>>,
}

impl Banner {
    /// The banner for `url` when it is decoded.
    pub fn get(&self, url: &str, blur: bool) -> Option<ImageSource> {
        let (u, b) = self.key.as_ref()?;
        (u == url && *b == blur)
            .then(|| self.image.clone().map(ImageSource::Render))
            .flatten()
    }

    /// The episode card backdrop (#144) of the banner `url` (`blur`: the blurred cover), and
    /// its width over height, once decoded.
    pub fn backdrop(&self, url: &str, blur: bool) -> Option<(ImageSource, f32)> {
        let (u, b) = self.key.as_ref()?;
        if u != url || *b != blur {
            return None;
        }
        let image = self.backdrop.as_ref().or(self.image.as_ref())?;
        let size = image.size(0);
        let aspect = size.width.0 as f32 / size.height.0.max(1) as f32;
        Some((ImageSource::Render(image.clone()), aspect))
    }

    fn set(
        &mut self,
        key: Option<(String, bool)>,
        images: Option<(Arc<RenderImage>, Option<Arc<RenderImage>>)>,
        cx: &mut App,
    ) {
        for old in [self.image.take(), self.backdrop.take()]
            .into_iter()
            .flatten()
        {
            cx.drop_image(old, None);
        }
        self.key = key;
        if let Some((image, backdrop)) = images {
            self.image = Some(image);
            self.backdrop = backdrop;
        }
    }
}

impl AppState {
    /// Show `url` as the banner (`blur`: the cover standing in for a missing banner).
    /// Offline it is only shown from the disk cache.
    pub fn request_banner(&mut self, url: &str, blur: bool, cx: &mut Context<Self>) {
        let key = (url.to_owned(), blur);
        if self.banner.key.as_ref() == Some(&key) {
            return;
        }
        self.banner.set(Some(key.clone()), None, cx);
        let online = self.connectivity != seiton_sync::Connectivity::Offline;
        let images = self.services.images.clone();
        let width = if blur {
            BLUR_W
        } else {
            (BANNER_W * self.posters.scale).ceil() as u32
        };
        let url = url.to_owned();
        let fetch = gpui_tokio::Tokio::spawn(cx, async move {
            let cached = {
                let images = images.clone();
                let url = url.clone();
                tokio::task::spawn_blocking(move || images.cached(&url))
                    .await
                    .ok()
                    .flatten()
            };
            let path = match cached {
                Some(p) => p,
                None if online => images.get(&url, true).await?,
                None => return None,
            };
            tokio::task::spawn_blocking(move || {
                let img = load(&path)?;
                let backdrop = (!blur).then(|| render_image(&img, BACKDROP_W, true));
                Some((render_image(&img, width, blur), backdrop))
            })
            .await
            .ok()
            .flatten()
        });
        cx.spawn(async move |this, cx| {
            let image = fetch.await.ok().flatten();
            let _ = this.update(cx, |s, cx| {
                // Still the banner on screen (another anime may have opened meanwhile).
                if s.banner.key.as_ref() == Some(&key) && image.is_some() {
                    s.banner.set(Some(key), image, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|i| image.as_bytes(i))
        .map(<[u8]>::len)
        .sum()
}

/// Decode `path` and downscale it to at most `width` device pixels wide, in gpui's BGRA.
pub fn decode_thumbnail(path: &Path, width: u32) -> Option<Arc<RenderImage>> {
    decode_scaled(path, width, false)
}

/// [`decode_thumbnail`], optionally blurred (the banner fallback, spoiler-free stills).
pub fn decode_scaled(path: &Path, width: u32, blur: bool) -> Option<Arc<RenderImage>> {
    Some(render_image(&load(path)?, width, blur))
}

fn load(path: &Path) -> Option<image::DynamicImage> {
    let bytes = std::fs::read(path).ok()?;
    image::load_from_memory(&bytes)
        .inspect_err(|e| tracing::debug!("image {} undecodable: {e}", path.display()))
        .ok()
}

fn render_image(img: &image::DynamicImage, width: u32, blur: bool) -> Arc<RenderImage> {
    let img = if img.width() > width {
        img.resize(width, u32::MAX, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let img = if blur { img.blur(1.5) } else { img };
    let mut rgba = img.into_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_requests_start_first_with_six_workers() {
        let mut c = PosterCache::default();
        for i in 0..10 {
            c.enqueue(format!("u{i}"), None);
        }
        assert!(c.is_pending_or_ready("u0"));
        let started: Vec<String> = std::iter::from_fn(|| c.next_job().map(|j| j.key)).collect();
        assert_eq!(started, ["u9", "u8", "u7", "u6", "u5", "u4"]);
        c.job_done();
        c.enqueue("fresh".into(), None);
        assert_eq!(c.next_job().unwrap().key, "fresh");
        assert!(c.next_job().is_none());
    }

    #[test]
    fn leaving_a_page_cancels_its_queued_stills() {
        let mut c = PosterCache::new(STILLS);
        for i in 0..6 {
            c.enqueue(format!("s{i}"), None);
        }
        let running: Vec<String> = std::iter::from_fn(|| c.next_job().map(|j| j.key)).collect();
        assert_eq!(running.len(), STILLS.workers);
        c.cancel_queued();
        // Started jobs still land; the rest can be asked for again.
        assert!(c.is_pending_or_ready(&running[0]));
        assert!(c.is_unknown("s0") && c.is_unknown("s1"));
        assert!(c.next_job().is_none());
    }

    #[test]
    fn a_still_missed_offline_is_asked_for_again() {
        let mut c = PosterCache::new(STILLS);
        c.set_missing("s0".into());
        c.enqueue("s1".into(), None);
        assert!(c.is_missing("s0") && !c.is_unknown("s0"));
        // Back online, or the page opened again.
        c.forget_missing();
        assert!(c.is_unknown("s0"));
        assert!(c.is_pending_or_ready("s1"));
    }

    #[test]
    fn the_stills_budget_keeps_a_page_at_any_scale() {
        let mut c = PosterCache::new(STILLS);
        assert_eq!(c.budget(), STILLS.budget);
        c.scale = 2.0;
        // 560 px wide stills are ~700 KB; 24 of them are over 8 MB.
        assert_eq!(c.budget(), 24 * 560 * 315 * 4);
    }

    #[test]
    fn thumbnails_are_downscaled_bgra() {
        let dir = std::env::temp_dir().join(format!("seiton-poster-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        let mut img = image::RgbaImage::new(460, 650);
        for p in img.pixels_mut() {
            *p = image::Rgba([255, 0, 0, 255]);
        }
        img.save(&path).unwrap();

        let thumb = decode_thumbnail(&path, 150).unwrap();
        let bytes = thumb.as_bytes(0).unwrap();
        let size = thumb.size(0);
        assert_eq!((size.width.0, size.height.0), (150, 212));
        assert_eq!(bytes.len(), 150 * 212 * 4);
        // Red in RGBA is [255,0,0]; gpui wants BGRA.
        assert_eq!(&bytes[..4], &[0, 0, 255, 255]);
        // A small image is never upscaled.
        assert_eq!(decode_thumbnail(&path, 1000).unwrap().size(0).width.0, 460);
        std::fs::remove_dir_all(dir).ok();
    }
}
