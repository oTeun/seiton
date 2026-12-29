//! `Builtin` against a seeder on this computer: no network.

mod proxy;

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

    /// Where a file goes, as text the same as in a row: a client has `/` on Windows too.
    fn path(&self, f: &ClientFile) -> PathBuf {
        self.anime().join(&f.path).components().collect()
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
        let port = self.seeder.listen_port().unwrap();
        let peers = if peers {
            vec![(std::net::Ipv4Addr::LOCALHOST, port).into()]
        } else {
            Vec::new()
        };
        self.start(settings, Some(peers), &ProxySettings::default())
    }

    fn start(
        &self,
        settings: BuiltinSettings,
        local_peers: Option<Vec<SocketAddr>>,
        proxy: &ProxySettings,
    ) -> Client {
        let (tx, events) = async_channel::unbounded();
        let b = Builtin::build(
            TorrentDb::open(self.store.clone()).unwrap(),
            Arc::new(SystemClock),
            tx,
            self.state_dir(),
            settings,
            local_peers,
        );
        b.set_proxy(proxy);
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
    assert_eq!(count(&|e| matches!(e, TorrentEvent::FilesCompleted(_))), 1);
    assert_eq!(count(&|e| *e == TorrentEvent::DownloadsChanged), 1);
    assert_eq!(count(&|e| matches!(e, TorrentEvent::Notify(_))), 1);
    assert!(count(&|e| matches!(e, TorrentEvent::Transfers(_))) > 0);
    c.close().await;
}

/// The Torrents page says why nothing moves, and stops saying so once the engine runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_that_cannot_start_says_why_until_it_does() {
    let rig = Rig::new().await;
    let torrent = rig.single(100_000).await;
    let taken = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let settings = BuiltinSettings {
        listen_port: port,
        ..seed_forever()
    };
    let c = rig.client(settings);
    assert_eq!(c.b.engine_error(), None, "nothing to do yet");
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    let told = |c: &Client| c.events().contains(&TorrentEvent::ClientWaitChanged);
    let changed = async |c: &Client| {
        for _ in 0..600 {
            if told(c) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("nothing changed: {:?}", c.b.engine_error());
    };
    changed(&c).await;
    assert_eq!(c.b.engine_error(), Some(format!("Port {port} is in use.")));
    // Another port in the settings: no wait for the next try.
    c.b.set_settings(seed_forever());
    changed(&c).await;
    assert_eq!(c.b.engine_error(), None);
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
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
    assert!(
        !c.events()
            .iter()
            .any(|e| matches!(e, TorrentEvent::FilesCompleted(_)))
    );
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
    let t = c
        .until("failed", |t| t.status == TorrentStatus::Other)
        .await;
    let not_found = format!("Folder not found: {}", drive.display());
    assert_eq!(t.error.as_deref(), Some(not_found.as_str()));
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
    let t = c
        .until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert_eq!(t.error, None);
    c.close().await;
}

/// Pausing a failed torrent keeps its error, and the next start leaves it alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_torrent_is_resumed_also_when_it_was_paused() {
    let rig = Rig::new().await;
    let torrent = rig.single(100_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let drive = rig.dir.path().join("drive");
    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &drive)).await.unwrap();
    c.until("failed", |t| t.error.is_some()).await;
    c.b.pause(vec![hash.clone()]).await.unwrap();
    c.close().await;

    std::fs::create_dir(&drive).unwrap();
    let c = rig.client(seed_forever());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let t = c.only().await;
    assert_eq!(t.status, TorrentStatus::Other);
    assert!(t.error.is_some());
    c.b.resume(vec![hash]).await.unwrap();
    let t = c.only().await;
    assert_ne!(t.status, TorrentStatus::Other);
    assert_eq!(t.error, None);
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.close().await;
}

/// A batch of episodes of `len` bytes each, with pieces so large that checking them takes a while.
fn big_pieces(episodes: usize, len: usize, piece: usize, hashes: &[u8]) -> Vec<u8> {
    let mut t = b"d4:infod5:filesl".to_vec();
    for i in 0..episodes {
        let name = episode(i);
        t.extend(format!("d6:lengthi{len}e4:pathl{}:{name}ee", name.len()).bytes());
    }
    t.extend(format!("e4:name10:Show Batch12:piece lengthi{piece}e").bytes());
    t.extend(format!("6:pieces{}:", hashes.len()).bytes());
    t.extend(hashes);
    t.extend(b"ee");
    t
}

/// The client's only torrent in the engine, the moment it is there.
async fn loaded(c: &Client) -> Arc<ManagedTorrent> {
    for _ in 0..10_000 {
        if let Some(h) = lock(&c.b.shared.live).values().next() {
            return h.clone();
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("not loaded: {:?}", c.b.shared.db.builtin_torrents());
}

/// Waits until the client's only torrent runs with another handle than `before`.
async fn loaded_again(c: &Client, before: &Arc<ManagedTorrent>) {
    c.until("loaded again", |_| {
        let live = lock(&c.b.shared.live);
        live.values()
            .any(|h| !Arc::ptr_eq(h, before) && h.live().is_some())
    })
    .await;
}

/// Whether the engine has the client's only torrent running.
fn runs(c: &Client) -> bool {
    lock(&c.b.shared.live).values().any(|h| h.live().is_some())
}

/// As when episodes are picked from a batch that is partly there: pause, deselect, resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_paused_while_its_files_are_checked_goes_on() {
    let rig = Rig::new().await;
    let (len, piece) = (512 << 20, 4 << 20);
    let folder = rig.anime().join("Show Batch");
    std::fs::create_dir_all(&folder).unwrap();
    for i in 0..2 {
        let f = std::fs::File::create(folder.join(episode(i))).unwrap();
        f.set_len(len as u64).unwrap();
    }
    // Nothing matches these.
    let torrent = big_pieces(2, len, piece, &vec![7; 2 * len / piece * 20]);
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    loaded(&c).await;
    c.b.pause(vec![hash.clone()]).await.unwrap();
    c.b.set_file_priority(hash.clone(), vec![1], 0)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!runs(&c));
    c.b.resume(vec![hash]).await.unwrap();
    c.until("running", |_| runs(&c)).await;
    c.until("without the second", |_| {
        let live = lock(&c.b.shared.live);
        live.values().all(|h| h.only_files() == Some(vec![0]))
    })
    .await;
    c.close().await;
}

/// The check of the resume data cannot be interrupted, so the pause has to come after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_during_the_check_after_a_restart_holds() {
    let rig = Rig::new().await;
    let (len, piece) = (128 << 20, 64 << 20);
    let mut data = bytes(19, 0);
    data.resize(len, 0);
    let folder = rig.anime().join("Show Batch");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(episode(0)), &data).unwrap();
    let hashes: Vec<u8> = data
        .chunks(piece)
        .flat_map(|p| sha1_smol::Sha1::from(p).digest().bytes())
        .collect();
    let torrent = big_pieces(1, len, piece, &hashes);
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.close().await;

    let c = rig.client_with_peers(seed_forever(), false);
    let handle = loaded(&c).await;
    c.b.pause(vec![hash.clone()]).await.unwrap();
    handle.wait_until_initialized().await.unwrap();
    c.until("stopped", |_| !runs(&c)).await;
    // The last word counts, however quick it comes.
    for _ in 0..5 {
        c.b.resume(vec![hash.clone()]).await.unwrap();
        c.b.pause(vec![hash.clone()]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    c.until("stopped again", |_| !runs(&c)).await;
    c.b.resume(vec![hash]).await.unwrap();
    c.until("running", |_| runs(&c)).await;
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
    assert_eq!(row(true, false, true), TorrentStatus::Other);
    assert_eq!(row(false, true, true), TorrentStatus::Other);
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

#[tokio::test]
async fn a_torrent_with_a_refused_file_list_can_be_removed() {
    let rig = Rig::new().await;
    let c = rig.client(seed_forever());
    let row = BuiltinTorrent {
        hash: "a".repeat(40),
        folder: rig.anime(),
        paused: true,
        ..Default::default()
    };
    let db = &c.b.shared.db;
    db.add_builtin_torrent(&row, Some(b"not a torrent"))
        .unwrap();
    assert!(c.b.files(row.hash.clone()).await.is_err());
    c.b.remove(vec![row.hash.clone()], true).await.unwrap();
    assert!(c.b.list().await.unwrap().is_empty());
    c.close().await;
}

/// Bytes fetched by the client's only torrent.
fn fetched(c: &Client) -> u64 {
    let live = lock(&c.b.shared.live);
    let stats = live.values().next().and_then(|h| h.stats().live);
    stats.map_or(0, |l| l.snapshot.fetched_bytes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speed_limit_holds_until_it_is_lifted() {
    let rig = Rig::new().await;
    let torrent = rig.single(24 << 20).await;
    let limited = BuiltinSettings {
        down_limit_kib: 512,
        ..no_seeding()
    };
    let c = rig.client(limited);
    let started = std::time::Instant::now();
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("downloading", |_| fetched(&c) > 0).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let bytes = fetched(&c);
    // One second's worth may come at once at the start.
    let most = (started.elapsed().as_secs_f64() + 1.0) * f64::from(512 * 1024);
    assert!(bytes as f64 <= most, "{bytes} bytes, {most} allowed");

    // The rest would take longer than `until` waits.
    c.b.set_settings(no_seeding());
    c.until("complete", |t| t.progress == 1.0).await;
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_lowest_speed_limit_still_downloads() {
    let rig = Rig::new().await;
    let torrent = rig.single(48 * 1024).await;
    let mut saved = crate::settings::TorrentSettings::default();
    saved.clients.builtin = BuiltinSettings {
        down_limit_kib: 1,
        ..no_seeding()
    };
    let c = rig.client(saved.validated().clients.builtin);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("complete", |t| t.progress == 1.0).await;
    c.close().await;
}

/// A batch of two of which the user has another version of the second one, which starts in the
/// middle of a piece.
struct Edited {
    rig: Rig,
    torrent: Vec<u8>,
    hash: String,
    /// Indices of the first and the second file.
    files: [u32; 2],
    paths: [PathBuf; 2],
    mine: Vec<u8>,
}

impl Edited {
    async fn new(len: usize) -> Edited {
        let rig = Rig::new().await;
        let torrent = rig.batch(&[400_001, 400_001]).await;
        let read = TorrentFiles::read(&torrent).unwrap();
        // In the order the folder was read.
        let files = read.client_files();
        let paths = [0, 1].map(|i| rig.path(&files[i]));
        let mine = bytes(len, 90);
        std::fs::create_dir_all(paths[1].parent().unwrap()).unwrap();
        std::fs::write(&paths[1], &mine).unwrap();
        Edited {
            hash: read.hash,
            files: [files[0].index, files[1].index],
            rig,
            torrent,
            paths,
            mine,
        }
    }

    async fn add_paused(&self, c: &Client) {
        let paused = AddRequest {
            paused: true,
            ..file(&self.torrent, &self.rig.anime())
        };
        c.b.add(paused).await.unwrap();
    }

    async fn want_second(&self, c: &Client, wanted: bool) {
        c.b.set_file_priority(self.hash.clone(), vec![self.files[1]], wanted.into())
            .await
            .unwrap();
    }

    async fn resume(&self, c: &Client) {
        c.b.resume(vec![self.hash.clone()]).await.unwrap();
    }

    fn is_untouched(&self) -> bool {
        std::fs::read(&self.paths[1]).unwrap() == self.mine
    }

    /// Whether a file is what the seeder has.
    fn is_downloaded(&self, i: usize) -> bool {
        let seeded = self.rig.seed_dir().join("Show Batch");
        let seeded = seeded.join(self.paths[i].file_name().unwrap());
        std::fs::read(&self.paths[i]).unwrap() == std::fs::read(seeded).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deselected_file_of_the_user_is_never_written_to() {
    let e = Edited::new(300_000).await;
    let c = e.rig.client(seed_forever());
    e.add_paused(&c).await;
    e.want_second(&c, false).await;
    e.resume(&c).await;
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(e.is_downloaded(0) && e.is_untouched());
    assert!(c.b.unfinished_files().is_empty());
    c.close().await;

    // The same selection goes on with the resume data and needs no peer.
    let c = e.rig.client_with_peers(seed_forever(), false);
    let complete = |c: &Client| {
        let live = lock(&c.b.shared.live);
        live.values().any(|h| h.stats().finished)
    };
    c.until("complete", |_| complete(&c)).await;
    assert!(e.is_untouched());
    let files = TorrentFiles::read(&e.torrent).unwrap();
    c.b.check_again_if_moved(&e.hash, &files, &e.files[1..])
        .unwrap();
    assert!(c.b.resume_data(&e.hash).exists());

    // Asked for after all, it is replaced. The first stays complete, although the piece they
    // share has to come again.
    let before = loaded(&c).await;
    e.want_second(&c, true).await;
    loaded_again(&c, &before).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(c.b.unfinished_files(), [e.paths[1].to_string_lossy()]);
    assert!(!c.b.parts_dir(&e.hash).join(e.files[1].to_string()).exists());
    c.close().await;
    let c = e.rig.client(seed_forever());
    c.until("both", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(e.is_downloaded(0) && e.is_downloaded(1));

    // Deselected again it stays what it is, and so does the first.
    let before = loaded(&c).await;
    e.want_second(&c, false).await;
    loaded_again(&c, &before).await;
    c.until("complete", |_| complete(&c)).await;
    assert!(c.b.unfinished_files().is_empty());
    assert!(e.is_downloaded(0) && e.is_downloaded(1));
    c.b.remove(vec![e.hash.clone()], true).await.unwrap();
    c.b.removal_done(&e.hash).await.unwrap();
    assert!(!e.paths[0].exists() && e.is_downloaded(1));
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_of_the_user_deselected_while_loaded_is_left_alone() {
    // As long as the torrent's, which the engine sees to at the start.
    let e = Edited::new(400_001).await;
    let c = e.rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&e.torrent, &e.rig.anime())).await.unwrap();
    c.until("running", |_| runs(&c)).await;
    let before = loaded(&c).await;
    e.want_second(&c, false).await;
    loaded_again(&c, &before).await;
    c.close().await;

    let c = e.rig.client(seed_forever());
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(e.is_downloaded(0) && e.is_untouched());
    c.close().await;
}

/// The engine's resume data says what it has, not where: it must not count for the other place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selection_changed_while_the_engine_is_off_counts() {
    let e = Edited::new(400_001).await;
    let c = e.rig.client(seed_forever());
    e.add_paused(&c).await;
    e.want_second(&c, false).await;
    e.resume(&c).await;
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.b.pause(vec![e.hash.clone()]).await.unwrap();
    c.close().await;

    let c = e.rig.client(seed_forever());
    e.want_second(&c, true).await;
    e.resume(&c).await;
    c.until("both", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(e.is_downloaded(0) && e.is_downloaded(1));
    c.close().await;
}

/// Three episodes of a batch, later the other three.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_is_downloaded_in_two_goes() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[100_001; 6]).await;
    let files = TorrentFiles::read(&torrent).unwrap();
    let hash = files.hash.clone();
    let indices = |episodes: std::ops::Range<usize>| -> Vec<u32> {
        let names: Vec<String> = episodes.map(episode).collect();
        let files = files.client_files().into_iter();
        let chosen = files.filter(|f| names.iter().any(|n| f.path.ends_with(n)));
        chosen.map(|f| f.index).collect()
    };
    let folder = rig.anime().join("Show Batch");
    let complete = |n: usize| {
        let data = std::fs::read(folder.join(episode(n))).unwrap();
        data == bytes(100_001, n as u8 + 1)
    };
    let choose = AddRequest {
        choose_files: true,
        ..file(&torrent, &rig.anime())
    };
    // Once while it still seeds, once after it stopped.
    for (settings, end) in [
        (seed_forever(), TorrentStatus::Seeding),
        (no_seeding(), TorrentStatus::Stopped),
    ] {
        let c = rig.client(settings);
        assert_eq!(c.b.add(choose.clone()).await, Ok(AddOutcome::Added));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(lock(&c.b.shared.live).is_empty() && !folder.exists());
        c.b.choose(&hash, &indices(0..3), None).unwrap();
        let t = c.until("the first three", |t| t.status == end).await;
        assert_eq!(t.size, 300_003);
        assert!((0..3).all(complete));

        assert_eq!(c.b.add(choose.clone()).await, Ok(AddOutcome::AlreadyExists));
        c.b.choose(&hash, &indices(3..6), None).unwrap();
        let t = c.only().await;
        assert!(t.progress < 1.0 && t.status == TorrentStatus::Downloading);
        let t = c.until("all six", |t| t.status == end).await;
        assert_eq!(t.size, 600_006);
        assert!((0..6).all(complete));
        assert!(c.b.unfinished_files().is_empty());
        c.b.remove(vec![hash.clone()], true).await.unwrap();
        c.b.removal_done(&hash).await.unwrap();
        c.close().await;
    }
}

/// What a magnet's metadata does to a torrent of which the files are still to be chosen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_downloads_nothing_before_the_choice() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[100_001; 2]).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client(seed_forever());
    let magnet = |choose_files| AddRequest {
        magnet: Some(format!("magnet:?xt=urn:btih:{hash}&dn=Show")),
        torrent_file: None,
        choose_files,
        ..file(&[], &rig.anime())
    };
    c.b.add(magnet(true)).await.unwrap();
    c.until("known", |t| t.name == "Show Batch").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(on_disk(&rig.anime()).is_empty());
    // Asked for as a whole meanwhile.
    c.b.add(magnet(false)).await.unwrap();
    let t = c.until("complete", |t| t.progress == 1.0).await;
    assert_eq!(t.size, 200_002);
    c.close().await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_disk_is_named() {
    let rig = Rig::new().await;
    let torrent = rig.single(300_000).await;
    std::os::unix::fs::symlink("/dev/full", rig.anime().join(episode(0))).unwrap();
    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    let t = c.until("stopped", |t| t.error.is_some()).await;
    assert_eq!(t.error.as_deref(), Some("The disk is full."));
    c.close().await;
}

/// Before the drive is full: then nothing else can save its files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_leaves_room_on_the_disk() {
    let rig = Rig::new().await;
    let torrent = rig.single(300_000).await;
    let c = rig.client(seed_forever());
    c.b.set_free_space(|_| Some(KEEP_FREE - 1));
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    let t = c.until("stopped", |t| t.error.is_some()).await;
    assert_eq!(t.error.as_deref(), Some("The disk is full."));
    assert_eq!(t.progress, 0.0);
    c.close().await;
}

/// Without a queue row: it can be cleared, or a download from Find torrents has no episode there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeding_stops_once_the_last_wanted_episode_is_watched() {
    use seiton_core::{Anime, ListEntry, MediaFormat};
    let rig = Rig::new().await;
    let id = MediaId(1);
    let anime = Anime {
        id,
        episodes: Some(12),
        format: Some(MediaFormat::Tv),
        ..Default::default()
    };
    rig.store.upsert_anime(&anime, 0).unwrap();
    let torrent = rig.batch(&[100_001; 4]).await;
    let files = TorrentFiles::read(&torrent).unwrap();
    let indices = |episodes: &[usize]| -> Vec<u32> {
        let files = files.client_files().into_iter();
        let chosen = files.filter(|f| episodes.iter().any(|n| f.path.ends_with(&episode(n - 1))));
        chosen.map(|f| f.index).collect()
    };
    let c = rig.client(BuiltinSettings {
        seed_until_watched: true,
        ..seed_forever()
    });
    let watch = |progress| {
        let mut entry = ListEntry::new(id);
        entry.progress = progress;
        rig.store.replace_list_from_server(&[entry]).unwrap();
        c.b.shared.wake.notify_one();
    };
    let still_seeds = async || {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(c.only().await.status, TorrentStatus::Seeding);
    };
    let choose = AddRequest {
        choose_files: true,
        media_id: Some(id),
        ..file(&torrent, &rig.anime())
    };
    c.b.add(choose.clone()).await.unwrap();
    c.b.choose(&files.hash, &indices(&[1, 2]), Some(id))
        .unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    still_seeds().await;
    watch(1);
    still_seeds().await;
    watch(2);
    c.until("stopped", |t| t.status == TorrentStatus::Stopped)
        .await;

    // Another episode of it.
    c.b.add(choose).await.unwrap();
    c.b.choose(&files.hash, &indices(&[4]), Some(id)).unwrap();
    c.until("seeding again", |t| t.status == TorrentStatus::Seeding)
        .await;
    watch(3);
    still_seeds().await;
    watch(4);
    c.until("stopped again", |t| t.status == TorrentStatus::Stopped)
        .await;
    c.close().await;
}

/// Deleted while it still seeds: the engine has the file open and believes it is complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_deleted_while_it_seeds_can_be_downloaded_again() {
    let rig = Rig::new().await;
    let torrent = rig.single(300_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let other = rig.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    // The second time while it is paused, the third time to another folder.
    let mut before = rig.anime();
    for (paused, folder) in [(false, rig.anime()), (true, rig.anime()), (false, other)] {
        if paused {
            c.b.pause(vec![hash.clone()]).await.unwrap();
        }
        std::fs::remove_file(before.join(episode(0))).unwrap();
        let again = c.b.add(file(&torrent, &folder)).await;
        assert_eq!(again, Ok(AddOutcome::Added));
        let t = c
            .until("ended", |t| t.status != TorrentStatus::Downloading)
            .await;
        assert_eq!((t.status, t.error), (TorrentStatus::Seeding, None));
        let data = std::fs::read(folder.join(episode(0))).unwrap();
        assert!(data == bytes(300_000, 7));
        before = folder;
    }
    assert!(!rig.anime().join(episode(0)).exists());
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_deleted_while_it_downloads_starts_over() {
    let rig = Rig::new().await;
    let torrent = rig.single(100_000).await;
    let path = rig.anime().join(episode(0));
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("running", |_| runs(&c)).await;
    std::fs::remove_file(&path).unwrap();
    let again = c.b.add(file(&torrent, &rig.anime())).await;
    assert_eq!(again, Ok(AddOutcome::AlreadyExists));
    c.until("there again", |_| path.exists()).await;
    c.close().await;
}

/// Episodes of a batch deleted while it seeds. The others stay as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_episode_can_be_chosen_again() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[100_001; 3]).await;
    let files = TorrentFiles::read(&torrent).unwrap();
    let [first, second, third] = [0, 1, 2].map(|i| files.client_files()[i].clone());
    let path = |f: &ClientFile| rig.path(f);
    let is_downloaded = |f: &ClientFile| {
        std::fs::read(path(f)).ok() == std::fs::read(rig.seed_dir().join(&f.path)).ok()
    };
    let choose = AddRequest {
        choose_files: true,
        ..file(&torrent, &rig.anime())
    };
    let c = rig.client(seed_forever());
    c.b.add(choose.clone()).await.unwrap();
    c.b.choose(&files.hash, &[first.index, second.index], None)
        .unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    assert!(!path(&third).exists());
    std::fs::remove_file(path(&first)).unwrap();
    for f in [&first, &third] {
        assert_eq!(c.b.add(choose.clone()).await, Ok(AddOutcome::AlreadyExists));
        c.b.choose(&files.hash, &[f.index], None).unwrap();
        let t = c
            .until("ended", |t| t.status != TorrentStatus::Downloading)
            .await;
        assert_eq!((t.status, t.error), (TorrentStatus::Seeding, None));
        assert!(is_downloaded(f) && is_downloaded(&second));
    }
    assert!(is_downloaded(&first));
    c.close().await;
}

/// A batch of episodes that do not end with a piece, to choose from.
struct Choice {
    rig: Rig,
    torrent: Vec<u8>,
    hash: String,
    files: Vec<ClientFile>,
}

impl Choice {
    async fn new(episodes: usize) -> Choice {
        let rig = Rig::new().await;
        let torrent = rig.batch(&vec![100_001; episodes]).await;
        let read = TorrentFiles::read(&torrent).unwrap();
        Choice {
            hash: read.hash.clone(),
            files: read.client_files(),
            rig,
            torrent,
        }
    }

    /// Add the torrent and choose the first file.
    async fn first(&self, c: &Client, end: TorrentStatus) {
        let choose = AddRequest {
            choose_files: true,
            ..file(&self.torrent, &self.rig.anime())
        };
        c.b.add(choose).await.unwrap();
        self.choose(c, 0);
        c.until("the first", |t| t.status == end).await;
        assert_eq!(on_disk(&self.rig.anime()), [self.path(0)]);
    }

    fn choose(&self, c: &Client, i: usize) {
        c.b.choose(&self.hash, &[self.files[i].index], None)
            .unwrap();
    }

    async fn add_all(&self, c: &Client) -> AddOutcome {
        let all = file(&self.torrent, &self.rig.anime());
        c.b.add(all).await.unwrap()
    }

    async fn remove(&self, c: &Client, delete_files: bool) {
        c.b.remove(vec![self.hash.clone()], delete_files)
            .await
            .unwrap();
        c.b.removal_done(&self.hash).await.unwrap();
    }

    fn path(&self, i: usize) -> PathBuf {
        self.rig.path(&self.files[i])
    }

    fn text(&self, i: usize) -> String {
        self.path(i).to_string_lossy().into_owned()
    }

    fn is_downloaded(&self, i: usize) -> bool {
        let seeded = std::fs::read(self.rig.seed_dir().join(&self.files[i].path)).unwrap();
        std::fs::read(self.path(i)).is_ok_and(|data| data == seeded)
    }
}

/// Own versions of a downloaded episode and of one that was never chosen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_user_puts_next_to_a_chosen_episode_stays() {
    // Put there while it seeds, and after it stopped.
    for (settings, end) in [
        (seed_forever(), TorrentStatus::Seeding),
        (no_seeding(), TorrentStatus::Stopped),
    ] {
        let e = Choice::new(4).await;
        let c = e.rig.client(settings);
        e.first(&c, end).await;
        let mine = [(0, bytes(90_000, 90)), (2, bytes(100_001, 91))];
        let is_mine = |(i, data): &(usize, Vec<u8>)| std::fs::read(e.path(*i)).unwrap() == *data;
        let untouched = || mine.iter().all(is_mine);
        for (i, data) in &mine {
            // Another file, not other contents: the engine may have it open.
            let _ = std::fs::remove_file(e.path(*i));
            std::fs::write(e.path(*i), data).unwrap();
        }
        for i in [1, 3] {
            e.choose(&c, i);
            c.until("ended", |t| t.status == end).await;
            assert!(e.is_downloaded(i) && untouched());
        }
        assert!(c.b.unfinished_files().is_empty());
        // Seeding again and stopping.
        c.b.set_settings(seed_forever());
        c.b.resume(vec![e.hash.clone()]).await.unwrap();
        c.until("running", |_| runs(&c)).await;
        c.b.set_settings(no_seeding());
        c.until("stopped", |t| t.status == TorrentStatus::Stopped)
            .await;
        assert!(untouched());
        e.remove(&c, true).await;
        assert!(untouched());
        assert_eq!(on_disk(&e.rig.anime()).len(), 2);
        c.close().await;
    }
}

/// Without a peer the pieces shared with a new episode never come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_episode_stays_complete_next_to_new_ones() {
    let e = Choice::new(4).await;
    let c = e.rig.client(seed_forever());
    e.first(&c, TorrentStatus::Seeding).await;
    c.close().await;

    let c = e.rig.client_with_peers(seed_forever(), false);
    // While it seeds, downloads and is paused.
    for new in 1..4 {
        if new == 3 {
            c.b.pause(vec![e.hash.clone()]).await.unwrap();
        }
        e.choose(&c, new);
        c.until("made", |_| e.path(new).exists() && runs(&c)).await;
        let t = c.only().await;
        assert_eq!(t.status, TorrentStatus::Downloading);
        let mut unfinished = c.b.unfinished_files();
        unfinished.sort();
        let mut chosen: Vec<_> = (1..=new).map(|i| e.text(i)).collect();
        chosen.sort();
        assert_eq!(unfinished, chosen);
    }
    c.close().await;

    let c = e.rig.client(seed_forever());
    c.until("all", |t| t.status == TorrentStatus::Seeding).await;
    assert!((0..4).all(|i| e.is_downloaded(i)));
    assert!(on_disk(&c.b.parts_dir(&e.hash)).is_empty());
    c.close().await;
}

/// Nothing broken stays behind, also what an earlier row of the torrent already listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_added_again_and_removed_leaves_no_broken_episode() {
    let e = Choice::new(3).await;
    let c = e.rig.client(seed_forever());
    e.first(&c, TorrentStatus::Seeding).await;
    c.close().await;

    let c = e.rig.client_with_peers(seed_forever(), false);
    std::fs::remove_file(e.path(0)).unwrap();
    std::fs::write(e.path(1), bytes(100_001, 0)).unwrap();
    std::fs::write(e.path(2), b"mine").unwrap();
    c.b.edit(&e.hash, |t| t.unfinished = vec![e.text(1)])
        .unwrap();
    assert_eq!(e.add_all(&c).await, AddOutcome::Added);
    c.until("made", |_| e.path(0).exists()).await;
    assert_eq!(c.b.unfinished_files().len(), 3);
    e.remove(&c, false).await;
    assert_eq!(on_disk(&e.rig.anime()), [e.path(2)]);
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adding_all_of_it_brings_a_deleted_episode_back_while_others_download() {
    let e = Choice::new(3).await;
    let c = e.rig.client(seed_forever());
    e.first(&c, TorrentStatus::Seeding).await;
    c.close().await;

    let c = e.rig.client_with_peers(seed_forever(), false);
    e.choose(&c, 1);
    c.until("made", |_| e.path(1).exists()).await;
    std::fs::remove_file(e.path(0)).unwrap();
    assert_eq!(e.add_all(&c).await, AddOutcome::AlreadyExists);
    assert!(c.b.unfinished_files().contains(&e.text(0)));
    c.close().await;

    let c = e.rig.client(seed_forever());
    c.until("all", |t| t.status == TorrentStatus::Seeding).await;
    assert!((0..3).all(|i| e.is_downloaded(i)));
    c.close().await;
}

/// It arrives whole with the episode before it, where nobody opens it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_is_no_video_is_refused_once_it_is_chosen() {
    let rig = Rig::new().await;
    let folder = rig.seed_dir().join("Show Batch");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("fake.mkv"), b"MZ small enough for one piece").unwrap();
    let torrent = rig.batch(&[100_001]).await;
    let read = TorrentFiles::read(&torrent).unwrap();
    let is_fake = |f: &ClientFile| f.path.ends_with("fake.mkv");
    let (fake, real): (Vec<_>, Vec<_>) = read.client_files().into_iter().partition(is_fake);
    let c = rig.client(seed_forever());
    let choose = AddRequest {
        choose_files: true,
        ..file(&torrent, &rig.anime())
    };
    c.b.add(choose).await.unwrap();
    c.b.choose(&read.hash, &[real[0].index], None).unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.b.choose(&read.hash, &[fake[0].index], None).unwrap();
    let t = c.until("refused", |t| t.error.is_some()).await;
    assert_eq!(t.error.as_deref(), Some("Not a video file: fake.mkv"));
    assert_eq!(on_disk(&rig.anime()), [rig.path(&real[0])]);
    c.close().await;
}

/// The disk is read before the row is written, and what happened in between counts.
#[tokio::test]
async fn a_change_of_the_files_does_not_undo_another_one() {
    let e = Choice::new(2).await;
    let c = e.rig.client(seed_forever());
    let paused = AddRequest {
        paused: true,
        ..file(&e.torrent, &e.rig.anime())
    };
    c.b.add(paused).await.unwrap();
    let looks = std::cell::Cell::new(0);
    c.b.change(&e.hash, |files, t| {
        looks.set(looks.get() + 1);
        if looks.get() == 1 {
            c.b.edit(&e.hash, |t| t.uploaded = 5).unwrap();
        }
        files.select(t, vec![e.files[1].index]);
    })
    .unwrap();
    let row = c.b.row(&e.hash).unwrap().unwrap();
    assert_eq!((looks.get(), row.uploaded, row.size), (2, 5, 100_001));
    c.close().await;
}

/// The engine believes its resume data without reading everything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_data_does_not_count_for_a_file_that_is_gone() {
    let rig = Rig::new().await;
    let torrent = rig.batch(&[100_001; 2]).await;
    let files = TorrentFiles::read(&torrent).unwrap();
    let hash = files.hash.clone();
    let [first, second] = [0, 1].map(|i| files.client_files()[i].clone());
    let path = rig.path(&first);
    let seeded = std::fs::read(rig.seed_dir().join(&first.path)).unwrap();
    let c = rig.client(seed_forever());
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("seeding", |t| t.status == TorrentStatus::Seeding)
        .await;
    c.b.pause(vec![hash.clone()]).await.unwrap();
    c.close().await;

    let text = path.to_string_lossy().into_owned();
    for case in ["row", "deleted", "another version", "deselected"] {
        let c = rig.client(seed_forever());
        assert!(c.b.resume_data(&hash).exists(), "{case}");
        assert!(lock(&c.b.shared.live).is_empty(), "{case}");
        std::fs::remove_file(&path).unwrap();
        match case {
            // Only the row says so, as after a crash: the engine notices the missing file.
            "row" => {
                let edit = |t: &mut BuiltinTorrent| {
                    (t.unfinished, t.done_at, t.paused) = (vec![text.clone()], None, false);
                };
                c.b.edit(&hash, edit).unwrap();
            }
            "deleted" => c.b.choose(&hash, &[first.index], None).unwrap(),
            "another version" => {
                std::fs::write(&path, bytes(110_000, 50)).unwrap();
                c.b.choose(&hash, &[first.index], None).unwrap();
            }
            _ => {
                std::fs::write(&path, bytes(110_000, 50)).unwrap();
                for wanted in [0, 1] {
                    c.b.set_file_priority(hash.clone(), vec![first.index], wanted)
                        .await
                        .unwrap();
                }
                c.b.resume(vec![hash.clone()]).await.unwrap();
            }
        }
        let t = c
            .until("ended", |t| t.status != TorrentStatus::Downloading)
            .await;
        assert_eq!(
            (t.status, t.error),
            (TorrentStatus::Seeding, None),
            "{case}"
        );
        assert!(std::fs::read(&path).unwrap() == seeded, "{case}");
        assert!(rig.path(&second).exists(), "{case}");
        c.b.pause(vec![hash.clone()]).await.unwrap();
        c.close().await;
    }
}

/// The library must not find a broken episode that no row knows about.
#[tokio::test]
async fn quitting_right_after_a_removal_finishes_it() {
    let rig = Rig::new().await;
    let torrent = rig.single(100_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("running", |_| runs(&c)).await;
    assert_eq!(on_disk(&rig.anime()).len(), 1);
    // Nothing else runs on this thread before `close`.
    c.b.remove_torrent(&hash, false).unwrap();
    c.close().await;
    assert!(on_disk(&rig.anime()).is_empty());
}

/// The driver can look in the middle of a removal: the database may be busy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_removal_does_not_start_the_torrent_again() {
    let mut rig = Rig::new().await;
    // Unlike in memory, this one is read while it is written to.
    rig.store = Store::open(rig.dir.path().join("seiton.sqlite")).unwrap();
    let torrent = rig.single(100_000).await;
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let c = rig.client_with_peers(seed_forever(), false);
    c.b.add(file(&torrent, &rig.anime())).await.unwrap();
    c.until("running", |_| runs(&c)).await;
    c.close().await;

    let c = rig.client_with_peers(seed_forever(), false);
    let (store, (busy, is_busy)) = (rig.store.clone(), std::sync::mpsc::channel());
    let writer = std::thread::spawn(move || {
        let written = store.write(|_| {
            busy.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        });
        written.unwrap();
    });
    is_busy.recv().unwrap();
    let (b, removed) = (c.b.clone(), hash.clone());
    let remove = tokio::task::spawn_blocking(move || b.remove_torrent(&removed, false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.b.shared.wake.notify_one();
    remove.await.unwrap().unwrap();
    writer.join().unwrap();
    c.b.removal_done(&hash).await.unwrap();
    c.close().await;
    assert!(on_disk(&rig.anime()).is_empty());
}

/// A client whose task does not run.
fn idle(dir: &Path) -> Builtin {
    let db = TorrentDb::open(Store::open_in_memory().unwrap()).unwrap();
    let (tx, _) = async_channel::unbounded();
    let clock = Arc::new(SystemClock);
    Builtin::new(db, clock, tx, dir.join("engine"), seed_forever())
}

/// The scan must not take a broken file for an episode while it is being deleted.
#[tokio::test]
async fn unfinished_files_of_a_removed_torrent_count_until_they_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let b = idle(dir.path());
    let row = BuiltinTorrent {
        hash: "a".repeat(40),
        unfinished: vec!["1.mkv".into()],
        ..Default::default()
    };
    b.shared.db.add_builtin_torrent(&row, None).unwrap();
    b.remove(vec![row.hash], false).await.unwrap();
    assert!(b.torrents().unwrap().is_empty());
    assert_eq!(b.unfinished_files(), ["1.mkv"]);
    lock(&b.shared.removals).clear();
    assert!(b.unfinished_files().is_empty());
}

/// The row is found by the hash the engine uses, however the magnet spells it.
#[tokio::test]
async fn a_magnet_is_known_by_the_hash_of_the_engine() {
    let (hash, other) = ("0".repeat(39) + "a", "f".repeat(40));
    let base32 = "A".repeat(31) + "K";
    let two = format!("xt=urn:btih:{other}&xt=urn:btih:{hash}");
    for (magnet, known) in [
        (format!("magnet:?xt=urn:btih:{}", hash.to_uppercase()), true),
        (format!("magnet:?xt=urn:btih:{base32}"), true),
        (format!("magnet:?xt=urn%3Abtih%3A{hash}"), true),
        (format!("magnet:?{two}"), true),
        (format!("magnet:?dn={two}"), true),
        // Not worth reading the same way: refused.
        (format!("magnet:?{two}&x%74=urn:btih:{other}"), false),
        (format!("magnet:?xt=urn:btmh:1220{}", "a".repeat(64)), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let b = idle(dir.path());
        let req = AddRequest {
            magnet: Some(magnet.clone()),
            torrent_file: None,
            ..file(&[], dir.path())
        };
        let added = b.add(req).await;
        let rows: Vec<String> = b.torrents().unwrap().into_iter().map(|t| t.hash).collect();
        if known {
            assert_eq!(added, Ok(AddOutcome::Added), "{magnet}");
            assert_eq!(rows, [hash.as_str()], "{magnet}");
        } else {
            assert!(matches!(added, Err(ClientError::Rejected(_))), "{magnet}");
            assert!(rows.is_empty());
        }
    }
}

/// #415: half of an episode that may be watched next. The list says what it is; nothing takes it
/// for a download before it is asked for.
mod preload {
    use super::*;
    use crate::search::{ProviderTorrent, TorrentPreview};

    const SHOW: MediaId = seiton_core::AnimeId(1);

    fn next(episode: u32) -> Preload {
        Preload {
            episode,
            release: TorrentPreview {
                torrent: ProviderTorrent::default(),
                episode: Some(episode),
                range: Some((episode, episode)),
                episodes: Vec::new(),
            },
        }
    }

    fn request(torrent: &[u8], folder: &Path) -> AddRequest {
        AddRequest {
            media_id: Some(SHOW),
            ..file(torrent, folder)
        }
    }

    async fn until(c: &Client, what: &str, done: impl Fn(Option<BuiltinTorrent>) -> bool) {
        for _ in 0..400 {
            if done(c.b.preloaded(SHOW, 1)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not {what}: {:?}", c.b.shared.db.builtin_torrents());
    }

    fn is_news(e: &TorrentEvent) -> bool {
        matches!(e, TorrentEvent::FilesCompleted(_) | TorrentEvent::Notify(_))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stops_at_half_and_becomes_a_download_when_asked_for() {
        let rig = Rig::new().await;
        let size = 8_000_000;
        let torrent = rig.single(size).await;
        let hash = TorrentFiles::read(&torrent).unwrap().hash;
        let slow = BuiltinSettings {
            down_limit_kib: 1000,
            ..seed_forever()
        };
        let c = rig.client(slow);
        let add = request(&torrent, &rig.anime());
        c.b.preload(add.clone(), next(1)).await.unwrap();
        until(&c, "at half", |t| t.is_some_and(|t| t.paused)).await;

        let t = c.b.preloaded(SHOW, 1).unwrap();
        assert!(t.half_done() && t.have < t.size, "{} of {size}", t.have);
        // It does not go on by itself, also not when the player lets it.
        c.b.pause_preload(SHOW, 1, false);
        assert!(c.b.preloaded(SHOW, 1).unwrap().paused);
        let [shown] = &c.b.list().await.unwrap()[..] else {
            panic!("it is in the list");
        };
        let of = PreloadOf {
            media_id: SHOW,
            episode: 1,
        };
        assert_eq!(shown.preload, Some(of));
        assert!(!c.b.exists(hash.clone()).await.unwrap());
        assert!(c.b.find_downloading_file(SHOW, 1, |_| None).is_none());
        assert_eq!(c.b.unfinished_files().len(), 1, "the library skips it");
        assert!(!c.events().iter().any(is_news));

        // One that waited before its half goes on.
        c.b.edit(&hash, |t| t.have = 1).unwrap();
        c.b.pause_preload(SHOW, 1, false);
        assert!(!c.b.preloaded(SHOW, 1).unwrap().paused);

        assert_eq!(c.b.preload_of(&hash), Some((SHOW, 1)));
        c.b.set_settings(seed_forever());
        assert_eq!(c.b.add(add).await, Ok(AddOutcome::Added));
        assert!(c.b.preloaded(SHOW, 1).is_none());
        // Paused while it is watched: it goes on when the player has nothing left.
        c.b.edit(&hash, |t| t.paused = true).unwrap();
        c.b.resume_stream(&hash);
        assert!(c.b.find_downloading_file(SHOW, 1, |_| None).is_some());
        c.until("seeding", |t| t.status == TorrentStatus::Seeding)
            .await;
        let got = std::fs::read(rig.anime().join(episode(0))).unwrap();
        assert_eq!(got, bytes(size, 7));
        assert!(c.events().iter().any(is_news));
        c.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn goes_after_a_day_also_when_it_is_whole() {
        let rig = Rig::new().await;
        // Complete before the first look at it.
        let torrent = rig.single(100_000).await;
        let hash = TorrentFiles::read(&torrent).unwrap().hash;
        let c = rig.client(seed_forever());
        let add = request(&torrent, &rig.anime());
        c.b.preload(add, next(1)).await.unwrap();
        until(&c, "paused", |t| t.is_some_and(|t| t.paused)).await;
        assert_eq!(c.b.unfinished_files().len(), 1);
        assert_eq!(on_disk(&rig.anime()).len(), 1);

        let age = |secs: i64| {
            let at = SystemClock.now() - secs;
            c.b.edit(&hash, |t| t.added_at = at).unwrap();
        };
        age(PRELOAD_KEEP_SECS - 60);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(c.b.preloaded(SHOW, 1).is_some());
        age(PRELOAD_KEEP_SECS);
        until(&c, "gone", |t| t.is_none()).await;
        c.b.removal_done(&hash).await.unwrap();
        assert_eq!(on_disk(&rig.anime()), Vec::<PathBuf>::new());
        assert!(!c.events().iter().any(is_news));
        c.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn never_touches_a_download() {
        let rig = Rig::new().await;
        let torrent = rig.single(100_000).await;
        let c = rig.client(seed_forever());
        let add = request(&torrent, &rig.anime());
        c.b.add(add.clone()).await.unwrap();
        c.b.preload(add, next(1)).await.unwrap();
        assert!(c.b.preloaded(SHOW, 1).is_none());
        c.only().await;
        c.close().await;
    }
}
