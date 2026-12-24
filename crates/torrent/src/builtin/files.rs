//! What is inside a `.torrent` and where it goes on disk.

use super::video::{HEAD, is_video, is_video_name};
use crate::clients::{ClientError, ClientFile, ClientResult};
use crate::repo::BuiltinTorrent;
use crate::util::{is_device_name, sanitize_file_name};
use librqbit::TorrentStats;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// In [`BuiltinTorrent::unwanted`] of a magnet without metadata: no file is chosen yet. No file
/// has this index.
pub(super) const NONE_CHOSEN: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub(super) struct TorrentFiles {
    /// Lowercase hex.
    pub hash: String,
    pub name: String,
    /// One file without a folder of its own.
    single: bool,
    /// The videos (#393).
    files: Vec<File>,
    /// Indices of everything else: never wanted, see [`super::storage`].
    others: Vec<u32>,
}

#[derive(Clone, Debug)]
struct File {
    index: u32,
    /// Below the torrent's folder, as they are on disk.
    parts: Vec<String>,
    size: u64,
}

impl File {
    fn name(&self) -> &str {
        self.parts.last().map_or("", |n| n)
    }

    fn complete(&self, progress: &[u64]) -> bool {
        progress.get(self.index as usize).copied().unwrap_or(0) >= self.size
    }

    fn path(&self, output: &Path) -> PathBuf {
        let mut path = output.to_path_buf();
        path.extend(&self.parts);
        path
    }

    fn is_video(&self, output: &Path) -> std::io::Result<bool> {
        let mut head = Vec::new();
        let file = std::fs::File::open(self.path(output))?;
        file.take(HEAD as u64).read_to_end(&mut head)?;
        Ok(is_video(&head))
    }
}

/// What a part of a path is called on disk, or `None` when it is not a plain name.
fn disk_name(part: &str, windows: bool) -> Option<&str> {
    if matches!(part, "" | "." | "..") || part.contains(['/', '\\', '\0']) {
        return None;
    }
    if !windows {
        return Some(part);
    }
    // Windows drops these itself, and then a recorded path is not the one a scan finds.
    let name = part.trim_end_matches(['.', ' ']);
    // `C:x` would even replace the folder before it.
    let reserved = |c: char| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*');
    (!name.is_empty() && !name.contains(reserved) && !is_device_name(name)).then_some(name)
}

impl TorrentFiles {
    /// Read by librqbit, so the indices are the ones it uses.
    pub fn read(bytes: &[u8]) -> ClientResult<Self> {
        Self::read_for(bytes, cfg!(windows))
    }

    fn read_for(bytes: &[u8], windows: bool) -> ClientResult<Self> {
        let invalid = |e: String| ClientError::Rejected(format!("Invalid torrent file: {e}"));
        let torrent = librqbit::torrent_from_bytes(bytes).map_err(|e| invalid(e.to_string()))?;
        let hash = torrent.info_hash.as_string();
        let info = torrent
            .info
            .data
            .validate()
            .map_err(|e| invalid(e.to_string()))?;
        let (mut files, mut others) = (Vec::new(), Vec::new());
        let mut taken = HashSet::new();
        for (index, f) in info.iter_file_details().enumerate() {
            // Never written to disk (BEP 47).
            if f.attrs().padding {
                continue;
            }
            let names = f.filename.to_vec();
            if f.len == 0 || !names.last().is_some_and(|name| is_video_name(name)) {
                others.push(index as u32);
                continue;
            }
            let mut parts = Vec::with_capacity(names.len());
            for name in &names {
                let part = disk_name(name, windows)
                    .ok_or_else(|| ClientError::Rejected(format!("Invalid file name: {name}")))?;
                parts.push(part.to_string());
            }
            // Different names can be the same one on disk.
            let path = parts.join("/");
            let same = if windows {
                path.to_lowercase()
            } else {
                path.clone()
            };
            if !taken.insert(same) {
                return Err(ClientError::Rejected(format!("Duplicate file: {path}")));
            }
            files.push(File {
                index: index as u32,
                parts,
                size: f.len,
            });
        }
        Ok(TorrentFiles {
            name: info.name_or_else(|| hash.clone()).into_owned(),
            hash,
            single: info.info().files.is_none(),
            files,
            others,
        })
    }

    pub fn client_files(&self) -> Vec<ClientFile> {
        self.files
            .iter()
            .map(|f| {
                let path = f.parts.join("/");
                ClientFile {
                    index: f.index,
                    path: if self.single {
                        path
                    } else {
                        format!("{}/{path}", self.name)
                    },
                    size: f.size,
                }
            })
            .collect()
    }

    /// The `.torrent` of something to download: there must be a video in it.
    pub fn read_new(bytes: &[u8]) -> ClientResult<Self> {
        let files = Self::read(bytes)?;
        if files.files.is_empty() {
            return Err(ClientError::Rejected("No video files.".into()));
        }
        Ok(files)
    }

    /// The path of each video below the output folder, by index.
    pub fn videos(&self) -> HashMap<usize, PathBuf> {
        let video = |f: &File| (f.index as usize, f.parts.iter().collect());
        self.files.iter().map(video).collect()
    }

    /// Fill in a row whose files just became known, before the engine creates any of them. When
    /// it replaces a row of the same torrent, `existing` and `unfinished` are still that one's.
    pub fn describe(&self, t: &mut BuiltinTorrent) {
        t.name = self.name.clone();
        t.output = if self.single {
            t.folder.clone()
        } else {
            // librqbit leaves out the torrent's own folder when it is given an output folder.
            let folder = sanitize_file_name(&self.name);
            t.folder.join(if folder.is_empty() {
                &self.hash
            } else {
                &folder
            })
        };
        let all: Vec<u32> = self.files.iter().map(|f| f.index).collect();
        let none_chosen = t.unwanted.contains(&NONE_CHOSEN);
        t.unwanted = all.clone();
        self.select(t, if none_chosen { all } else { Vec::new() });
    }

    /// Sizes of the wanted files.
    pub fn wanted(&self, unwanted: &[u32]) -> impl Iterator<Item = u64> {
        self.files
            .iter()
            .filter(|f| !unwanted.contains(&f.index))
            .map(|f| f.size)
    }

    pub fn wanted_indices(&self, unwanted: &[u32]) -> impl Iterator<Item = usize> {
        self.files
            .iter()
            .filter(|f| !unwanted.contains(&f.index))
            .map(|f| f.index as usize)
    }

    /// Change the selection. A file that is new in it makes the torrent unfinished. It is looked
    /// for on disk: what is there and is not a rest of Seiton's own is the user's.
    pub fn select(&self, t: &mut BuiltinTorrent, mut unwanted: Vec<u32>) {
        unwanted.extend(&self.others);
        unwanted.sort_unstable();
        unwanted.dedup();
        for f in &self.files {
            let path = path_text(f, t);
            let listed = t.unfinished.contains(&path);
            let existing = t.existing.contains(&f.index);
            match (t.unwanted.contains(&f.index), unwanted.contains(&f.index)) {
                (true, false) => {
                    t.done_at = None;
                    t.existing.retain(|i| *i != f.index);
                    if (existing || !listed) && f.path(&t.output).exists() {
                        t.existing.push(f.index);
                    }
                    if !listed {
                        t.unfinished.push(path);
                    }
                }
                // The user's again, whatever is in it.
                (false, true) if existing => t.unfinished.retain(|p| *p != path),
                _ => {}
            }
        }
        t.unwanted = unwanted;
        t.size = self.wanted(&t.unwanted).sum();
    }

    /// Files that were complete and are not there any more: the user moved or deleted them.
    pub fn missing(&self, t: &BuiltinTorrent) -> Vec<u32> {
        self.files
            .iter()
            .filter(|f| !t.unwanted.contains(&f.index))
            .filter(|f| !t.unfinished.contains(&path_text(f, t)))
            .filter(|f| std::fs::metadata(f.path(&t.output)).map_or(true, |m| m.len() != f.size))
            .map(|f| f.index)
            .collect()
    }

    /// Whether the engine must look again at what it has for a new selection: a file that is new
    /// in it is not where its parts went before, and one that is not complete can be deleted.
    pub fn starts_over(&self, t: &BuiltinTorrent, unwanted: &[u32]) -> bool {
        let there = t.folder.is_dir();
        let mut wanted = self.files.iter().filter(|f| !unwanted.contains(&f.index));
        wanted.any(|f| {
            let deleted = || t.unfinished.contains(&path_text(f, t)) && !f.path(&t.output).exists();
            t.unwanted.contains(&f.index) || (there && deleted())
        })
    }

    /// Make the engine's numbers agree. It says that it has everything it was told to get before
    /// it counts the last piece for the files, and a pause in between loses that count. What it
    /// has everything of must be what the row wants: it was `loaded` with these unwanted files.
    pub fn settle(&self, t: &BuiltinTorrent, loaded: &[u32], stats: &mut TorrentStats) {
        // Without the numbers per file it has nothing loaded, and says it is finished too.
        stats.finished &= !stats.file_progress.is_empty() && t.unwanted == loaded;
        if stats.finished {
            for f in self.files.iter().filter(|f| !t.unwanted.contains(&f.index)) {
                if let Some(bytes) = stats.file_progress.get_mut(f.index as usize) {
                    *bytes = f.size;
                }
            }
        }
    }

    /// The row after a look at the engine; `stats` come from [`Self::settle`]. It is done only
    /// when no wanted file is left in the list, which does not change after that.
    pub fn next_row(&self, t: &BuiltinTorrent, stats: &TorrentStats, now: i64) -> BuiltinTorrent {
        let mut next = t.clone();
        next.have = have(t, &stats.file_progress).unwrap_or(t.have);
        if t.done_at.is_none() {
            next.unfinished = self.unfinished(t, &stats.file_progress);
            let mut wanted = self.files.iter().filter(|f| !t.unwanted.contains(&f.index));
            let left = wanted.any(|f| next.unfinished.contains(&path_text(f, t)));
            if stats.finished && !left {
                next.done_at = Some(now);
            }
        }
        next
    }

    /// [`BuiltinTorrent::unfinished`] from the bytes the engine has per file. One that is complete
    /// but is not a video stays in the list, so nothing takes it for an episode, and so does the
    /// rest of one that was deselected. One that left the list never returns: at most the engine
    /// misses a piece it shares with another file.
    pub fn unfinished(&self, t: &BuiltinTorrent, progress: &[u64]) -> Vec<String> {
        self.files
            .iter()
            .filter(|f| t.unfinished.contains(&path_text(f, t)))
            .filter(|f| {
                t.unwanted.contains(&f.index)
                    || !f.complete(progress)
                    || !f.is_video(&t.output).unwrap_or(false)
            })
            .map(|f| path_text(f, t))
            .collect()
    }

    /// The first wanted file that became complete and is not a video.
    pub fn fake(&self, t: &BuiltinTorrent, progress: &[u64]) -> ClientResult<Option<usize>> {
        let new = self
            .files
            .iter()
            .filter(|f| !t.unwanted.contains(&f.index) && f.complete(progress))
            .filter(|f| t.unfinished.contains(&path_text(f, t)));
        for f in new {
            let video = f
                .is_video(&t.output)
                .map_err(|e| ClientError::Other(format!("{}: {e}", f.name())))?;
            if !video {
                return Ok(Some(f.index as usize));
            }
        }
        Ok(None)
    }

    /// Delete a file that is not a video and return its name.
    pub fn delete_fake(&self, t: &BuiltinTorrent, index: usize) -> String {
        let is = |f: &File| f.index as usize == index;
        self.delete_where(t, |f| is(f) && !t.existing.contains(&f.index));
        let fake = self.files.iter().find(|f| is(f));
        fake.map(|f| f.name().to_string()).unwrap_or_default()
    }

    /// Delete a removed torrent's files: all that are wanted, or only what nobody can use, the
    /// ones that are not complete. Files from before stay unless they were asked for.
    pub fn delete(&self, t: &BuiltinTorrent, everything: bool) {
        self.delete_where(t, |f| {
            let broken = t.unfinished.contains(&path_text(f, t)) && !t.existing.contains(&f.index);
            broken || (everything && !t.unwanted.contains(&f.index))
        });
    }

    fn delete_where(&self, t: &BuiltinTorrent, which: impl Fn(&File) -> bool) {
        for f in self.files.iter().filter(|f| which(f)) {
            let path = f.path(&t.output);
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("could not delete {}: {e}", path.display());
            }
            // The torrent's own folders, once they are empty (`remove_dir` keeps others).
            for dir in path.ancestors().skip(1) {
                if !dir.starts_with(&t.output) || dir == t.folder {
                    break;
                }
                if std::fs::remove_dir(dir).is_err() {
                    break;
                }
            }
        }
    }
}

fn path_text(f: &File, t: &BuiltinTorrent) -> String {
    f.path(&t.output).to_string_lossy().into_owned()
}

/// Bytes of the wanted files. `None` while the engine checks the files.
pub(super) fn have(t: &BuiltinTorrent, progress: &[u64]) -> Option<u64> {
    (!progress.is_empty()).then(|| {
        progress
            .iter()
            .enumerate()
            .filter(|(i, _)| !t.unwanted.contains(&(*i as u32)))
            .map(|(_, bytes)| bytes)
            .sum()
    })
}

/// The file, or the folder of a batch.
pub(super) fn content_path(t: &BuiltinTorrent) -> PathBuf {
    if t.output.as_os_str().is_empty() || t.output == t.folder {
        t.folder.join(&t.name)
    } else {
        t.output.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_become_paths() {
        for bad in ["", ".", "..", "a/b", "a\\b", "/a", "\\a", "../a", "a\0"] {
            for windows in [false, true] {
                assert_eq!(disk_name(bad, windows), None, "{bad:?}");
            }
        }
        for good in [
            "Show - 01.mkv",
            "..hack - 01.mkv",
            ".hack",
            "Show... - 01.mkv",
            "葬送のフリーレン 01.mkv",
        ] {
            for windows in [false, true] {
                assert_eq!(disk_name(good, windows), Some(good));
            }
        }
    }

    #[test]
    fn names_windows_treats_specially() {
        for bad in [
            "...",
            ". .",
            ".. ",
            " ",
            "C:x.mkv",
            "a?.mkv",
            "a\u{1}.mkv",
            "a\n",
            "NUL",
            "nul.mkv",
            "Con .mkv",
            "aux. ",
            "COM1.x.mkv",
            "lpt\u{b9}.mkv",
            "CONIN$",
            "conout$.mkv",
        ] {
            assert_eq!(disk_name(bad, true), None, "{bad:?}");
            assert_eq!(disk_name(bad, false), Some(bad));
        }
        for (name, on_windows) in [
            ("Season 1.", "Season 1"),
            ("Show Vol.1. .", "Show Vol.1"),
            ("Show ", "Show"),
            (" Show", " Show"),
            ("Console.mkv", "Console.mkv"),
            ("COM10.mkv", "COM10.mkv"),
        ] {
            assert_eq!(disk_name(name, true), Some(on_windows));
            assert_eq!(disk_name(name, false), Some(name));
        }
    }

    /// A batch with one byte in each file.
    fn batch(name: &str, paths: &[&[&str]]) -> Vec<u8> {
        let text = |s: &str| format!("{}:{s}", s.len());
        let file = |path: &&[&str]| {
            let path: String = path.iter().map(|p| text(p)).collect();
            format!("d6:lengthi1e4:pathl{path}ee")
        };
        let files: String = paths.iter().map(file).collect();
        let (name, hash) = (text(name), text(&"x".repeat(20)));
        format!("d4:infod5:filesl{files}e4:name{name}12:piece lengthi16384e6:pieces{hash}ee").into()
    }

    #[test]
    fn a_folder_is_called_what_windows_calls_it() {
        let torrent = batch("Show.", &[&["Season 1.", "a.mkv"], &["NUL", "CON.txt"]]);
        for (windows, folder) in [(true, "Season 1"), (false, "Season 1.")] {
            let files = TorrentFiles::read_for(&torrent, windows).unwrap();
            let path = Path::new(folder).join("a.mkv");
            assert_eq!(files.videos(), HashMap::from([(0, path.clone())]));
            let mut t = BuiltinTorrent {
                folder: "anime".into(),
                ..Default::default()
            };
            files.describe(&mut t);
            let output = Path::new("anime").join("Show");
            assert_eq!(content_path(&t), output);
            assert_eq!(t.unfinished, [output.join(path).to_string_lossy()]);
        }
    }

    #[test]
    fn files_that_become_the_same_one_are_refused() {
        let torrent = batch("Show", &[&["S1", "a.mkv"], &["S1.", "a.mkv"]]);
        assert!(matches!(
            TorrentFiles::read_for(&torrent, true),
            Err(ClientError::Rejected(_))
        ));
        assert!(TorrentFiles::read_for(&torrent, false).is_ok());
        let torrent = batch("Show", &[&["S1", "a.mkv"], &["s1", "A.mkv"]]);
        assert!(TorrentFiles::read_for(&torrent, true).is_err());
        assert!(TorrentFiles::read_for(&torrent, false).is_ok());
    }

    #[test]
    fn a_device_anywhere_in_a_path_is_refused_on_windows() {
        for path in [["NUL", "a.mkv"], ["S1", "nul.mkv"]] {
            let torrent = batch("Show", &[&path]);
            assert!(TorrentFiles::read_for(&torrent, true).is_err());
            assert!(TorrentFiles::read_for(&torrent, false).is_ok());
        }
    }

    #[test]
    fn done_only_with_every_wanted_file() {
        let torrent = batch("Show", &[&["a.mkv"], &["b.mkv"], &["c.txt"]]);
        let files = TorrentFiles::read_for(&torrent, false).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut t = BuiltinTorrent {
            folder: dir.path().into(),
            ..Default::default()
        };
        files.describe(&mut t);
        std::fs::create_dir(&t.output).unwrap();
        let [a, b] = ["a.mkv", "b.mkv"].map(|name| t.output.join(name));
        for path in [&a, &b] {
            std::fs::write(path, super::super::engine::tests::bytes(100, 1)).unwrap();
        }
        // The files that are left, and whether it is done.
        let look = |loaded: &[u32], finished, progress: &[u64]| {
            let mut stats = TorrentStats {
                state: librqbit::TorrentStatsState::Live,
                file_progress: progress.to_vec(),
                error: None,
                progress_bytes: 0,
                uploaded_bytes: 0,
                total_bytes: 0,
                finished,
                live: None,
            };
            files.settle(&t, loaded, &mut stats);
            let next = files.next_row(&t, &stats, 5);
            (next.unfinished, next.done_at)
        };
        let text = |path: &PathBuf| path.to_string_lossy().into_owned();
        let both = vec![text(&a), text(&b)];
        assert_eq!(look(&[2], false, &[1, 0, 0]), (vec![text(&b)], None));
        assert_eq!(look(&[2], true, &[1, 1, 0]), (vec![], Some(5)));
        // The last piece is not counted for its file yet.
        assert_eq!(look(&[2], true, &[1, 0, 0]), (vec![], Some(5)));
        // Finished with what was selected before.
        assert_eq!(look(&[1, 2], true, &[1, 0, 0]), (vec![text(&b)], None));
        // Nothing loaded.
        assert_eq!(look(&[2], true, &[]), (both, None));
        // Moved away at that moment: `fake` reports it.
        std::fs::remove_file(&b).unwrap();
        assert_eq!(look(&[2], true, &[1, 0, 0]), (vec![text(&b)], None));
        assert!(files.fake(&t, &[1, 1, 0]).is_err());
    }
}
