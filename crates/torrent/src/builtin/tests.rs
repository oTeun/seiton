//! `Builtin` against a seeder on this computer: no network.

use super::engine::tests::{bytes, local_engine, seed};
use super::*;
use crate::download::{DownloadOrigin, DownloadRequest, DownloadState};
use crate::service::SystemClock;
use crate::settings::ClientKind;
use seiton_store::Store;
use std::path::Path;

struct Rig {
    dir: tempfile::TempDir,
    store: Store,
    seeder: Engine,
}

impl Rig {
    async fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("anime")).unwrap();
        std::fs::create_dir_all(dir.path().join("seed")).unwrap();
        Rig {
            store: Store::open_in_memory().unwrap(),
            seeder: local_engine(&dir.path().join("seeder")).await,
            dir,
        }
    }

    fn anime(&self) -> PathBuf {
        self.dir.path().join("anime")
    }

    fn seed_dir(&self) -> PathBuf {
        self.dir.path().join("seed")
    }

    fn state_dir(&self) -> PathBuf {
        self.dir.path().join("engine")
    }

    /// The client as the app starts it.
    fn client(&self, settings: BuiltinSettings) -> Client {
        self.client_with_peers(settings, true)
    }

    fn client_with_peers(&self, settings: BuiltinSettings, peers: bool) -> Client {
        let (tx, events) = async_channel::unbounded();
        let port = self.seeder.listen_port().unwrap();
        let peers = if peers {
            vec![(std::net::Ipv4Addr::LOCALHOST, port).into()]
        } else {
            Vec::new()
        };
        let b = Builtin::build(
            TorrentDb::open(self.store.clone()).unwrap(),
            Arc::new(SystemClock),
            tx,
            self.state_dir(),
            settings,
            Some(peers),
        );
        let task = tokio::spawn({
            let b = b.clone();
            async move { b.run().await }
        });
        Client { b, events, task }
    }

    /// A batch of `sizes.len()` files, seeded; returns its `.torrent`.
    async fn batch(&self, sizes: &[usize]) -> Vec<u8> {
        let folder = self.seed_dir().join("Show Batch");
        std::fs::create_dir_all(&folder).unwrap();
        for (i, size) in sizes.iter().enumerate() {
            std::fs::write(folder.join(episode(i)), bytes(*size, i as u8 + 1)).unwrap();
        }
        seed(&self.seeder, &folder, &folder).await
    }

    async fn single(&self, size: usize) -> Vec<u8> {
        let file = self.seed_dir().join(episode(0));
        std::fs::write(&file, bytes(size, 7)).unwrap();
        seed(&self.seeder, &file, &self.seed_dir()).await
    }
}

fn episode(i: usize) -> String {
    format!("Show - 0{}.mkv", i + 1)
}

struct Client {
    b: Builtin,
    events: async_channel::Receiver<TorrentEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl Client {
    async fn close(self) {
        self.b.close().await;
        self.task.await.unwrap();
    }

    async fn only(&self) -> ClientTorrent {
        let mut list = self.b.list().await.unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        list.remove(0)
    }

    async fn until(&self, what: &str, done: impl Fn(&ClientTorrent) -> bool) -> ClientTorrent {
        for _ in 0..600 {
            let t = self.only().await;
            if done(&t) {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not {what}: {:?}", self.b.shared.db.builtin_torrents());
    }

    fn events(&self) -> Vec<TorrentEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }
}

fn file(torrent: &[u8], folder: &Path) -> AddRequest {
    AddRequest {
        torrent_file: Some(torrent.to_vec()),
        filename: "Show".into(),
        destination: Some(folder.to_path_buf()),
        ..Default::default()
    }
}

fn seed_forever() -> BuiltinSettings {
    BuiltinSettings {
        upnp: false,
        seed_ratio_percent: None,
        ..Default::default()
    }
}

fn no_seeding() -> BuiltinSettings {
    BuiltinSettings {
        seed_ratio_percent: Some(0),
        ..seed_forever()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_downloads_finishes_and_seeds() {
    let rig = Rig::new().await;
    let torrent = rig.single(3_000_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client(seed_forever());

    // The queue row it was handed off from.
    let db = &c.b.shared.db;
    let mut job = DownloadRequest::from_item(
        &crate::model::TorrentItem {
            title: "Show".into(),
            info_hash: Some(hash.to_uppercase()),
            link: "https://example.org/1".into(),
            ..Default::default()
        },
        None,
        None,
        DownloadOrigin::Manual,
    );
    job.client = ClientKind::Builtin;
    job.id = db.enqueue_download(&job, 1).unwrap().unwrap();
    job.state = DownloadState::HandedOff;
    db.update_download(&job, 1).unwrap();

    let magnet = AddRequest {
        magnet: Some(format!("magnet:?xt=urn:btih:{hash}&dn=Show")),
        torrent_file: None,
        ..file(&[], &rig.anime())
    };
    assert_eq!(c.b.add(magnet.clone()).await, Ok(AddOutcome::Added));
    assert_eq!(c.b.add(magnet).await, Ok(AddOutcome::AlreadyExists));
    assert!(c.b.exists(hash.to_uppercase()).await.unwrap());

    let t = c
        .until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    let path = rig.anime().join(episode(0));
    assert_eq!((t.name.as_str(), t.size), ("Show - 01.mkv", 3_000_000));
    assert_eq!((t.progress, t.eta), (1.0, 0));
    assert_eq!(t.content_path, path.to_string_lossy());
    assert_eq!(std::fs::read(&path).unwrap(), bytes(3_000_000, 7));
    assert!(c.b.unfinished_files().is_empty());
    let files = c.b.files(hash).await.unwrap();
    assert_eq!(files[0].path, "Show - 01.mkv");

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        db.download(job.id).unwrap().unwrap().state,
        DownloadState::Done
    );
    let events = c.events();
    let count = |f: &dyn Fn(&TorrentEvent) -> bool| events.iter().filter(|e| f(e)).count();
    assert_eq!(count(&|e| *e == TorrentEvent::FilesCompleted), 1);
    assert_eq!(count(&|e| *e == TorrentEvent::DownloadsChanged), 1);
    assert_eq!(count(&|e| matches!(e, TorrentEvent::Notify(_))), 1);
    assert!(count(&|e| matches!(e, TorrentEvent::Transfers(_))) > 0);
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_gets_its_folder_and_only_the_selected_files() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[400_000, 400_000, 400_000]).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client(no_seeding());

    let paused = AddRequest {
        paused: true,
        ..file(&torrent, &rig.anime())
    };
    assert_eq!(c.b.add(paused).await, Ok(AddOutcome::Added));
    let files = c.b.files(hash.clone()).await.unwrap();
    // In the order the folder was read.
    let index = |i: usize| {
        let path = format!("Show Batch/{}", episode(i));
        files.iter().find(|f| f.path == path).unwrap().index
    };
    let (first, second, third) = (index(0), index(1), index(2));
    assert_eq!(c.only().await.status, TorrentStatus::Paused);
    assert!(matches!(
        c.b.set_file_priority(hash.clone(), vec![first, second, third], 0)
            .await,
        Err(ClientError::Rejected(_))
    ));
    c.b.set_file_priority(hash.clone(), vec![first, third], 0)
        .await
        .unwrap();
    assert_eq!(c.only().await.size, 400_000);
    c.b.resume(vec![hash.clone()]).await.unwrap();

    // Without seeding it stops once it is complete, and leaves nothing of the other files.
    c.until("stopped", |t| t.status == TorrentStatus::Stopped)
        .await;
    let folder = rig.anime().join("Show Batch");
    assert_eq!(
        std::fs::read(folder.join(episode(1))).unwrap(),
        bytes(400_000, 2)
    );
    assert!(!folder.join(episode(0)).exists() && !folder.join(episode(2)).exists());
    assert!(c.b.unfinished_files().is_empty());

    // Selecting another file later downloads it too.
    c.b.set_file_priority(hash.clone(), vec![third], 1)
        .await
        .unwrap();
    assert_eq!(c.b.unfinished_files().len(), 1);
    c.b.resume(vec![hash.clone()]).await.unwrap();
    c.until("stopped again", |t| t.status == TorrentStatus::Stopped)
        .await;
    assert_eq!(
        std::fs::read(folder.join(episode(2))).unwrap(),
        bytes(400_000, 3)
    );

    // Removing keeps complete files; removing with files takes the empty folder along.
    c.b.remove(vec![hash.clone()], false).await.unwrap();
    assert!(c.b.list().await.unwrap().is_empty());
    assert_eq!(
        c.b.add(file(&torrent, &rig.anime())).await,
        Ok(AddOutcome::Added)
    );
    assert!(folder.join(episode(1)).exists());
    c.until("all three", |t| t.status == TorrentStatus::Stopped)
        .await;
    c.b.remove(vec![hash.clone()], true).await.unwrap();
    c.b.removal_done(&hash).await.unwrap();
    assert!(!folder.exists() && rig.anime().is_dir());
    c.close().await;
}

/// Deselecting while it downloads, a pause, a restart in the middle and removal of the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfinished_download_survives_a_restart() {
    let rig = Rig::new().await;
    let torrent = rig.single(3_000_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let path = rig.anime().join(episode(0));

    // Slow enough to be caught halfway.
    let slow = BuiltinSettings {
        down_limit_kib: 512,
        ..seed_forever()
    };
    let c = rig.client(slow.clone());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("under way", |t| t.progress > 0.0).await;
    assert_eq!(c.b.unfinished_files(), [path.to_string_lossy()]);
    c.b.pause(vec![hash.clone()]).await.unwrap();
    let t = c.only().await;
    assert_eq!((t.status, t.download_speed), (TorrentStatus::Paused, 0));
    assert!(t.progress < 1.0);
    c.close().await;

    // Paused stays paused, without an engine.
    let c = rig.client(slow);
    assert_eq!(c.only().await.status, TorrentStatus::Paused);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(lock(&c.b.shared.live).is_empty());
    c.b.set_settings(seed_forever());
    c.b.resume(vec![hash.clone()]).await.unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert_eq!(std::fs::read(&path).unwrap(), bytes(3_000_000, 7));
    c.close().await;

    // Deleted by the user while Seiton was closed: it is not downloaded again by itself.
    std::fs::remove_file(&path).unwrap();
    let c = rig.client(seed_forever());
    c.until("stopped", |t| t.status == TorrentStatus::Stopped)
        .await;
    assert!(!path.exists());
    // Asking for it again does.
    assert_eq!(
        c.b.add(file(&torrent, &rig.anime())).await,
        Ok(AddOutcome::Added)
    );
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(path.exists());
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_unfinished_download_leaves_no_broken_episode() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[400_000, 400_000]).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let folder = rig.anime().join("Show Batch");
    // One file is the user's, from before.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(episode(0)), b"mine").unwrap();
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    for _ in 0..200 {
        if folder.join(episode(1)).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(folder.join(episode(1)).exists(), "created up front");
    assert_eq!(c.b.unfinished_files().len(), 2);
    c.b.remove(vec![hash.clone()], false).await.unwrap();
    c.b.removal_done(&hash).await.unwrap();
    assert!(folder.join(episode(0)).exists());
    assert!(!folder.join(episode(1)).exists());
    c.close().await;
}

/// Every file below `dir`.
fn on_disk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(on_disk(&path));
        } else {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// #393: files that are not videos never get near the episodes, although small ones arrive
/// whole, in the same piece as a video.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_videos_reach_the_anime_folder() {
    let rig = Rig::new().await;
    let batch = rig.seed_dir().join("Show Batch");
    std::fs::create_dir_all(&batch).unwrap();
    for (name, content) in [
        ("0 setup.exe", b"MZ small enough for one piece".to_vec()),
        ("Show - 01.ass", b"[Script Info]".to_vec()),
        ("Show - 03.mkv.exe", bytes(100_000, 9)),
    ] {
        std::fs::write(batch.join(name), content).unwrap();
    }
    let torrent = rig.batch(&[200_001, 200_001]).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let folder = rig.anime().join("Show Batch");
    let episodes = [folder.join(episode(0)), folder.join(episode(1))];

    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    let t = c
        .until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert_eq!((t.size, t.progress), (400_002, 1.0));
    assert_eq!(on_disk(&rig.anime()), episodes);
    assert_eq!(std::fs::read(&episodes[0]).unwrap(), bytes(200_001, 1));
    // What came along has no name, and cannot be asked for.
    let parts = on_disk(&c.b.parts_dir(&hash));
    assert_eq!(parts.len(), 3);
    assert!(parts.iter().all(|p| p.extension().is_none()), "{parts:?}");
    assert_eq!(c.b.files(hash.clone()).await.unwrap().len(), 2);
    let all = (0..5).collect::<Vec<u32>>();
    c.b.set_file_priority(hash.clone(), all, 1).await.unwrap();
    assert_eq!(c.only().await.size, 400_002);
    c.close().await;

    // The resume data still counts with this storage: nothing is downloaded after a restart.
    let c = rig.client_with_peers(seed_forever(), false);
    c.until("loaded", |_| !lock(&c.b.shared.live).is_empty())
        .await;
    assert_eq!(c.only().await.status, TorrentStatus::Seeding);
    c.b.remove(vec![hash.clone()], false).await.unwrap();
    c.b.removal_done(&hash).await.unwrap();
    assert_eq!(on_disk(&rig.anime()), episodes);
    assert!(!c.b.parts_dir(&hash).exists());
    c.close().await;
}

/// #393: a program under an episode's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_is_no_video_is_stopped_and_deleted() {
    let rig = Rig::new().await;
    let fake = |len: usize| {
        let mut b = bytes(len, 3);
        b[..4].copy_from_slice(b"MZ\x90\0");
        b
    };
    let seeded = rig.seed_dir().join(episode(0));
    // At this speed it takes seconds, so it is stopped after its first piece.
    std::fs::write(&seeded, fake(8_000_000)).unwrap();
    let torrent = seed(&rig.seeder, &seeded, &rig.seed_dir()).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let slow = BuiltinSettings {
        down_limit_kib: 1024,
        ..seed_forever()
    };
    let c = rig.client(slow);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    let t = c
        .until("refused", |t| t.status == TorrentStatus::Other)
        .await;
    assert!(t.progress < 0.9, "{t:?}");
    assert!(on_disk(&rig.anime()).is_empty());
    assert!(!c.events().contains(&TorrentEvent::FilesCompleted));
    let row = c.b.row(&hash).unwrap().unwrap();
    assert_eq!(
        row.error.as_deref(),
        Some("Not a video file: Show - 01.mkv")
    );
    c.close().await;

    // It does not start again by itself.
    let c = rig.client(seed_forever());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(lock(&c.b.shared.live).is_empty());
    assert_eq!(c.only().await.status, TorrentStatus::Other);
    // Nor does resuming it help.
    c.b.resume(vec![hash.clone()]).await.unwrap();
    c.until("refused again", |t| t.status == TorrentStatus::Other)
        .await;
    assert!(on_disk(&rig.anime()).is_empty());
    c.close().await;
}

/// #393: its start lies in two pieces, so only the check of the complete file can tell. The
/// other episode is done by then and stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_file_is_checked_before_anything_sees_it() {
    let rig = Rig::new().await;
    let batch = rig.seed_dir().join("Show Batch");
    std::fs::create_dir_all(&batch).unwrap();
    let start = 32 * 1024 - 100;
    std::fs::write(batch.join(episode(0)), bytes(start, 1)).unwrap();
    std::fs::write(batch.join(episode(1)), vec![b'x'; start]).unwrap();
    let torrent = seed(&rig.seeder, &batch, &batch).await;
    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("refused", |t| t.status == TorrentStatus::Other)
        .await;
    let left = on_disk(&rig.anime());
    assert!(!left.iter().any(|p| p.ends_with(episode(1))), "{left:?}");
    assert!(
        c.b.shared.db.builtin_torrents().unwrap()[0]
            .done_at
            .is_none()
    );
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_without_videos_is_refused() {
    let rig = Rig::new().await;
    let program = rig.seed_dir().join("Show - 01.mkv.exe");
    std::fs::write(&program, bytes(50_000, 1)).unwrap();
    let torrent = seed(&rig.seeder, &program, &rig.seed_dir()).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client(seed_forever());
    let no_video = Err(ClientError::Rejected("No video files.".into()));
    assert_eq!(c.b.add(file(&torrent, &rig.anime())).await, no_video);
    // A magnet only tells once its metadata is there.
    let magnet = AddRequest {
        magnet: Some(format!("magnet:?xt=urn:btih:{hash}&dn=Show")),
        torrent_file: None,
        ..file(&[], &rig.anime())
    };
    assert_eq!(c.b.add(magnet).await, Ok(AddOutcome::Added));
    c.until("refused", |t| t.status == TorrentStatus::Other)
        .await;
    assert!(on_disk(&rig.anime()).is_empty());
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cannot_be_added_or_loaded_is_reported() {
    let rig = Rig::new().await;
    let torrent = rig.single(100_000).await;
    let c = rig.client(seed_forever());
    let rejected = |r: ClientResult<AddOutcome>| matches!(r, Err(ClientError::Rejected(_)));
    assert!(rejected(c.b.add(file(b"<html>", &rig.anime())).await));
    let magnet = AddRequest {
        magnet: Some("magnet:?dn=x".into()),
        torrent_file: None,
        ..file(&[], &rig.anime())
    };
    assert!(rejected(c.b.add(magnet).await));
    let nowhere = AddRequest {
        destination: None,
        ..file(&torrent, &rig.anime())
    };
    assert!(rejected(c.b.add(nowhere).await));

    // An unmounted drive: an error, and no folder made in its place.
    let drive = rig.dir.path().join("drive");
    c.b.add(file(&torrent, &drive)).await.unwrap();
    c.until("failed", |t| t.status == TorrentStatus::Other)
        .await;
    assert!(!drive.exists());
    assert!(
        c.events()
            .iter()
            .any(|e| matches!(e, TorrentEvent::Notify(_)))
    );
    // Mounted again: adding or resuming it goes on.
    std::fs::create_dir(&drive).unwrap();
    assert_eq!(
        c.b.add(file(&torrent, &drive)).await,
        Ok(AddOutcome::AlreadyExists)
    );
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.close().await;
}

#[test]
fn rows_map_to_a_status() {
    let row = |paused, done: bool, error: bool| {
        status(&BuiltinTorrent {
            paused,
            done_at: done.then_some(1),
            error: error.then(|| "x".into()),
            ..Default::default()
        })
    };
    assert_eq!(row(false, false, false), TorrentStatus::Downloading);
    assert_eq!(row(false, true, false), TorrentStatus::Seeding);
    assert_eq!(row(true, false, false), TorrentStatus::Paused);
    assert_eq!(row(true, true, false), TorrentStatus::Stopped);
    assert_eq!(row(true, true, true), TorrentStatus::Stopped);
    assert_eq!(row(false, false, true), TorrentStatus::Other);
}

#[test]
fn seeding_stops_at_the_ratio_or_when_watched() {
    let s = |ratio, until_watched| BuiltinSettings {
        seed_ratio_percent: ratio,
        seed_until_watched: until_watched,
        ..Default::default()
    };
    assert!(!stop_seeding(&s(Some(100), false), 999, 1000, true));
    assert!(stop_seeding(&s(Some(100), false), 1000, 1000, false));
    assert!(stop_seeding(&s(Some(0), false), 0, 1000, false));
    assert!(!stop_seeding(&s(None, false), u64::MAX, 1, true));
    assert!(stop_seeding(&s(None, true), 0, 1000, true));
    assert!(!stop_seeding(&s(Some(150), true), 1499, 1000, false));
    assert!(stop_seeding(&s(Some(150), true), 1500, 1000, false));
}

#[test]
fn uploads_add_up_over_pauses() {
    let mut m = driver::UploadMeter::new(1000);
    assert_eq!(m.update(50), 1050);
    assert_eq!(m.update(80), 1080);
    // Paused and resumed: librqbit counts from 0 again.
    assert_eq!(m.update(0), 1080);
    assert_eq!(m.update(20), 1100);
}
