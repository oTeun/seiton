//! What is inside a `.torrent` and where it goes on disk.

use super::video::{HEAD, is_video, is_video_name};
use crate::clients::{ClientError, ClientFile, ClientResult};
use crate::repo::BuiltinTorrent;
use crate::util::sanitize_file_name;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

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
    /// Below the torrent's folder.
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

/// A name librqbit would write as it is, and that means something else on this system: `C:x`
/// even replaces the folder before it on Windows.
fn usable_name(part: &str) -> bool {
    let reserved: &[char] = if cfg!(windows) {
        &['<', '>', ':', '"', '|', '?', '*', '\0']
    } else {
        &['\0']
    };
    !part.contains(reserved)
}

impl TorrentFiles {
    /// Read by librqbit, so the indices and paths are the ones it uses.
    pub fn read(bytes: &[u8]) -> ClientResult<Self> {
        let invalid = |e: String| ClientError::Rejected(format!("Invalid torrent file: {e}"));
        let torrent = librqbit::torrent_from_bytes(bytes).map_err(|e| invalid(e.to_string()))?;
        let hash = torrent.info_hash.as_string();
        let info = torrent
            .info
            .data
            .validate()
            .map_err(|e| invalid(e.to_string()))?;
        let (mut files, mut others) = (Vec::new(), Vec::new());
        for (index, f) in info.iter_file_details().enumerate() {
            // Never written to disk (BEP 47).
            if f.attrs().padding {
                continue;
            }
            let parts = f.filename.to_vec();
            if f.len == 0 || !parts.last().is_some_and(|name| is_video_name(name)) {
                others.push(index as u32);
                continue;
            }
            if let Some(bad) = parts.iter().find(|p| !usable_name(p)) {
                return Err(ClientError::Rejected(format!("Invalid file name: {bad}")));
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

    pub fn videos(&self) -> HashSet<usize> {
        self.files.iter().map(|f| f.index as usize).collect()
    }

    /// Fill in a row whose files just became known, before the engine creates any of them.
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
        let on_disk = |f: &&File| f.path(&t.output).exists();
        t.existing = self.files.iter().filter(on_disk).map(|f| f.index).collect();
        t.unfinished = self.files.iter().map(|f| path_text(f, t)).collect();
        t.unwanted = self.others.clone();
        t.size = self.wanted(&t.unwanted).sum();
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

    /// Change the selection. A file that is wanted again makes the torrent unfinished.
    pub fn select(&self, t: &mut BuiltinTorrent, mut unwanted: Vec<u32>) {
        unwanted.extend(&self.others);
        unwanted.sort_unstable();
        unwanted.dedup();
        for f in &self.files {
            if t.unwanted.contains(&f.index) && !unwanted.contains(&f.index) {
                t.done_at = None;
                let path = path_text(f, t);
                if !t.unfinished.contains(&path) {
                    t.unfinished.push(path);
                }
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

    /// [`BuiltinTorrent::unfinished`] from the bytes the engine has per file. A file that was
    /// there before and is not wanted is the user's, whatever is in it. One that is complete but
    /// is not a video stays in the list, so nothing takes it for an episode.
    pub fn unfinished(&self, t: &BuiltinTorrent, progress: &[u64]) -> Vec<String> {
        self.files
            .iter()
            .filter(|f| !(t.unwanted.contains(&f.index) && t.existing.contains(&f.index)))
            .filter(|f| {
                !f.complete(progress)
                    || (t.unfinished.contains(&path_text(f, t))
                        && !f.is_video(&t.output).unwrap_or(false))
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

    /// Delete a removed torrent's files: all of them, or only what nobody can use, the ones that
    /// are not complete. Files from before the torrent stay unless they were asked for.
    pub fn delete(&self, t: &BuiltinTorrent, everything: bool) {
        self.delete_where(t, |f| {
            let existed = t.existing.contains(&f.index);
            if everything {
                !(existed && t.unwanted.contains(&f.index))
            } else {
                !existed && t.unfinished.contains(&path_text(f, t))
            }
        });
    }

    /// Delete what the engine left of files that were not wanted: pieces span files.
    pub fn delete_leftovers(&self, t: &BuiltinTorrent) {
        self.delete_where(t, |f| {
            t.unwanted.contains(&f.index)
                && !t.existing.contains(&f.index)
                && t.unfinished.contains(&path_text(f, t))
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
