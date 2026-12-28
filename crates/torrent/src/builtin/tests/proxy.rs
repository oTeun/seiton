//! #392: with a proxy, nothing of the client goes around it.
//!
//! The proxy of these tests connects from 127.0.0.2, so whoever is reached can tell what came
//! through it from what did not. Clients with a proxy run with the options the app uses, not with
//! the ones that keep other tests on this computer; the proxy only connects to this computer.

use super::*;
use crate::builtin::proxy::{NO_HTTP_TRACKER, with_trackers_of};
use crate::net::{ReqwestHttp, SystemLauncher};
use crate::service::{ServiceConfig, TorrentService};
use crate::settings::{BuiltinProxy, BuiltinProxyKind, ClientSecrets};
use seiton_store::settings::ProxyKind;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::task::JoinSet;

const PROXY_IP: IpAddr = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
/// Only the proxy knows it, so it works only when the name is not looked up here.
const TRACKER: &str = "tracker.seiton.invalid";
const PASSWORD: &str = "hunter2-of-the-proxy";

async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..3000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("not {what}");
}

/// Accepts connections until it is dropped, which also ends the ones that are open.
fn serve<F: Future<Output = std::io::Result<()>> + Send + 'static>(
    listener: TcpListener,
    talk: impl Fn(TcpStream, SocketAddr) -> F + Send + 'static,
) -> JoinSet<()> {
    let mut server = JoinSet::new();
    server.spawn(async move {
        let mut open = JoinSet::new();
        while let Ok((stream, from)) = listener.accept().await {
            open.spawn(talk(stream, from));
        }
    });
    server
}

async fn local() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}

/// A SOCKS5 proxy.
struct Proxy {
    addr: SocketAddr,
    seen: Arc<Seen>,
    server: Mutex<JoinSet<()>>,
}

#[derive(Default)]
struct Seen {
    login: Option<(String, String)>,
    names: HashMap<String, SocketAddr>,
    /// What it was asked to connect to.
    targets: Mutex<Vec<String>>,
    /// Connections it closed without an answer, or after a wrong login.
    refused: AtomicUsize,
    /// Close every connection at once.
    broken: AtomicBool,
    /// Say no to every IP address: to peers.
    no_peers: AtomicBool,
}

impl Proxy {
    async fn new(tracker: SocketAddr, login: Option<(&str, &str)>) -> Proxy {
        let (listener, addr) = local().await;
        let seen = Arc::new(Seen {
            login: login.map(|(u, p)| (u.into(), p.into())),
            names: [(TRACKER.to_string(), tracker)].into(),
            ..Default::default()
        });
        let server = Mutex::new(Self::serve(listener, seen.clone()));
        Proxy { addr, seen, server }
    }

    fn serve(listener: TcpListener, seen: Arc<Seen>) -> JoinSet<()> {
        serve(listener, move |stream, _| seen.clone().talk(stream))
    }

    /// Nobody listens any more.
    fn stop(&self) {
        *lock(&self.server) = JoinSet::new();
    }

    async fn start_again(&self) {
        for _ in 0..500 {
            if let Ok(listener) = TcpListener::bind(self.addr).await {
                *lock(&self.server) = Self::serve(listener, self.seen.clone());
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the port of the proxy stays taken");
    }

    fn settings(&self) -> ProxySettings {
        let (username, password) = self.seen.login.clone().unwrap_or_default();
        ProxySettings {
            kind: ProxyKind::Socks5,
            host: self.addr.ip().to_string(),
            port: self.addr.port(),
            username,
            password,
            ..Default::default()
        }
    }

    fn targets(&self) -> Vec<String> {
        lock(&self.seen.targets).clone()
    }

    fn refused(&self) -> usize {
        self.seen.refused.load(Ordering::Relaxed)
    }
}

impl Seen {
    async fn talk(self: Arc<Self>, mut from: TcpStream) -> std::io::Result<()> {
        if self.broken.load(Ordering::Relaxed) {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        async fn read(from: &mut TcpStream, len: usize) -> std::io::Result<Vec<u8>> {
            let mut buf = vec![0; len];
            from.read_exact(&mut buf).await?;
            Ok(buf)
        }
        async fn text(from: &mut TcpStream) -> std::io::Result<String> {
            let len = from.read_u8().await?;
            Ok(String::from_utf8(read(from, len.into()).await?).unwrap())
        }
        assert_eq!(from.read_u8().await?, 5, "SOCKS5");
        let methods = from.read_u8().await?;
        let methods = read(&mut from, methods.into()).await?;
        if let Some(login) = &self.login {
            if !methods.contains(&2) {
                self.refused.fetch_add(1, Ordering::Relaxed);
                return from.write_all(&[5, 0xff]).await;
            }
            from.write_all(&[5, 2]).await?;
            assert_eq!(from.read_u8().await?, 1);
            let given = (text(&mut from).await?, text(&mut from).await?);
            if given != *login {
                self.refused.fetch_add(1, Ordering::Relaxed);
                return from.write_all(&[1, 1]).await;
            }
            from.write_all(&[1, 0]).await?;
        } else {
            from.write_all(&[5, 0]).await?;
        }
        let request = read(&mut from, 4).await?;
        assert_eq!(request[..3], [5, 1, 0], "connect");
        let host = match request[3] {
            1 => Ipv4Addr::from(from.read_u32().await?).to_string(),
            3 => text(&mut from).await?,
            other => panic!("address type {other}"),
        };
        let port = from.read_u16().await?;
        lock(&self.targets).push(format!("{host}:{port}"));
        let to = match host.parse::<IpAddr>() {
            Ok(_) if self.no_peers.load(Ordering::Relaxed) => None,
            Ok(ip) => ip.is_loopback().then_some(SocketAddr::new(ip, port)),
            Err(_) => self.names.get(&host).copied(),
        };
        let Some(to) = to else {
            return from.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
        };
        let socket = TcpSocket::new_v4()?;
        socket.bind((PROXY_IP, 0).into())?;
        let mut to = socket.connect(to).await?;
        from.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        copy_bidirectional(&mut from, &mut to).await?;
        Ok(())
    }
}

/// What a server on this computer sees of who connects to it.
#[derive(Default)]
struct Visits {
    direct: AtomicUsize,
    proxied: AtomicUsize,
    direct_open: AtomicUsize,
    /// Somebody came through the proxy while a direct connection was open.
    mixed: AtomicBool,
}

impl Visits {
    fn add(&self, from: SocketAddr) -> bool {
        let proxied = from.ip() == PROXY_IP;
        if proxied {
            self.proxied.fetch_add(1, Ordering::SeqCst);
            if self.direct_open.load(Ordering::SeqCst) > 0 {
                self.mixed.store(true, Ordering::SeqCst);
            }
        } else {
            self.direct.fetch_add(1, Ordering::SeqCst);
        }
        proxied
    }

    fn direct(&self) -> usize {
        self.direct.load(Ordering::SeqCst)
    }

    fn proxied(&self) -> usize {
        self.proxied.load(Ordering::SeqCst)
    }
}

/// A seeder, an HTTP tracker that knows it, a UDP tracker and a proxy.
struct World {
    rig: Rig,
    /// The seeder's address for everybody else.
    peer: SocketAddr,
    peer_visits: Arc<Visits>,
    tracker_visits: Arc<Visits>,
    udp: UdpSocket,
    proxy: Proxy,
    tracker: SocketAddr,
    /// What the tracker's site has as `/show.torrent`.
    torrent: Arc<Mutex<Vec<u8>>>,
    _servers: [JoinSet<()>; 2],
}

impl World {
    async fn new(login: Option<(&str, &str)>) -> World {
        let rig = Rig::new().await;
        let seeder = rig.seeder.listen_port().unwrap();
        let (listener, peer) = local().await;
        let peer_visits = Arc::new(Visits::default());
        let visits = peer_visits.clone();
        let peers = serve(listener, move |mut stream, from| {
            let visits = visits.clone();
            async move {
                struct Open(Option<Arc<Visits>>);
                impl Drop for Open {
                    fn drop(&mut self) {
                        if let Some(v) = &self.0 {
                            v.direct_open.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                }
                let proxied = visits.add(from);
                let _open = Open((!proxied).then(|| {
                    visits.direct_open.fetch_add(1, Ordering::SeqCst);
                    visits.clone()
                }));
                let mut to = TcpStream::connect((Ipv4Addr::LOCALHOST, seeder)).await?;
                copy_bidirectional(&mut stream, &mut to).await?;
                Ok(())
            }
        });
        let (listener, tracker) = local().await;
        let tracker_visits = Arc::new(Visits::default());
        let visits = tracker_visits.clone();
        let torrent = Arc::<Mutex<Vec<u8>>>::default();
        let file = torrent.clone();
        let trackers = serve(listener, move |mut stream, from| {
            let proxied = visits.add(from);
            let file = lock(&file).clone();
            async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await?);
                }
                if request.starts_with(b"GET /slow") && !proxied {
                    // Until the client hangs up.
                    return stream.read_u8().await.map(|_| ());
                }
                // A client asks again at another address when it is told to.
                let answer =
                    if request.starts_with(b"GET /show") || request.starts_with(b"GET /slow") {
                        [&b"200 OK\r\nConnection: close\r\n\r\n"[..], &file].concat()
                    } else if request.starts_with(b"GET /moved") {
                        let query = request.split(|b| b" ?".contains(b)).nth(2).unwrap();
                        let query = String::from_utf8_lossy(query);
                        format!("302 Found\r\nLocation: http://{TRACKER}/announce?{query}\r\n")
                            .into_bytes()
                    } else {
                        let mut body = b"d8:intervali1e5:peers6:".to_vec();
                        body.extend(Ipv4Addr::LOCALHOST.octets());
                        body.extend(peer.port().to_be_bytes());
                        body.push(b'e');
                        let mut answer = b"200 OK\r\n\r\n".to_vec();
                        answer.extend(body);
                        answer
                    };
                let end: &[u8] = if answer.starts_with(b"302") {
                    b"\r\n"
                } else {
                    b""
                };
                let all = [b"HTTP/1.1 ", &answer[..], end].concat();
                stream.write_all(&all).await
            }
        });
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        udp.set_nonblocking(true).unwrap();
        World {
            rig,
            peer,
            peer_visits,
            tracker_visits,
            udp,
            proxy: Proxy::new(tracker, login).await,
            tracker,
            torrent,
            _servers: [peers, trackers],
        }
    }

    fn udp_tracker(&self) -> String {
        format!("udp://{}/announce", self.udp.local_addr().unwrap())
    }

    fn trackers(&self) -> Vec<String> {
        vec![self.udp_tracker(), format!("http://{TRACKER}/moved")]
    }

    /// An episode of `size` bytes, seeded, with these trackers: its magnet and its `.torrent`.
    async fn episode(&self, size: usize, trackers: &[String]) -> (String, Vec<u8>) {
        let torrent = self.rig.single(size).await;
        let hash = TorrentFiles::read(&torrent).unwrap().hash;
        let trackers: String = trackers.iter().map(|t| format!("&tr={t}")).collect();
        let magnet = format!("magnet:?xt=urn:btih:{hash}{trackers}");
        let torrent = with_trackers_of(&magnet, &torrent).unwrap();
        (magnet, torrent)
    }

    /// A client as the app starts it, with this proxy.
    fn client(&self, settings: BuiltinSettings, proxy: &ProxySettings) -> Client {
        assert_ne!(proxy.kind, ProxyKind::None, "it would go to the internet");
        self.rig.start(settings, None, proxy)
    }

    /// One that can do without a proxy, because it knows the peer. Without one it stays on this
    /// computer.
    fn client_with_peer(&self, settings: BuiltinSettings, proxy: &ProxySettings) -> Client {
        self.rig.start(settings, Some(vec![self.peer]), proxy)
    }

    async fn add(&self, c: &Client, torrent: &[u8]) {
        c.b.add(file(torrent, &self.rig.anime())).await.unwrap();
    }

    fn assert_complete(&self, size: usize) {
        let path = self.rig.anime().join(episode(0));
        assert!(std::fs::read(path).unwrap() == bytes(size, 7));
    }

    fn assert_nothing_went_around(&self) {
        assert_eq!(self.peer_visits.direct(), 0, "peer");
        assert_eq!(self.tracker_visits.direct(), 0, "HTTP tracker");
        self.assert_no_udp();
        let tracker = format!("{TRACKER}:80");
        for target in self.proxy.targets() {
            assert!(
                target == tracker || target == self.peer.to_string(),
                "{target}"
            );
        }
    }

    fn assert_no_udp(&self) {
        let got = self.udp.recv_from(&mut [0; 64]);
        assert!(got.is_err(), "the UDP tracker was asked: {got:?}");
    }
}

/// So slow that something can happen in the middle.
fn slow() -> BuiltinSettings {
    BuiltinSettings {
        down_limit_kib: 512,
        ..seed_forever()
    }
}

async fn seeding(c: &Client) {
    let mut last = None;
    for _ in 0..1800 {
        let t = c.only().await;
        if t.status == TorrentStatus::Seeding {
            return;
        }
        last = Some(t);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not complete: {last:?}");
}

/// In its own process, where every socket is the client's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_goes_only_through_the_proxy() {
    let w = World::new(Some(("me", PASSWORD))).await;
    let (_, torrent) = w.episode(1_500_000, &w.trackers()).await;
    std::fs::write(w.rig.dir.path().join("show.torrent"), torrent).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "builtin::tests::proxy::downloader"])
        .args(["--ignored", "--nocapture"])
        .env("SEITON_TEST_DIR", w.rig.dir.path())
        .env("SEITON_TEST_PROXY", w.proxy.addr.to_string());
    let out = tokio::task::spawn_blocking(move || child.output().unwrap())
        .await
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "the downloader failed:\n{text}"
    );
    assert!(!text.contains(PASSWORD));
    w.assert_complete(1_500_000);
    w.assert_nothing_went_around();
    assert!(w.peer_visits.proxied() > 0 && w.tracker_visits.proxied() > 1);
    // Neither the database nor the engine's folder has the password.
    let mut folders = vec![w.rig.dir.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let content = std::fs::read(&path).unwrap();
                let secret = PASSWORD.as_bytes();
                let found = content.windows(secret.len()).any(|w| w == secret);
                assert!(!found, "{}", path.display());
            }
        }
    }
}

/// Counts what is logged at any level, and what of it has the password.
#[derive(Default)]
struct Log {
    all: AtomicUsize,
    secret: AtomicUsize,
}

impl Log {
    fn add(&self, text: &str) {
        self.all.fetch_add(1, Ordering::Relaxed);
        if text.contains(PASSWORD) {
            self.secret.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Logger(Arc<Log>);

impl tracing::Subscriber for Logger {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        self.0.add(&format!("{span:?}"));
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        self.0.add(&format!("{values:?}"));
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        self.0.add(&format!("{event:?}"));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "the other process of a_download_goes_only_through_the_proxy"]
async fn downloader() {
    let Some(dir) = std::env::var_os("SEITON_TEST_DIR").map(PathBuf::from) else {
        return;
    };
    let log = Arc::new(Log::default());
    tracing::subscriber::set_global_default(Logger(log.clone())).unwrap();
    let addr: SocketAddr = std::env::var("SEITON_TEST_PROXY").unwrap().parse().unwrap();
    let store = Store::open(dir.join("seiton.db")).unwrap();
    let (tx, events) = async_channel::unbounded();
    let b = Builtin::new(
        TorrentDb::open(store).unwrap(),
        Arc::new(SystemClock),
        tx,
        dir.join("engine"),
        slow(),
    );
    b.set_proxy(&ProxySettings {
        kind: ProxyKind::Socks5,
        host: addr.ip().to_string(),
        port: addr.port(),
        username: "me".into(),
        password: PASSWORD.into(),
        ..Default::default()
    });
    let task = tokio::spawn({
        let b = b.clone();
        async move { b.run().await }
    });
    let c = Client { b, events, task };
    let torrent = std::fs::read(dir.join("show.torrent")).unwrap();
    let request = file(&torrent, &dir.join("anime"));
    c.b.add(request).await.unwrap();
    let to_proxy = AtomicBool::new(false);
    c.until("seeding", |t| {
        to_proxy_only(addr, &to_proxy);
        t.status == TorrentStatus::Seeding
    })
    .await;
    c.close().await;
    #[cfg(target_os = "linux")]
    assert!(to_proxy.into_inner(), "its connections were looked at");
    assert!(log.all.load(Ordering::Relaxed) > 100);
    assert_eq!(log.secret.load(Ordering::Relaxed), 0, "logged the password");
}

/// The sockets of this process: connections to the proxy, and the one UDP socket that librqbit
/// always opens and never uses here.
#[cfg(target_os = "linux")]
fn to_proxy_only(proxy: SocketAddr, seen: &AtomicBool) {
    let IpAddr::V4(ip) = proxy.ip() else {
        panic!("an IPv4 address")
    };
    let ip = u32::from_ne_bytes(ip.octets());
    let proxy = format!("{ip:08X}:{:04X}", proxy.port());
    let own: Vec<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter_map(|to| {
            let inode = to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?;
            Some(inode.to_string())
        })
        .collect();
    let mut udp = 0;
    for table in ["tcp", "tcp6", "udp", "udp6"] {
        let all = std::fs::read_to_string(format!("/proc/self/net/{table}")).unwrap_or_default();
        for line in all.lines().skip(1) {
            let row: Vec<&str> = line.split_whitespace().collect();
            if !own.iter().any(|inode| inode == row[9]) {
                continue;
            }
            if table.starts_with("udp") {
                udp += 1;
                assert!(row[2].ends_with(":0000"), "UDP to {}", row[2]);
            } else {
                assert_ne!(row[3], "0A", "it listens on {}", row[1]);
                assert_eq!(row[2], proxy, "a connection around the proxy");
                seen.store(true, Ordering::Relaxed);
            }
        }
    }
    assert!(udp <= 1, "{udp} UDP sockets");
}

#[cfg(not(target_os = "linux"))]
fn to_proxy_only(_: SocketAddr, _: &AtomicBool) {}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_magnet_goes_through_the_proxy_and_keeps_its_trackers() {
    let w = World::new(None).await;
    let (magnet, _) = w.episode(500_000, &w.trackers()).await;
    let c = w.client(seed_forever(), &w.proxy.settings());
    let request = AddRequest {
        magnet: Some(magnet),
        torrent_file: None,
        ..file(&[], &w.rig.anime())
    };
    c.b.add(request).await.unwrap();
    seeding(&c).await;
    w.assert_complete(500_000);
    w.assert_nothing_went_around();
    // Without a proxy they are asked again.
    let hash = c.only().await.hash;
    let stored = c.b.shared.db.builtin_torrent_file(&hash).unwrap().unwrap();
    let stored = librqbit::torrent_from_bytes(&stored).unwrap();
    let trackers: Vec<&[u8]> = stored.iter_announce().map(|t| t.as_ref()).collect();
    let all = w.trackers();
    assert_eq!(
        trackers,
        all.iter().map(String::as_bytes).collect::<Vec<_>>()
    );
    c.close().await;
}

/// It closes every connection when the client starts, and works after that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_waits_for_a_broken_proxy() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(500_000, &w.trackers()).await;
    w.proxy.seen.broken.store(true, Ordering::Relaxed);
    // The peer is known, so both a tracker and a peer are tried.
    let c = w.client_with_peer(seed_forever(), &w.proxy.settings());
    w.add(&c, &torrent).await;
    until("tried", || w.proxy.refused() >= 2).await;
    w.assert_nothing_went_around();
    w.proxy.seen.broken.store(false, Ordering::Relaxed);
    seeding(&c).await;
    w.assert_complete(500_000);
    w.assert_nothing_went_around();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proxy_that_goes_away_halfway_stops_the_download() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(2_000_000, &w.trackers()).await;
    let c = w.client(slow(), &w.proxy.settings());
    w.add(&c, &torrent).await;
    c.until("halfway", |t| t.progress > 0.1).await;
    w.proxy.stop();
    let t = c.until("alone", |t| t.seeds == 0).await;
    assert!(t.progress < 1.0);
    w.assert_nothing_went_around();
    w.proxy.start_again().await;
    seeding(&c).await;
    w.assert_complete(2_000_000);
    w.assert_nothing_went_around();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_password_reaches_nobody() {
    let w = World::new(Some(("me", PASSWORD))).await;
    let (_, torrent) = w.episode(500_000, &w.trackers()).await;
    let right = w.proxy.settings();
    let wrong = ProxySettings {
        password: "wrong".into(),
        ..right.clone()
    };
    let c = w.client_with_peer(seed_forever(), &wrong);
    w.add(&c, &torrent).await;
    until("tried", || w.proxy.refused() >= 2).await;
    assert!(w.proxy.targets().is_empty());
    w.assert_nothing_went_around();
    c.b.set_proxy(&right);
    seeding(&c).await;
    w.assert_nothing_went_around();
    c.close().await;
}

/// It can reach the tracker, but not the peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_the_proxy_refuses_is_not_tried_directly() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(500_000, &w.trackers()).await;
    w.proxy.seen.no_peers.store(true, Ordering::Relaxed);
    let c = w.client(seed_forever(), &w.proxy.settings());
    w.add(&c, &torrent).await;
    let peer = w.peer.to_string();
    until("tried", || w.proxy.targets().contains(&peer)).await;
    let before = w.tracker_visits.proxied();
    until("asked for peers again", || {
        w.tracker_visits.proxied() > before + 4
    })
    .await;
    assert_eq!(w.peer_visits.proxied(), 0);
    w.assert_nothing_went_around();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_usable_proxy_the_engine_does_not_start() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(500_000, &w.trackers()).await;
    let good = w.proxy.settings();
    let http = ProxySettings {
        kind: ProxyKind::Http,
        ..good.clone()
    };
    let c = w.client_with_peer(seed_forever(), &http);
    w.add(&c, &torrent).await;
    let no_host = ProxySettings {
        host: String::new(),
        ..good.clone()
    };
    let no_password = ProxySettings {
        username: "me".into(),
        ..good.clone()
    };
    for (proxy, error) in [
        (http.clone(), "Needs a SOCKS5 proxy."),
        (no_host, "The proxy is incomplete."),
        (no_password, "The proxy password is missing."),
    ] {
        c.b.set_proxy(&proxy);
        until(error, || c.b.engine_error().as_deref() == Some(error)).await;
    }
    // The engine would restore the torrents in it, with all their trackers.
    let list = w.rig.state_dir().join("session.json");
    std::fs::create_dir_all(&list).unwrap();
    c.b.set_proxy(&good);
    let own = |e: &str| e.contains("SOCKS5");
    until("the list that stays", || {
        c.b.engine_error().is_some_and(|e| !e.contains("proxy"))
    })
    .await;
    assert_eq!((w.proxy.targets().len(), w.proxy.refused()), (0, 0));
    assert_eq!(w.peer_visits.proxied(), 0);
    w.assert_nothing_went_around();
    std::fs::remove_dir(&list).unwrap();
    // A change does not wait for the next try.
    c.b.set_proxy(&http);
    until("blocked", || c.b.engine_error().is_some_and(|e| own(&e))).await;
    c.b.set_proxy(&good);
    seeding(&c).await;
    assert_eq!(c.b.engine_error(), None);
    w.assert_nothing_went_around();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proxy_set_halfway_takes_over() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(4_000_000, &w.trackers()).await;
    let c = w.client_with_peer(slow(), &ProxySettings::default());
    w.add(&c, &torrent).await;
    c.until("halfway", |t| t.progress > 0.05).await;
    let visits = &w.peer_visits;
    assert_eq!((visits.direct(), visits.proxied()), (1, 0));

    c.b.set_proxy(&w.proxy.settings());
    until("off", || visits.direct_open.load(Ordering::SeqCst) == 0).await;
    until("through the proxy", || visits.proxied() > 0).await;
    c.until("going on", |t| t.download_speed > 0).await;
    assert_eq!(visits.direct(), 1, "no other direct connection");
    assert_eq!(w.tracker_visits.direct(), 0);
    assert!(!visits.mixed.load(Ordering::SeqCst));
    assert!(c.only().await.progress < 1.0);

    // And back, all at once: only the last one counts.
    c.b.set_proxy(&ProxySettings::default());
    c.b.set_proxy(&w.proxy.settings());
    c.b.set_proxy(&ProxySettings::default());
    until("direct again", || visits.direct() > 1).await;
    let targets = w.proxy.targets().len();
    seeding(&c).await;
    assert_eq!(w.proxy.targets().len(), targets);
    w.assert_complete(4_000_000);
    w.assert_no_udp();
    c.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_of_before_the_proxy_does_not_ask_its_udp_trackers() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(2_000_000, &w.trackers()).await;
    let c = w.client_with_peer(slow(), &ProxySettings::default());
    w.add(&c, &torrent).await;
    c.until("halfway", |t| t.progress > 0.05).await;
    c.close().await;
    let direct = w.peer_visits.direct();
    let list = w.rig.state_dir().join("session.json");
    let list = std::fs::read_to_string(list).unwrap();
    assert!(list.contains("udp://"), "what the engine would restore");

    // When that list cannot be deleted, the engine must not read it either.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(w.rig.state_dir(), mode).unwrap();
        };
        mode(0o555);
        let c = w.client(seed_forever(), &w.proxy.settings());
        until("refused", || c.b.engine_error().is_some()).await;
        assert!(w.proxy.targets().is_empty());
        w.assert_no_udp();
        c.close().await;
        mode(0o755);
    }

    let c = w.client(seed_forever(), &w.proxy.settings());
    seeding(&c).await;
    w.assert_complete(2_000_000);
    assert_eq!(w.peer_visits.direct(), direct);
    assert_eq!(w.tracker_visits.direct(), 0);
    assert!(w.tracker_visits.proxied() > 0);
    w.assert_no_udp();
    c.close().await;
}

/// The row says so, and forgets it without the proxy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_with_only_udp_trackers_waits_until_the_proxy_is_off() {
    let w = World::new(None).await;
    let (magnet, torrent) = w.episode(500_000, &[w.udp_tracker()]).await;
    let c = w.client_with_peer(seed_forever(), &w.proxy.settings());
    let request = AddRequest {
        magnet: Some(magnet),
        torrent_file: None,
        ..file(&[], &w.rig.anime())
    };
    let hash = TorrentFiles::read(&torrent).unwrap().hash;
    let stuck = |t: &ClientTorrent| t.error.as_deref() == Some(NO_HTTP_TRACKER);
    c.b.add(request).await.unwrap();
    c.until("refused as a magnet", stuck).await;
    c.b.remove(vec![hash], true).await.unwrap();
    w.add(&c, &torrent).await;
    c.until("refused as a file", stuck).await;
    w.assert_nothing_went_around();
    assert!(w.proxy.targets().is_empty());

    c.b.set_proxy(&ProxySettings::default());
    seeding(&c).await;
    assert_eq!(c.only().await.error, None);
    // Complete, it only cannot seed: no message, but the row says it.
    c.events();
    c.b.set_proxy(&w.proxy.settings());
    let t = c.until("refused while seeding", stuck).await;
    assert_eq!(t.progress, 1.0);
    let events = c.events();
    let told = |e: &TorrentEvent| matches!(e, TorrentEvent::Notify(_));
    assert!(!events.iter().any(told), "{events:?}");
    assert!(w.proxy.targets().is_empty());
    w.assert_no_udp();
    c.close().await;
}

/// The client's own proxy.
fn own(p: &ProxySettings) -> BuiltinProxy {
    BuiltinProxy {
        kind: BuiltinProxyKind::Socks5,
        host: p.host.clone(),
        port: p.port,
        username: p.username.clone(),
    }
}

fn direct() -> BuiltinProxy {
    BuiltinProxy {
        kind: BuiltinProxyKind::None,
        ..Default::default()
    }
}

impl World {
    /// The service as the app makes it, with a connection like the app's for its `proxy`.
    fn service(&self, app: &ProxySettings) -> TorrentService {
        let http = match Route::new(app) {
            Route::Socks5(proxy) => ReqwestHttp::through(&proxy).unwrap(),
            _ => ReqwestHttp::local().unwrap(),
        };
        let (svc, _) = TorrentService::new(
            self.rig.store.clone(),
            Arc::new(http),
            Arc::new(ReqwestHttp::local().unwrap()),
            Arc::new(SystemLauncher),
            Arc::new(SystemClock),
            ServiceConfig {
                data_dir: self.rig.dir.path().to_path_buf(),
                ..Default::default()
            },
        )
        .unwrap();
        svc
    }
}

fn choose(svc: &TorrentService, proxy: &BuiltinProxy) {
    let mut s = svc.settings();
    s.download.client = ClientKind::Builtin;
    s.clients.builtin.proxy = proxy.clone();
    svc.set_settings(s);
}

/// #392: every choice next to every proxy of the app. A `.torrent` for this client goes the way
/// the client does, whatever connection the app has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_torrent_file_is_fetched_the_way_the_client_goes() {
    let w = World::new(Some(("me", PASSWORD))).await;
    let (_, torrent) = w.episode(100_000, &w.trackers()).await;
    *lock(&w.torrent) = torrent;
    let apps = Proxy::new(w.tracker, None).await;
    let socks = apps.settings();
    let http = ProxySettings {
        kind: ProxyKind::Http,
        ..socks.clone()
    };
    let none = ProxySettings::default();
    let same = BuiltinProxy::default();
    let mine = own(&w.proxy.settings());
    let broken = BuiltinProxy {
        port: 0,
        ..mine.clone()
    };
    // Who is asked: the app's proxy, the client's own, or the site itself.
    let (by_app, by_own, by_none, nobody) = ((1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 0));
    for (choice, app, asked) in [
        (&same, &none, by_none),
        (&same, &socks, by_app),
        (&same, &http, nobody),
        (&mine, &none, by_own),
        (&mine, &socks, by_own),
        (&mine, &http, by_own),
        (&direct(), &none, by_none),
        (&direct(), &socks, by_none),
        (&direct(), &http, by_none),
        (&broken, &none, nobody),
        (&broken, &socks, nobody),
        (&broken, &http, nobody),
    ] {
        let count = || {
            (
                apps.targets().len(),
                w.proxy.targets().len(),
                w.tracker_visits.direct(),
            )
        };
        let before = count();
        let svc = w.service(app);
        choose(&svc, choice);
        svc.set_client_secrets(ClientSecrets {
            builtin_proxy_password: PASSWORD.into(),
            ..Default::default()
        });
        svc.set_proxy(app);
        let got = svc
            .torrent_files(&format!("http://{}/show.torrent", w.tracker))
            .await;
        let after = count();
        let what = format!("{choice:?} {app:?} {got:?}");
        assert_eq!(got.is_ok(), asked != nobody, "{what}");
        let now = (after.0 - before.0, after.1 - before.1, after.2 - before.2);
        assert_eq!(now, asked, "{what}");
        // Another client's `.torrent` is the app's business.
        if asked == nobody && app.kind == ProxyKind::Socks5 {
            let mut s = svc.settings();
            s.download.client = ClientKind::QBittorrent;
            svc.set_settings(s);
            let link = format!("http://{}/show.torrent", w.tracker);
            svc.torrent_files(&link).await.unwrap();
            assert_eq!(apps.targets().len(), after.0 + 1);
        }
    }
}

/// A fetch that is under way does not go on the old way either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fetch_starts_over_through_another_proxy() {
    let w = World::new(None).await;
    let (_, torrent) = w.episode(100_000, &w.trackers()).await;
    *lock(&w.torrent) = torrent;
    let svc = w.service(&ProxySettings::default());
    choose(&svc, &BuiltinProxy::default());
    svc.set_proxy(&ProxySettings::default());
    let fetch = || {
        let (svc, link) = (svc.clone(), format!("http://{}/slow.torrent", w.tracker));
        tokio::spawn(async move { svc.torrent_files(&link).await })
    };
    let first = fetch();
    until("asked", || w.tracker_visits.direct() == 1).await;
    choose(&svc, &own(&w.proxy.settings()));
    first.await.unwrap().unwrap();
    assert_eq!(w.tracker_visits.direct(), 1);
    assert_eq!(w.tracker_visits.proxied(), 1);

    choose(&svc, &direct());
    let second = fetch();
    until("asked", || w.tracker_visits.direct() == 2).await;
    let half = BuiltinProxy {
        host: String::new(),
        ..own(&w.proxy.settings())
    };
    choose(&svc, &half);
    let error = second.await.unwrap().unwrap_err();
    assert_eq!(error, "The proxy is incomplete.");
    assert_eq!(w.tracker_visits.direct(), 2);
    assert_eq!(w.tracker_visits.proxied(), 1);
}

/// From the queue to the file, while the app has no proxy: the `.torrent`, its trackers and its
/// peers. A setting that breaks halfway stops all of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_clients_own_proxy_carries_a_whole_download() {
    let w = World::new(Some(("me", PASSWORD))).await;
    let (_, torrent) = w.episode(3_000_000, &w.trackers()).await;
    *lock(&w.torrent) = torrent;
    let good = own(&w.proxy.settings());
    let svc = w.service(&ProxySettings::default());
    svc.set_client_secrets(ClientSecrets {
        builtin_proxy_password: PASSWORD.into(),
        ..Default::default()
    });
    let mut s = svc.settings();
    s.clients.builtin.down_limit_kib = 512;
    s.clients.builtin.seed_ratio_percent = None;
    svc.set_settings(s);
    choose(&svc, &good);
    svc.set_proxy(&ProxySettings::default());
    let mut job = DownloadRequest::from_item(
        &crate::model::TorrentItem {
            title: "Show - 01".into(),
            link: format!("http://{TRACKER}/show.torrent"),
            ..Default::default()
        },
        None,
        None,
        DownloadOrigin::Manual,
    );
    job.client = ClientKind::Builtin;
    job.destination = Some(w.rig.anime());
    svc.db().insert_download(&job, 0).unwrap();
    let run = tokio::spawn({
        let svc = svc.clone();
        async move { svc.run().await }
    });
    let progress = || {
        let all = svc.builtin_transfers().unwrap();
        all.first().map_or(0.0, |t| t.progress)
    };
    until("halfway", || progress() > 0.1).await;
    w.assert_nothing_went_around();

    choose(
        &svc,
        &BuiltinProxy {
            port: 0,
            ..good.clone()
        },
    );
    until("stopped", || {
        svc.builtin_error().as_deref() == Some("The proxy is incomplete.")
    })
    .await;
    let (targets, had) = (w.proxy.targets().len(), progress());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(w.proxy.targets().len(), targets);
    assert!(had < 1.0 && progress() == had);

    choose(&svc, &good);
    until("complete", || progress() == 1.0).await;
    assert_eq!(svc.builtin_error(), None);
    w.assert_complete(3_000_000);
    w.assert_nothing_went_around();
    svc.close().await;
    run.await.unwrap();
    let saved = serde_json::to_string(&svc.settings()).unwrap();
    assert!(!saved.contains(PASSWORD));
}

/// The engine from one choice to the next: no direct connection next to or after a proxy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_download_follows_the_choice() {
    let w = World::new(Some(("me", PASSWORD))).await;
    let (_, torrent) = w.episode(5_000_000, &w.trackers()).await;
    let apps = Proxy::new(w.tracker, None).await;
    let app = apps.settings();
    let mine = own(&w.proxy.settings());
    let way = |choice: &BuiltinProxy| choice.effective(PASSWORD, &app);
    let visits = &w.peer_visits;

    // Without a proxy, although the app has one.
    let c = w.client_with_peer(slow(), &way(&direct()));
    w.add(&c, &torrent).await;
    c.until("halfway", |t| t.progress > 0.05).await;
    assert_eq!((visits.direct(), visits.proxied()), (1, 0));
    assert!(apps.targets().is_empty() && w.proxy.targets().is_empty());

    c.b.set_proxy(&way(&mine));
    until("off", || visits.direct_open.load(Ordering::SeqCst) == 0).await;
    until("through its own", || visits.proxied() > 0).await;
    assert!(apps.targets().is_empty());

    // The app's works, but is not what was chosen.
    let no_password = mine.effective("", &app);
    c.b.set_proxy(&no_password);
    until("blocked", || c.b.engine_error().is_some()).await;
    let targets = w.proxy.targets().len();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(w.proxy.targets().len(), targets);
    assert!(apps.targets().is_empty());

    c.b.set_proxy(&way(&BuiltinProxy::default()));
    until("through the app's", || !apps.targets().is_empty()).await;
    seeding(&c).await;
    assert_eq!(w.proxy.targets().len(), targets);
    assert_eq!(visits.direct(), 1, "no other direct connection");
    assert_eq!(w.tracker_visits.direct(), 0);
    assert!(!visits.mixed.load(Ordering::SeqCst));
    w.assert_complete(5_000_000);
    w.assert_no_udp();
    c.close().await;
}
