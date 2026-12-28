//! Which library folders are there right now (#258). `is_dir` on a disconnected network share
//! can hang for seconds, so the pages read the last answer and the checks run on a blocking
//! thread: when Library or Settings opens, when the window becomes active, and with every scan.
//! A folder that is back is scanned and watched again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::Context;

use crate::state::AppState;

#[derive(Default)]
struct Check {
    /// The last answer; `None` until the first one.
    available: Option<bool>,
    /// The check under way.
    running: Option<u64>,
    /// Asked for again meanwhile: the running check's answer is already out of date.
    again: bool,
}

/// The last known state of every library folder.
#[derive(Default)]
pub struct FolderChecks {
    folders: HashMap<PathBuf, Check>,
    next: u64,
    /// Bumped when an answer differs from the one before.
    version: u64,
}

/// What to do after a check came back.
#[derive(Debug, PartialEq, Eq)]
enum Checked {
    /// Nothing new, or the folder is gone from the settings.
    Same,
    Gone,
    Back,
    /// The answer was stale: check once more.
    Again,
}

impl FolderChecks {
    /// Whether `folder` was there at the last check. A folder not checked yet counts as
    /// there, so a page does not flash "Not connected" while it opens.
    pub fn available(&self, folder: &Path) -> bool {
        self.folders
            .get(folder)
            .and_then(|c| c.available)
            .unwrap_or(true)
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Start checking `folder`: the token to finish with, or `None` while a check runs (a
    /// hanging share keeps one thread busy, not one per request).
    fn start(&mut self, folder: &Path) -> Option<u64> {
        let check = self.folders.entry(folder.to_path_buf()).or_default();
        if check.running.is_some() {
            check.again = true;
            return None;
        }
        self.next += 1;
        check.running = Some(self.next);
        Some(self.next)
    }

    fn finish(&mut self, folder: &Path, token: u64, available: bool) -> Checked {
        let Some(check) = self
            .folders
            .get_mut(folder)
            .filter(|c| c.running == Some(token))
        else {
            return Checked::Same;
        };
        check.running = None;
        if std::mem::take(&mut check.again) {
            return Checked::Again;
        }
        if check.available.replace(available).unwrap_or(true) == available {
            return Checked::Same;
        }
        self.version += 1;
        if available {
            Checked::Back
        } else {
            Checked::Gone
        }
    }

    /// Forget folders that are no longer library folders.
    fn retain(&mut self, folders: &[PathBuf]) {
        self.folders.retain(|f, _| folders.contains(f));
    }
}

impl AppState {
    /// Check every library folder again, off the UI thread.
    pub fn check_library_folders(&mut self, cx: &mut Context<Self>) {
        let folders = self.settings.library.folders.clone();
        self.lib.folders.retain(&folders);
        for folder in folders {
            self.check_library_folder(folder, cx);
        }
    }

    fn check_library_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let Some(token) = self.lib.folders.start(&folder) else {
            return;
        };
        let path = folder.clone();
        let check = gpui_tokio::Tokio::spawn(cx, async move {
            tokio::task::spawn_blocking(move || path.is_dir()).await
        });
        cx.spawn(async move |this, cx| {
            let available = matches!(check.await, Ok(Ok(true)));
            let _ = this.update(cx, |s, cx| {
                match s.lib.folders.finish(&folder, token, available) {
                    Checked::Same => {}
                    Checked::Gone => cx.notify(),
                    // The watcher skips a folder that is not there when it starts.
                    Checked::Back => {
                        s.restart_watcher(cx);
                        s.scan_library(false, false, cx);
                        cx.notify();
                    }
                    Checked::Again => s.check_library_folder(folder, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_counts_as_there_until_checked() {
        let mut c = FolderChecks::default();
        let f = Path::new("/m/Anime");
        assert!(c.available(f));
        let t = c.start(f).unwrap();
        assert!(c.available(f));
        assert_eq!(c.finish(f, t, true), Checked::Same);
        assert_eq!(c.version(), 0);

        let t = c.start(f).unwrap();
        assert_eq!(c.finish(f, t, false), Checked::Gone);
        assert!(!c.available(f));
        assert_eq!(c.version(), 1);
        let t = c.start(f).unwrap();
        assert_eq!(c.finish(f, t, false), Checked::Same);
        let t = c.start(f).unwrap();
        assert_eq!(c.finish(f, t, true), Checked::Back);
    }

    #[test]
    fn a_request_during_a_check_makes_its_answer_stale() {
        let mut c = FolderChecks::default();
        let f = Path::new("/m/Anime");
        let t = c.start(f).unwrap();
        assert_eq!(c.start(f), None, "one check per folder at a time");
        assert_eq!(c.finish(f, t, false), Checked::Again);
        assert!(c.available(f), "the stale answer is not kept");
        let t = c.start(f).unwrap();
        assert_eq!(c.finish(f, t, false), Checked::Gone);
    }

    #[test]
    fn answers_for_removed_folders_are_dropped() {
        let mut c = FolderChecks::default();
        let f = Path::new("/m/Anime");
        let old = c.start(f).unwrap();
        c.retain(&[]);
        assert_eq!(c.finish(f, old, false), Checked::Same);
        // Added again: the first check's answer does not count for the new one.
        let new = c.start(f).unwrap();
        assert_eq!(c.finish(f, old, false), Checked::Same);
        assert!(c.available(f));
        assert_eq!(c.finish(f, new, false), Checked::Gone);
    }
}
