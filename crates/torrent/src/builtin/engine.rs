//! librqbit's `Session` with Seiton's options: start and stop.

use super::proxy::Socks5;
use crate::clients::{ClientError, ClientResult};
use librqbit::dht::DhtPersistenceConfig;
use librqbit::{
    ConnectionOptions, DhtSessionConfig, ListenerMode, ListenerOptions, Session, SessionOptions,
    SessionPersistenceConfig,
};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;

/// librqbit keeps every file of a loaded torrent open, unwanted ones too, and Linux desktops start
/// programs with room for 1024. Not the most the system allows: programs Seiton starts inherit it,
/// and some walk over every number up to the limit.
const OPEN_FILES: u64 = 65536;

/// Connections per torrent.
const MAX_PEERS: usize = 100;

/// With a proxy, sockets that do not go to it are held on this computer, where the system can do
/// that. There is one: librqbit opens a UDP socket for trackers, also when it has none to ask.
const LOOPBACK: Option<&str> = if cfg!(target_os = "linux") {
    Some("lo")
} else if cfg!(target_os = "macos") {
    Some("lo0")
} else {
    None
};

/// How to run the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// Holds engine state only (resume data, DHT table). Deleting it costs a re-check of the
    /// files, never a download.
    pub state_dir: PathBuf,
    /// Tried in order; 0 = any free port.
    pub listen_ports: Vec<u16>,
    pub upnp: bool,
    /// No DHT, trackers or LAN discovery, and only this computer can connect (tests).
    pub local_only: bool,
    /// All traffic goes through this one: no DHT, LAN discovery, listener or UPnP, and the other
    /// options above do not count. The caller must not add UDP trackers, see [`super::proxy`].
    pub proxy: Option<Socks5>,
}

/// Ends all the network traffic of an engine at once, also of one that is still starting. It is
/// not [`Engine::stop`], which still has to follow.
pub(super) type Cut = Box<dyn Fn() + Send>;

/// A running engine. Call [`Engine::stop`] before the process ends, so resume data is written.
pub struct Engine {
    pub(super) session: Arc<Session>,
}

impl Engine {
    /// Must run on the tokio runtime that will drive the transfers.
    pub async fn start(config: &EngineConfig) -> ClientResult<Engine> {
        Self::start_with(config, |_| ()).await
    }

    /// [`Self::start`], with `ready` called before the engine does anything.
    pub(super) async fn start_with(
        config: &EngineConfig,
        ready: impl FnOnce(Cut),
    ) -> ClientResult<Engine> {
        // Never lowers it, and does nothing on Windows, which has no such limit.
        if let Err(e) = rlimit::increase_nofile_limit(OPEN_FILES) {
            tracing::warn!("the limit on open files stays as it is: {e}");
        }
        // librqbit does not export the type.
        let running = SessionOptions::default()
            .cancellation_token
            .unwrap_or_default();
        ready(Box::new({
            let running = running.clone();
            move || running.cancel()
        }));
        let start = async |mut options: SessionOptions| {
            let attempt = running.child_token();
            options.cancellation_token = Some(attempt.clone());
            let started = tokio::select! {
                biased;
                _ = running.cancelled() => Err(anyhow::anyhow!("Stopped.")),
                started = Session::new_with_opts(config.state_dir.clone(), options) => started,
            };
            if started.is_err() {
                // What it had started already, such as the DHT, would go on.
                attempt.cancel();
            }
            started
        };
        if let Some(proxy) = &config.proxy {
            // Older kernels allow the first only to root.
            for device in LOOPBACK.map(Some).into_iter().chain([None]) {
                match start(proxy_options(config, proxy, device)).await {
                    Ok(session) => return Ok(Engine { session }),
                    // Not its text, which can hold the proxy's password.
                    Err(_) => tracing::warn!("no engine with a proxy on device {device:?}"),
                }
            }
            return Err(ClientError::Other("The client could not start.".into()));
        }
        let mut error = String::new();
        // IPv4 alone last: `[::]` cannot be bound on a computer with IPv6 turned off.
        for ipv4_only in [false, true] {
            for port in &config.listen_ports {
                if port_in_use(*port, config.local_only) {
                    error = format!("Port {port} is in use.");
                    continue;
                }
                let options = session_options(config, *port, ipv4_only);
                match start(options).await {
                    Ok(session) => return Ok(Engine { session }),
                    Err(e) => error = format!("{e:#}"),
                }
            }
        }
        Err(ClientError::Other(error))
    }

    /// "librqbit x.y.z".
    pub fn version() -> String {
        format!("librqbit {}", librqbit::version())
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

/// Whether another program listens on `port`. Asked first because librqbit listens with
/// `SO_REUSEADDR`, with which Windows lets two programs share a port and hands each connection to
/// either one. std leaves that option off on Windows.
fn port_in_use(port: u16, local_only: bool) -> bool {
    let taken =
        |ip: IpAddr| TcpListener::bind((ip, port)).is_err_and(|e| e.kind() == ErrorKind::AddrInUse);
    if port == 0 {
        false
    } else if local_only {
        taken(Ipv4Addr::LOCALHOST.into())
    } else {
        // Both: on Windows a listener on `[::]` alone does not cover IPv4.
        taken(Ipv4Addr::UNSPECIFIED.into()) || taken(Ipv6Addr::UNSPECIFIED.into())
    }
}

fn session_options(config: &EngineConfig, port: u16, ipv4_only: bool) -> SessionOptions {
    let ip: IpAddr = if config.local_only {
        Ipv4Addr::LOCALHOST.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let ipv4_only = ipv4_only || config.local_only;
    SessionOptions {
        // librqbit's default puts the DHT table in its own folder under the user's cache.
        dht: (!config.local_only).then(|| DhtSessionConfig {
            persistence: Some(DhtPersistenceConfig {
                config_filename: Some(config.state_dir.join("dht.json")),
                ..Default::default()
            }),
            ..Default::default()
        }),
        listen: Some(ListenerOptions {
            // uTP is still experimental in librqbit 9.1.
            mode: ListenerMode::TcpOnly,
            listen_addr: (ip, port).into(),
            ipv4_only,
            enable_upnp_port_forwarding: config.upnp && !config.local_only,
            ..Default::default()
        }),
        disable_trackers: config.local_only,
        disable_local_service_discovery: config.local_only,
        ipv4_only,
        ..common_options(config)
    }
}

/// #392: what librqbit does not send through a proxy is off.
fn proxy_options(config: &EngineConfig, proxy: &Socks5, device: Option<&str>) -> SessionOptions {
    SessionOptions {
        dht: None,
        disable_local_service_discovery: true,
        // No incoming connections, and so no UPnP either.
        listen: None,
        connect: Some(ConnectionOptions {
            proxy_url: Some(proxy.url().into()),
            ..Default::default()
        }),
        bind_device_name: device.map(Into::into),
        ..common_options(config)
    }
}

fn common_options(config: &EngineConfig) -> SessionOptions {
    SessionOptions {
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json {
            folder: Some(config.state_dir.clone()),
        }),
        connect: Some(ConnectionOptions::default()),
        // Disk reads, hash checks and active FileStreams at the same time (#398): each open
        // FileStream holds one permit, so keep at least 4 permits even on 2-core machines.
        runtime_worker_threads: Some(
            tokio::runtime::Handle::current()
                .metrics()
                .num_workers()
                .max(4),
        ),
        peer_limit: Some(MAX_PEERS),
        ..Default::default()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use librqbit::{AddTorrent, AddTorrentOptions, CreateTorrentOptions, create_torrent};
    use std::net::SocketAddr;
    use std::path::Path;
    use std::time::Duration;

    fn config(state_dir: &Path, local_only: bool) -> EngineConfig {
        EngineConfig {
            state_dir: state_dir.to_path_buf(),
            listen_ports: vec![0],
            upnp: false,
            local_only,
            proxy: None,
        }
    }

    pub async fn local_engine(state_dir: &Path) -> Engine {
        Engine::start(&config(state_dir, true)).await.unwrap()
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
    pub async fn seed(engine: &Engine, content: &Path, files: &Path) -> Vec<u8> {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(1);
        // By default a piece is 2 MiB, which would make these test files a single one.
        let options = CreateTorrentOptions {
            piece_length: Some(32 * 1024),
            ..Default::default()
        };
        let torrent = create_torrent(content, options, &spawner)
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

    /// A "video": the start of a Matroska file, then noise.
    pub fn bytes(len: usize, seed: u8) -> Vec<u8> {
        let start = b"\x1a\x45\xdf\xa3\x8b\x42\x82\x88matroska";
        let noise = (start.len()..len).map(|i| (i as u8).wrapping_mul(31) ^ (i >> 8) as u8 ^ seed);
        start.iter().copied().chain(noise).collect()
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_taken_port_falls_back_to_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let first = local_engine(&dir.path().join("a")).await;
        let taken = first.listen_port().unwrap();
        let mut config = config(&dir.path().join("b"), true);
        config.listen_ports = vec![taken];
        assert!(Engine::start(&config).await.is_err());
        config.listen_ports = vec![taken, 0];
        let second = Engine::start(&config).await.unwrap();
        assert_ne!(second.listen_port(), Some(taken));
        tokio::join!(first.stop(), second.stop());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn there_is_room_for_the_files_of_large_batches() {
        let dir = tempfile::tempdir().unwrap();
        let engine = local_engine(&dir.path().join("engine")).await;
        let (soft, hard) = rlimit::Resource::NOFILE.get().unwrap();
        // macOS has a lower limit of its own.
        assert!(soft >= OPEN_FILES.min(hard) || cfg!(target_os = "macos"));
        engine.stop().await;
    }

    #[test]
    fn a_port_taken_on_every_address_is_in_use() {
        let other = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        assert!(port_in_use(port, false));
        assert!(!port_in_use(0, false));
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
        let engine = Engine::start(&config(&dir.path().join("engine"), false))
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
