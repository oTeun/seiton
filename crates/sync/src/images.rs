//! Poster/banner disk cache (DATA-04): files under the data dir's `images/`, metadata in the
//! store, conditional revalidation after the image TTL, a retry cooldown after failures, and
//! nothing but cache hits while offline.

use crate::api::BoxFuture;
use crate::clock::Clock;
use seiton_store::{ImageMeta, Store, is_stale};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// Wait this long before retrying a failed download (Taiga: 60 s).
pub const RETRY_COOLDOWN_SECS: i64 = 60;

/// A conditional GET.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageRequest {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageResponse {
    Ok {
        bytes: Vec<u8>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
    NotModified,
    /// 404/410: the URL is gone.
    Gone,
    Failed(String),
    /// Transport failure (no connectivity).
    Offline,
}

pub trait ImageTransport: Send + Sync + 'static {
    fn get(&self, req: ImageRequest) -> BoxFuture<'_, ImageResponse>;
}

/// reqwest-backed transport (share the configured client: proxy, User-Agent, timeouts).
#[derive(Clone, Debug)]
pub struct HttpImages(pub reqwest::Client);

impl ImageTransport for HttpImages {
    fn get(&self, req: ImageRequest) -> BoxFuture<'_, ImageResponse> {
        Box::pin(async move {
            let mut rb = self.0.get(&req.url);
            if let Some(e) = &req.etag {
                rb = rb.header(reqwest::header::IF_NONE_MATCH, e);
            }
            if let Some(l) = &req.last_modified {
                rb = rb.header(reqwest::header::IF_MODIFIED_SINCE, l);
            }
            let resp = match rb.send().await {
                Ok(r) => r,
                Err(e) if e.is_connect() || e.is_timeout() => return ImageResponse::Offline,
                Err(e) => return ImageResponse::Failed(e.without_url().to_string()),
            };
            let status = resp.status().as_u16();
            match status {
                304 => ImageResponse::NotModified,
                404 | 410 => ImageResponse::Gone,
                200..=299 => {
                    let header = |n: reqwest::header::HeaderName| {
                        resp.headers()
                            .get(n)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned)
                    };
                    let etag = header(reqwest::header::ETAG);
                    let last_modified = header(reqwest::header::LAST_MODIFIED);
                    match resp.bytes().await {
                        Ok(b) => ImageResponse::Ok {
                            bytes: b.to_vec(),
                            etag,
                            last_modified,
                        },
                        Err(e) => ImageResponse::Failed(e.without_url().to_string()),
                    }
                }
                s => ImageResponse::Failed(format!("HTTP {s}")),
            }
        })
    }
}

/// Stable file name for a URL: FNV-1a 64 of the URL plus its image extension.
pub fn file_name_for(url: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif"))
        .unwrap_or_else(|| "jpg".into());
    format!("{h:016x}.{ext}")
}

/// Disk image cache.
#[derive(Clone)]
pub struct ImageCache {
    store: Store,
    dir: PathBuf,
    transport: Arc<dyn ImageTransport>,
    clock: Arc<dyn Clock>,
    /// Shared by every clone, so Settings > Network > Cache lifetimes applies at once.
    ttl_secs: Arc<AtomicI64>,
}

impl ImageCache {
    pub fn new(
        store: Store,
        dir: impl Into<PathBuf>,
        transport: Arc<dyn ImageTransport>,
        clock: Arc<dyn Clock>,
        ttl_secs: i64,
    ) -> Self {
        ImageCache {
            store,
            dir: dir.into(),
            transport,
            clock,
            ttl_secs: Arc::new(AtomicI64::new(ttl_secs)),
        }
    }

    /// Change how long a downloaded image counts as fresh (SET-CAC-01).
    pub fn set_ttl(&self, ttl_secs: i64) {
        self.ttl_secs.store(ttl_secs, Ordering::Relaxed);
    }

    /// Cached file for `url` if present on disk (no network).
    pub fn cached(&self, url: &str) -> Option<PathBuf> {
        let meta = self.store.image_get(url).ok()??;
        let p = PathBuf::from(&meta.path);
        (!meta.path.is_empty() && p.is_file()).then_some(p)
    }

    /// Path of the image, downloading or revalidating it when `online`. `None` when it is not
    /// cached and cannot be fetched now (offline, cooldown, gone).
    pub async fn get(&self, url: &str, online: bool) -> Option<PathBuf> {
        self.fetch(url, online, true).await
    }

    /// [`Self::get`] for images that never change at their URL (episode stills, #145): a cached
    /// file is used as is and never revalidated, so it costs no request after the first.
    pub async fn get_kept(&self, url: &str, online: bool) -> Option<PathBuf> {
        self.fetch(url, online, false).await
    }

    /// Key of a frame grabbed from a local episode file (#147). The size and modification time
    /// are part of it, so a replaced file gets a new thumbnail.
    pub fn thumbnail_key(file: &Path, size: u64, mtime: i64) -> String {
        format!("mpv-thumb:{}|{size}|{mtime}", file.display())
    }

    /// Whether making the thumbnail for `key` failed before: it is not tried again until the
    /// file changes or the image cache is cleared.
    pub fn thumbnail_failed(&self, key: &str) -> bool {
        self.store
            .image_get(key)
            .ok()
            .flatten()
            .is_some_and(|m| m.path.is_empty() && m.failed_at.is_some())
    }

    /// Keep the frame mpv wrote at `frame` as the thumbnail for `key`, next to the downloaded
    /// images (so clearing the image cache removes it too).
    pub fn put_thumbnail(&self, key: &str, frame: &Path) -> Option<PathBuf> {
        let bytes = std::fs::read(frame).ok()?;
        self.save(key, &bytes, None, None, self.clock.now())
    }

    pub fn mark_thumbnail_failed(&self, key: &str) {
        let _ = self.store.image_mark_failed(key, self.clock.now());
    }

    /// A fresh scratch directory for mpv to write a frame into.
    pub fn scratch_dir(&self, name: &str) -> PathBuf {
        self.dir.join("tmp").join(name)
    }

    async fn fetch(&self, url: &str, online: bool, revalidate: bool) -> Option<PathBuf> {
        if url.is_empty() {
            return None;
        }
        let now = self.clock.now();
        let meta = self.store.image_get(url).ok().flatten();
        let cached = meta
            .as_ref()
            .filter(|m| !m.path.is_empty())
            .map(|m| PathBuf::from(&m.path))
            .filter(|p| p.is_file());

        if let (Some(path), Some(m)) = (&cached, &meta) {
            if !revalidate
                || !online
                || !is_stale(m.fetched_at, self.ttl_secs.load(Ordering::Relaxed), now)
                || in_cooldown(m, now)
            {
                return Some(path.clone());
            }
            let req = ImageRequest {
                url: url.to_owned(),
                etag: m.etag.clone(),
                last_modified: m.last_modified.clone(),
            };
            return match self.transport.get(req).await {
                ImageResponse::NotModified => {
                    let mut m = m.clone();
                    m.fetched_at = now;
                    m.failed_at = None;
                    let _ = self.store.image_put(&m);
                    Some(path.clone())
                }
                ImageResponse::Ok {
                    bytes,
                    etag,
                    last_modified,
                } => self
                    .save(url, &bytes, etag, last_modified, now)
                    .or(Some(path.clone())),
                ImageResponse::Gone => {
                    let _ = std::fs::remove_file(path);
                    let _ = self.store.image_delete(url);
                    None
                }
                ImageResponse::Failed(_) | ImageResponse::Offline => {
                    let _ = self.store.image_mark_failed(url, now);
                    Some(path.clone())
                }
            };
        }

        if !online || meta.as_ref().is_some_and(|m| in_cooldown(m, now)) {
            return None;
        }
        match self
            .transport
            .get(ImageRequest {
                url: url.to_owned(),
                ..Default::default()
            })
            .await
        {
            ImageResponse::Ok {
                bytes,
                etag,
                last_modified,
            } => self.save(url, &bytes, etag, last_modified, now),
            _ => {
                let _ = self.store.image_mark_failed(url, now);
                None
            }
        }
    }

    fn save(
        &self,
        url: &str,
        bytes: &[u8],
        etag: Option<String>,
        last_modified: Option<String>,
        now: i64,
    ) -> Option<PathBuf> {
        let path = self.dir.join(file_name_for(url));
        write_atomic(&path, bytes).ok()?;
        self.store
            .image_put(&ImageMeta {
                url: url.to_owned(),
                etag,
                last_modified,
                path: path.to_string_lossy().into_owned(),
                bytes: bytes.len() as u64,
                fetched_at: now,
                failed_at: None,
            })
            .ok()?;
        Some(path)
    }
}

fn in_cooldown(m: &ImageMeta, now: i64) -> bool {
    m.failed_at.is_some_and(|f| now - f < RETRY_COOLDOWN_SECS)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clock;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct FixedClock(AtomicI64);
    impl Clock for FixedClock {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    #[derive(Default)]
    struct Script {
        responses: Mutex<Vec<ImageResponse>>,
        requests: Mutex<Vec<ImageRequest>>,
    }
    impl ImageTransport for Script {
        fn get(&self, req: ImageRequest) -> BoxFuture<'_, ImageResponse> {
            self.requests.lock().unwrap().push(req);
            let r = self.responses.lock().unwrap().remove(0);
            Box::pin(async move { r })
        }
    }

    fn ok(b: &[u8]) -> ImageResponse {
        ImageResponse::Ok {
            bytes: b.to_vec(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
        }
    }

    #[test]
    fn names_are_stable() {
        assert_eq!(
            file_name_for(
                "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx1.png?x=1"
            ),
            file_name_for(
                "https://s4.anilist.co/file/anilistcdn/media/anime/cover/large/bx1.png?x=1"
            )
        );
        assert!(file_name_for("https://x/y.png").ends_with(".png"));
        assert!(file_name_for("https://x/y").ends_with(".jpg"));
    }

    #[tokio::test]
    async fn fetch_cache_revalidate_gone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let clock = Arc::new(FixedClock(AtomicI64::new(1_000)));
        let t = Arc::new(Script::default());
        let cache = ImageCache::new(store, dir.path(), t.clone(), clock.clone(), 100);
        let url = "https://img/a.png";

        // Offline and uncached: nothing, no request.
        assert_eq!(cache.get(url, false).await, None);
        assert!(t.requests.lock().unwrap().is_empty());

        // Failure starts the cooldown.
        t.responses
            .lock()
            .unwrap()
            .push(ImageResponse::Failed("boom".into()));
        assert_eq!(cache.get(url, true).await, None);
        assert_eq!(cache.get(url, true).await, None);
        assert_eq!(t.requests.lock().unwrap().len(), 1);

        // After the cooldown: downloaded and cached.
        clock.0.store(1_100, Ordering::SeqCst);
        t.responses.lock().unwrap().push(ok(b"png1"));
        let p = cache.get(url, true).await.unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"png1");

        // Fresh: served from disk without a request, also offline.
        assert_eq!(cache.get(url, true).await, Some(p.clone()));
        assert_eq!(cache.get(url, false).await, Some(p.clone()));
        assert_eq!(t.requests.lock().unwrap().len(), 2);

        // Stale: conditional request with the ETag; 304 keeps the file.
        clock.0.store(1_300, Ordering::SeqCst);
        t.responses.lock().unwrap().push(ImageResponse::NotModified);
        assert_eq!(cache.get(url, true).await, Some(p.clone()));
        assert_eq!(
            t.requests.lock().unwrap().last().unwrap().etag.as_deref(),
            Some("\"v1\"")
        );

        // Stale again and gone: file and metadata removed.
        clock.0.store(1_500, Ordering::SeqCst);
        t.responses.lock().unwrap().push(ImageResponse::Gone);
        assert_eq!(cache.get(url, true).await, None);
        assert!(!p.exists());
        assert_eq!(cache.cached(url), None);
    }

    #[tokio::test]
    async fn kept_images_are_never_revalidated() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let clock = Arc::new(FixedClock(AtomicI64::new(1_000)));
        let t = Arc::new(Script::default());
        let cache = ImageCache::new(store, dir.path(), t.clone(), clock.clone(), 100);
        let url = "https://img/still.jpg";

        t.responses.lock().unwrap().push(ok(b"jpg"));
        let p = cache.get_kept(url, true).await.unwrap();
        // Long past the TTL: still served from disk, no request (#145).
        clock.0.store(1_000_000, Ordering::SeqCst);
        assert_eq!(cache.get_kept(url, true).await, Some(p));
        assert_eq!(t.requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn thumbnails_are_kept_and_failures_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let clock = Arc::new(FixedClock(AtomicI64::new(1_000)));
        let cache = ImageCache::new(store, dir.path(), Arc::new(Script::default()), clock, 100);
        let key = ImageCache::thumbnail_key(Path::new("/anime/ep 01.mkv"), 350, 7);
        assert_eq!(key, "mpv-thumb:/anime/ep 01.mkv|350|7");
        assert!(!cache.thumbnail_failed(&key));
        cache.mark_thumbnail_failed(&key);
        assert!(cache.thumbnail_failed(&key));

        let frame = dir.path().join("00000001.jpg");
        std::fs::write(&frame, b"jpg").unwrap();
        let kept = cache.put_thumbnail(&key, &frame).unwrap();
        assert_eq!(cache.cached(&key), Some(kept));
        assert!(!cache.thumbnail_failed(&key));
    }
}
