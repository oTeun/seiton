//! Folder watching (LIBR-07, SET-LIB-02, MATCH-18): the `notify` crate reports changes under
//! the library folders; a debouncer waits until they settle (Seanime's auto-scanner re-waits
//! while events keep arriving), then the owner rescans the changed files.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{EventKind, RecursiveMode, Watcher};

/// Waits for a quiet period after the last event, but never longer than `max_wait` after the
/// first one (a long download must not postpone the scan forever).
#[derive(Clone, Debug)]
pub struct Debouncer {
    quiet: Duration,
    max_wait: Duration,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Debouncer {
    pub fn new(quiet: Duration, max_wait: Duration) -> Self {
        Debouncer {
            quiet,
            max_wait: max_wait.max(quiet),
            first: None,
            last: None,
        }
    }

    /// A change happened at `now`.
    pub fn event(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    pub fn is_pending(&self) -> bool {
        self.first.is_some()
    }

    /// Time left until the batch is due (`None` when nothing is pending).
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        let (first, last) = (self.first?, self.last?);
        let by_quiet = (last + self.quiet).saturating_duration_since(now);
        let by_max = (first + self.max_wait).saturating_duration_since(now);
        Some(by_quiet.min(by_max))
    }

    /// True (and reset) when the pending batch is due.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if self.due_in(now) == Some(Duration::ZERO) {
            self.first = None;
            self.last = None;
            true
        } else {
            false
        }
    }
}

/// Whether a change to `path` can affect the index: video files, and folders (a moved or
/// deleted folder takes its files with it; folders have no extension).
pub fn is_relevant_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if name.is_empty() || name.starts_with('.') {
        return false;
    }
    seiton_matching::is_video_file(&name) || path.extension().is_none() || path.is_dir()
}

fn is_relevant(ev: &notify::Event) -> bool {
    match ev.kind {
        EventKind::Access(_) | EventKind::Other => false,
        _ => ev.paths.iter().any(|p| is_relevant_path(p)),
    }
}

/// Watches library folders; dropping it stops watching (and its debounce thread).
pub struct FolderWatcher {
    _watcher: notify::RecommendedWatcher,
}

impl FolderWatcher {
    /// Watch `folders` recursively (missing folders are skipped) and call `on_change` once
    /// per settled batch of relevant changes, on a background thread.
    pub fn start(
        folders: &[PathBuf],
        quiet: Duration,
        max_wait: Duration,
        on_change: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<()>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res
                && is_relevant(&ev)
            {
                let _ = tx.send(());
            }
        })
        .map_err(|e| e.to_string())?;
        let mut watching = 0;
        for f in folders.iter().filter(|f| f.is_dir()) {
            match watcher.watch(f, RecursiveMode::Recursive) {
                Ok(()) => watching += 1,
                Err(e) => tracing::warn!("cannot watch {}: {e}", f.display()),
            }
        }
        if watching == 0 {
            return Err("no library folder can be watched".into());
        }
        std::thread::Builder::new()
            .name("library-watch".into())
            .spawn(move || {
                let mut d = Debouncer::new(quiet, max_wait);
                loop {
                    let msg = match d.due_in(Instant::now()) {
                        None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                        Some(wait) => rx.recv_timeout(wait),
                    };
                    match msg {
                        Ok(()) => d.event(Instant::now()),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if d.take_due(Instant::now()) {
                        on_change();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(FolderWatcher { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_waits_for_quiet_with_a_cap() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut d = Debouncer::new(s(5), s(20));
        assert_eq!(d.due_in(t0), None);
        assert!(!d.take_due(t0));
        d.event(t0);
        assert_eq!(d.due_in(t0), Some(s(5)));
        d.event(t0 + s(4));
        assert!(!d.take_due(t0 + s(6)));
        assert_eq!(d.due_in(t0 + s(6)), Some(s(3)));
        assert!(d.take_due(t0 + s(9)));
        assert!(!d.is_pending());
        // Events every 4 s never go quiet: the cap fires 20 s after the first.
        let mut d = Debouncer::new(s(5), s(20));
        for i in 0..6 {
            d.event(t0 + s(i * 4));
        }
        assert_eq!(d.due_in(t0 + s(20)), Some(Duration::ZERO));
        assert!(d.take_due(t0 + s(20)));
    }

    #[test]
    fn relevant_paths() {
        assert!(is_relevant_path(Path::new("E:/Anime/Show/ep 01.mkv")));
        assert!(is_relevant_path(Path::new("E:/Anime/Show")));
        assert!(!is_relevant_path(Path::new("E:/Anime/Show/notes.txt")));
        assert!(!is_relevant_path(Path::new("E:/Anime/.hidden")));
    }

    #[test]
    fn watcher_reports_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let w = FolderWatcher::start(
            &[dir.path().to_path_buf()],
            Duration::from_millis(100),
            Duration::from_secs(2),
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        std::fs::write(dir.path().join("Show - 01.mkv"), b"x").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        drop(w);
        assert!(
            FolderWatcher::start(
                &[dir.path().join("missing")],
                Duration::from_millis(1),
                Duration::from_millis(1),
                || {}
            )
            .is_err()
        );
    }
}
