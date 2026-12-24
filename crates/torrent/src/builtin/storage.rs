//! Where the engine writes (#393): videos to their folder, everything else out of sight.
//!
//! Pieces overlap files, so a part of a file nobody wants, or all of a small one, arrives with
//! the video next to it. The engine needs it to verify the piece and to share it. It goes to a
//! file without a name in the engine's own folder, so it is never next to the episodes.

use super::video::{HEAD, is_video};
use librqbit::storage::filesystem::FilesystemStorageFactory;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{ManagedTorrentShared, TorrentMetadata};
use librqbit_core::lengths::ValidPieceIndex;
use std::any::TypeId;
use std::collections::HashSet;
use std::io::IoSlice;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(super) struct VideoStorage {
    /// Absolute: for the files that are not videos.
    pub parts: PathBuf,
    /// Indices of the videos.
    pub videos: Arc<HashSet<usize>>,
    /// A "video" that turned out to be something else once its first piece was there.
    pub fake: Arc<OnceLock<usize>>,
}

impl StorageFactory for VideoStorage {
    type Storage = Storage;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<Storage> {
        let files = FilesystemStorageFactory::default().create(shared, metadata)?;
        Ok(Storage {
            files: Box::new(files),
            to: self.clone(),
            heads: Arc::default(),
        })
    }

    /// librqbit keeps resume data only for its own file storage, which this is.
    fn is_type_id(&self, type_id: TypeId) -> bool {
        FilesystemStorageFactory::default().is_type_id(type_id)
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

/// The start of a video that lies in one piece.
struct Head {
    piece: u32,
    file: usize,
    len: usize,
}

pub(super) struct Storage {
    files: Box<dyn TorrentStorage>,
    to: VideoStorage,
    heads: Arc<Vec<Head>>,
}

impl TorrentStorage for Storage {
    fn init(
        &mut self,
        shared: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<()> {
        let mut file_infos = metadata.file_infos.clone();
        let piece_length = u64::from(metadata.lengths().default_piece_length());
        let mut heads = Vec::new();
        for (file, f) in file_infos.iter_mut().enumerate() {
            if !self.to.videos.contains(&file) {
                // Joined to the output folder, an absolute path replaces it.
                f.relative_filename = self.to.parts.join(file.to_string());
                continue;
            }
            let piece = f.piece_range.start;
            let len = f.len.min(HEAD as u64);
            // One that goes on in the next piece is checked when the file is complete.
            if f.offset_in_torrent + len <= (u64::from(piece) + 1) * piece_length {
                heads.push(Head {
                    piece,
                    file,
                    len: len as usize,
                });
            }
        }
        self.heads = Arc::new(heads);
        let redirected = TorrentMetadata {
            info: metadata.info.clone(),
            torrent_bytes: metadata.torrent_bytes.clone(),
            info_bytes: metadata.info_bytes.clone(),
            file_infos,
        };
        self.files.init(shared, &redirected)
    }

    fn on_piece_completed(&self, piece: ValidPieceIndex) -> anyhow::Result<()> {
        for h in self.heads.iter().filter(|h| h.piece == piece.get()) {
            let mut head = vec![0; h.len];
            self.files.pread_exact(h.file, 0, &mut head)?;
            if !is_video(&head) {
                let _ = self.to.fake.set(h.file);
            }
        }
        self.files.on_piece_completed(piece)
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(Storage {
            files: self.files.take()?,
            to: self.to.clone(),
            heads: self.heads.clone(),
        }))
    }

    fn pread_exact(&self, file: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.files.pread_exact(file, offset, buf)
    }

    fn pwrite_all(&self, file: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        self.files.pwrite_all(file, offset, buf)
    }

    fn pwrite_all_vectored(
        &self,
        file: usize,
        offset: u64,
        bufs: [IoSlice<'_>; 2],
    ) -> anyhow::Result<usize> {
        self.files.pwrite_all_vectored(file, offset, bufs)
    }

    fn remove_file(&self, file: usize, filename: &Path) -> anyhow::Result<()> {
        self.files.remove_file(file, filename)
    }

    fn remove_directory_if_empty(&self, path: &Path) -> anyhow::Result<()> {
        self.files.remove_directory_if_empty(path)
    }

    fn ensure_file_length(&self, file: usize, length: u64) -> anyhow::Result<()> {
        self.files.ensure_file_length(file, length)
    }
}
