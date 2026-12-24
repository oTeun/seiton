//! The built-in BitTorrent engine (#361): librqbit's `Session`, running inside Seiton.
//!
//! Only the engine's start, stop and options so far; nothing in the app starts it yet. The
//! `ClientBackend` on top of it is the next step of #361.

use crate::clients::{ClientError, ClientResult};
use librqbit::dht::DhtPersistenceConfig;
use librqbit::{
    ConnectionOptions, DhtSessionConfig, ListenerMode, ListenerOptions, Session, SessionOptions,
    SessionPersistenceConfig,
};
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::sync::Arc;

/// How to run the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// Holds engine state only (torrent list, resume data, DHT table). Deleting it costs a
    /// re-check of the files, never a download.
    pub state_dir: PathBuf,
    /// 0 = any free port.
    pub listen_port: u16,
    pub upnp: bool,
    /// Per torrent.
    pub max_peers: usize,
}

/// A running engine. Call [`Engine::stop`] before the process ends, so resume data is written.
pub struct Engine {
    session: Arc<Session>,
}

impl Engine {
    /// Must run on the tokio runtime that will drive the transfers.
    pub async fn start(config: &EngineConfig) -> ClientResult<Engine> {
        Self::open(config, session_options(config)).await
    }

    async fn open(config: &EngineConfig, options: SessionOptions) -> ClientResult<Engine> {
        let session = Session::new_with_opts(config.state_dir.clone(), options)
            .await
            .map_err(|e| ClientError::Other(format!("{e:#}")))?;
        Ok(Engine { session })
    }

    /// "Built-in (librqbit x.y.z)".
    pub fn version() -> String {
        format!("Built-in (librqbit {})", librqbit::version())
    }

    /// The port peers can connect to.
    pub fn listen_port(&self) -> Option<u16> {
        self.session.listen_addr().map(|a| a.port())
    }

    /// Pauses every torrent and ends the engine's tasks. librqbit always waits one second here.
    pub async fn stop(self) {
        self.session.stop().await;
    }
}

fn session_options(config: &EngineConfig) -> SessionOptions {
    SessionOptions {
        // librqbit's default puts the DHT table in its own folder under the user's cache.
        dht: Some(DhtSessionConfig {
            persistence: Some(DhtPersistenceConfig {
                config_filename: Some(config.state_dir.join("dht.json")),
                ..Default::default()
            }),
            ..Default::default()
        }),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json {
            folder: Some(config.state_dir.clone()),
        }),
        listen: Some(ListenerOptions {
            // uTP is still experimental in librqbit 9.1.
            mode: ListenerMode::TcpOnly,
            listen_addr: (Ipv6Addr::UNSPECIFIED, config.listen_port).into(),
            enable_upnp_port_forwarding: config.upnp,
            ..Default::default()
        }),
        connect: Some(ConnectionOptions::default()),
        // Disk reads and hash checks at the same time. librqbit assumes 8; the app has 2 workers.
        runtime_worker_threads: Some(tokio::runtime::Handle::current().metrics().num_workers()),
        peer_limit: Some(config.max_peers),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use librqbit::{AddTorrent, AddTorrentOptions, CreateTorrentOptions, create_torrent};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::path::Path;
    use std::time::Duration;

    fn config(state_dir: &Path) -> EngineConfig {
        EngineConfig {
            state_dir: state_dir.to_path_buf(),
            listen_port: 0,
            upnp: false,
            max_peers: 100,
        }
    }

    /// An engine that only talks to this computer: no DHT, trackers or LAN discovery.
    async fn local_engine(state_dir: &Path) -> Engine {
        let config = config(state_dir);
        let mut options = session_options(&config);
        options.dht = None;
        options.disable_trackers = true;
        options.disable_local_service_discovery = true;
        options.ipv4_only = true;
        if let Some(listen) = &mut options.listen {
            listen.listen_addr = (Ipv4Addr::LOCALHOST, 0).into();
            listen.ipv4_only = true;
        }
        Engine::open(&config, options).await.unwrap()
    }

    fn add_options(folder: &Path, peers: Vec<SocketAddr>) -> AddTorrentOptions {
        AddTorrentOptions {
            output_folder: Some(folder.to_str().unwrap().to_owned()),
            overwrite: true,
            initial_peers: Some(peers),
            ..Default::default()
        }
    }

    /// Seeds `content` (a file or a folder) from `files` and returns the `.torrent`.
    async fn seed(engine: &Engine, content: &Path, files: &Path) -> Vec<u8> {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(1);
        let torrent = create_torrent(content, CreateTorrentOptions::default(), &spawner)
            .await
            .unwrap()
            .as_bytes()
            .unwrap();
        let handle = engine
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent.clone()),
                Some(add_options(files, Vec::new())),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        handle.wait_until_initialized().await.unwrap();
        assert!(handle.stats().finished, "the seeder has every piece");
        torrent.to_vec()
    }

    async fn download(engine: &Engine, torrent: Vec<u8>, folder: &Path, from: &Engine) {
        let peer = (Ipv4Addr::LOCALHOST, from.listen_port().unwrap()).into();
        let handle = engine
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent),
                Some(add_options(folder, vec![peer])),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(30), handle.wait_until_completed())
            .await
            .expect("the local download finishes")
            .unwrap();
    }

    fn bytes(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31) ^ (i >> 8) as u8 ^ seed)
            .collect()
    }

    /// Two workers, like the app's runtime.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_from_a_local_peer_and_remembers_it() {
        let dir = tempfile::tempdir().unwrap();
        let (seeding, anime) = (dir.path().join("seeding"), dir.path().join("anime"));
        std::fs::create_dir_all(&seeding).unwrap();
        let episode = bytes(5 * 1024 * 1024 + 123, 7);
        std::fs::write(seeding.join("Show - 01.mkv"), &episode).unwrap();

        let seeder = local_engine(&dir.path().join("engine-a")).await;
        let torrent = seed(&seeder, &seeding.join("Show - 01.mkv"), &seeding).await;
        let state = dir.path().join("engine-b");
        let engine = local_engine(&state).await;
        download(&engine, torrent, &anime, &seeder).await;
        assert_eq!(std::fs::read(anime.join("Show - 01.mkv")).unwrap(), episode);
        tokio::join!(engine.stop(), seeder.stop());

        let engine = local_engine(&state).await;
        let handle = engine
            .session
            .with_torrents(|all| all.map(|(_, t)| t.clone()).next())
            .expect("the torrent is still there after a restart");
        handle.wait_until_initialized().await.unwrap();
        assert!(handle.stats().finished);
        engine.stop().await;
    }

    /// librqbit leaves out the torrent's own folder when it is given an output folder, where
    /// qBittorrent and Transmission create it. The backend has to add it for batches.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn batch_files_land_directly_in_the_output_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (batch, anime) = (dir.path().join("Show Batch"), dir.path().join("anime"));
        std::fs::create_dir_all(&batch).unwrap();
        for n in 1..=2u8 {
            std::fs::write(batch.join(format!("Show - 0{n}.mkv")), bytes(300_000, n)).unwrap();
        }

        let seeder = local_engine(&dir.path().join("engine-a")).await;
        let torrent = seed(&seeder, &batch, &batch).await;
        let engine = local_engine(&dir.path().join("engine-b")).await;
        download(&engine, torrent, &anime, &seeder).await;
        assert!(anime.join("Show - 01.mkv").is_file());
        assert!(!anime.join("Show Batch").exists());
        tokio::join!(engine.stop(), seeder.stop());
    }

    /// Resident memory in MiB.
    #[cfg(target_os = "linux")]
    fn rss_mib() -> f64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
        let kib: f64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
        kib / 1024.0
    }

    /// Real swarm over DHT and trackers, reporting speed and memory for one magnet:
    /// `cargo test -p seiton-torrent engine_live -- --ignored --nocapture`.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "network"]
    async fn engine_live() {
        // Sintel (Blender Foundation, CC BY 3.0), 129 MB.
        const MAGNET: &str = "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10\
            &dn=Sintel&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337";
        let dir = tempfile::tempdir().unwrap();
        println!("before the engine: {:.1} MiB", rss_mib());
        let started = std::time::Instant::now();
        let engine = Engine::start(&config(&dir.path().join("engine")))
            .await
            .unwrap();
        println!(
            "{} started in {:?}: {:.1} MiB",
            Engine::version(),
            started.elapsed(),
            rss_mib()
        );

        let options = add_options(&dir.path().join("files"), Vec::new());
        let added = engine
            .session
            .add_torrent(AddTorrent::from_url(MAGNET), Some(options));
        let handle = tokio::time::timeout(Duration::from_secs(60), added)
            .await
            .expect("magnet metadata within a minute")
            .unwrap()
            .into_handle()
            .unwrap();
        println!("metadata after {:?}", started.elapsed());
        let mut peak = 0f64;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            peak = peak.max(rss_mib());
            if handle.stats().finished {
                break;
            }
        }
        let stats = handle.stats();
        println!("{stats} after {:?}: peak {peak:.1} MiB", started.elapsed());
        assert!(stats.progress_bytes > 0);
        engine.stop().await;
    }
}
