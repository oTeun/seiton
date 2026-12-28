//! Live checks of the qBittorrent and Transmission APIs against real clients (#6). Not run by
//! default, and each test is skipped unless its client is configured:
//!
//! ```sh
//! SEITON_LIVE_QBITTORRENT=127.0.0.1:8080 SEITON_LIVE_QBITTORRENT_USER=admin \
//! SEITON_LIVE_QBITTORRENT_PASS=... \
//! SEITON_LIVE_TRANSMISSION=127.0.0.1:9091 SEITON_LIVE_TRANSMISSION_USER=admin \
//! SEITON_LIVE_TRANSMISSION_PASS=... \
//! cargo test -p seiton-torrent --test clients_live -- --ignored --nocapture --test-threads 1
//! ```
//!
//! `scripts/torrent_clients_live.sh` starts throwaway `qbittorrent-nox` and
//! `transmission-daemon` instances on loopback and runs this. The torrents are made up on the
//! spot (a few KB, no trackers, no peers), so nothing is downloaded; everything added is removed
//! again. `SEITON_LIVE_SAVE_DIR` sets the save folder (default: a temp folder, which only works
//! when the client runs on this machine).

use seiton_store::Store;
use seiton_torrent::clients::{AddOutcome, AddRequest, ClientBackend, ClientCache, TorrentStatus};
use seiton_torrent::download::{DownloadState, FileSelection};
use seiton_torrent::model::TorrentItem;
use seiton_torrent::net::{BoxFuture, Http, HttpError, HttpRequest, HttpResponse};
use seiton_torrent::search::{ProviderTorrent, TorrentPreview};
use seiton_torrent::service::{ServiceConfig, SystemClock, TransferAction};
use seiton_torrent::settings::ClientSettings;
use seiton_torrent::{ClientKind, ClientSecrets, ReqwestHttp, SystemLauncher, TorrentService};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
struct Live {
    kind: ClientKind,
    host: String,
    port: u16,
    user: String,
    pass: String,
}

impl Live {
    /// `SEITON_LIVE_<NAME>=host:port` plus `_USER` / `_PASS`.
    fn from_env(kind: ClientKind, name: &str) -> Option<Live> {
        let addr = std::env::var(format!("SEITON_LIVE_{name}")).ok()?;
        let (host, port) = addr
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("SEITON_LIVE_{name} must be host:port"));
        let var = |k: &str| std::env::var(format!("SEITON_LIVE_{name}_{k}")).unwrap_or_default();
        Some(Live {
            kind,
            host: host.into(),
            port: port.parse().expect("port"),
            user: var("USER"),
            pass: var("PASS"),
        })
    }

    fn settings(&self) -> (ClientSettings, ClientSecrets) {
        let mut c = ClientSettings::default();
        let mut s = ClientSecrets::default();
        match self.kind {
            ClientKind::QBittorrent => {
                c.qbittorrent.host = self.host.clone();
                c.qbittorrent.port = self.port;
                c.qbittorrent.username = self.user.clone();
                s.qbittorrent_password = self.pass.clone();
            }
            _ => {
                c.transmission.host = self.host.clone();
                c.transmission.port = self.port;
                c.transmission.username = self.user.clone();
                s.transmission_password = self.pass.clone();
            }
        }
        (c, s)
    }

    fn client(&self) -> Arc<dyn ClientBackend> {
        let (c, s) = self.settings();
        let http: Arc<dyn Http> = Arc::new(ReqwestHttp::local().unwrap());
        ClientCache::default()
            .get(&http, self.kind, &c, &s)
            .unwrap()
    }
}

// ---- made-up torrents ----------------------------------------------------------------------

fn bstr(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(format!("{}:", s.len()).as_bytes());
    out.extend_from_slice(s);
}

/// A multi-file `.torrent` (no announce) with `size` bytes per file; returns (bytes, hash).
fn make_torrent(name: &str, files: &[&str], size: usize) -> (Vec<u8>, String) {
    const PIECE: usize = 16384;
    let data: Vec<u8> = (0..files.len() * size).map(|i| (i % 251) as u8).collect();
    let mut pieces = Vec::new();
    for chunk in data.chunks(PIECE) {
        pieces.extend_from_slice(&sha1_smol::Sha1::from(chunk).digest().bytes());
    }
    let mut info = b"d5:filesl".to_vec();
    for f in files {
        info.extend_from_slice(format!("d6:lengthi{size}e4:pathl").as_bytes());
        bstr(&mut info, f.as_bytes());
        info.extend_from_slice(b"ee");
    }
    info.extend_from_slice(b"e4:name");
    bstr(&mut info, name.as_bytes());
    info.extend_from_slice(format!("12:piece lengthi{PIECE}e6:pieces").as_bytes());
    bstr(&mut info, &pieces);
    info.push(b'e');
    let hash = sha1_smol::Sha1::from(&info).digest().to_string();
    let mut t = b"d10:created by6:Seiton4:info".to_vec();
    t.extend_from_slice(&info);
    t.push(b'e');
    (t, hash)
}

/// Serves the made-up `.torrent` files to the service ("the feed host").
#[derive(Default)]
struct TorrentHost(std::sync::Mutex<HashMap<String, Vec<u8>>>);

impl Http for TorrentHost {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        let body = self.0.lock().unwrap().get(&req.url).cloned();
        Box::pin(async move {
            Ok(match body {
                Some(body) => HttpResponse {
                    status: 200,
                    headers: vec![("content-type".into(), "application/x-bittorrent".into())],
                    body,
                },
                None => HttpResponse {
                    status: 404,
                    ..Default::default()
                },
            })
        })
    }
}

/// A search result. `.torrent` items carry no info hash: with a hash the service hands API
/// clients a magnet (14.2), which never gets its metadata here because there are no peers.
fn item(title: &str, link: &str, hash: &str) -> TorrentPreview {
    let magnet = link.starts_with("magnet:");
    let torrent = ProviderTorrent::from_item(&TorrentItem {
        key: hash.into(),
        source_id: "live".into(),
        title: title.into(),
        link: link.into(),
        magnet: magnet.then(|| link.into()),
        info_hash: magnet.then(|| hash.into()),
        ..Default::default()
    });
    TorrentPreview {
        torrent,
        episode: None,
        range: None,
        episodes: Vec::new(),
    }
}

// ---- raw checks the client trait does not expose -------------------------------------------

/// Indices of the files the client will download.
async fn wanted_files(live: &Live, hash: &str) -> Vec<u32> {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{}:{}", live.host, live.port);
    match live.kind {
        ClientKind::QBittorrent => {
            let r = http
                .post(format!("{base}/api/v2/auth/login"))
                .header("Referer", &base)
                .form(&[("username", &live.user), ("password", &live.pass)])
                .send()
                .await
                .unwrap();
            let cookie = r
                .headers()
                .get("set-cookie")
                .and_then(|c| c.to_str().ok())
                .and_then(|c| c.split(';').next())
                .unwrap_or_default()
                .to_string();
            let files: Vec<Value> = http
                .get(format!("{base}/api/v2/torrents/files?hash={hash}"))
                .header("Cookie", cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            files
                .iter()
                .filter(|f| f["priority"].as_i64().unwrap_or(0) > 0)
                .map(|f| f["index"].as_u64().unwrap() as u32)
                .collect()
        }
        _ => {
            let url = format!("{base}/transmission/rpc");
            let body = json!({"method": "torrent-get", "arguments": {"fields": ["fileStats"], "ids": [hash]}});
            let mut session = String::new();
            for _ in 0..2 {
                let r = http
                    .post(&url)
                    .basic_auth(&live.user, Some(&live.pass))
                    .header("X-Transmission-Session-Id", &session)
                    .json(&body)
                    .send()
                    .await
                    .unwrap();
                if r.status() == 409 {
                    session = r.headers()["x-transmission-session-id"]
                        .to_str()
                        .unwrap()
                        .into();
                    continue;
                }
                let v: Value = r.json().await.unwrap();
                return v["arguments"]["torrents"][0]["fileStats"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f["wanted"].as_bool() == Some(true))
                    .map(|(i, _)| i as u32)
                    .collect();
            }
            panic!("no Transmission session")
        }
    }
}

// ---- the checks ----------------------------------------------------------------------------

fn service(live: &Live, host: Arc<TorrentHost>, data: &Path) -> TorrentService {
    let (svc, _rx) = TorrentService::new(
        Store::open_in_memory().unwrap(),
        host,
        Arc::new(ReqwestHttp::local().unwrap()),
        Arc::new(SystemLauncher),
        Arc::new(SystemClock),
        ServiceConfig {
            data_dir: data.to_path_buf(),
            ..Default::default()
        },
    )
    .unwrap();
    configure(&svc, live);
    svc
}

fn configure(svc: &TorrentService, live: &Live) {
    let (clients, secrets) = live.settings();
    let mut s = svc.settings();
    s.download.client = live.kind;
    s.clients = clients;
    svc.set_settings(s);
    svc.set_client_secrets(secrets);
}

async fn wait_for<F: std::future::Future<Output = bool>>(what: &str, mut f: impl FnMut() -> F) {
    for _ in 0..60 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Runs the queued download jobs and returns the last job's error, if any.
async fn run_jobs(svc: &TorrentService) -> Vec<Option<String>> {
    svc.tick().await;
    // A job that waits for its file list is looked at again on later passes (#256).
    while svc
        .downloads()
        .iter()
        .any(|d| d.state == DownloadState::AwaitingFiles)
    {
        tokio::time::sleep(Duration::from_secs(1)).await;
        svc.tick().await;
    }
    svc.downloads().into_iter().map(|d| d.last_error).collect()
}

async fn status_of(svc: &TorrentService, kind: ClientKind, hash: &str) -> Option<TorrentStatus> {
    svc.transfers(kind)
        .await
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|t| t.hash == hash)
        .map(|t| t.status)
}

async fn check_client(live: Live) {
    let unique = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    );
    let data = tempfile::tempdir().unwrap();
    let save: PathBuf = match std::env::var("SEITON_LIVE_SAVE_DIR") {
        Ok(d) => PathBuf::from(d).join(format!("seiton-live-{unique}")),
        Err(_) => data.path().join("downloads"),
    };
    let host = Arc::new(TorrentHost::default());
    let svc = service(&live, host.clone(), data.path());

    // Settings > Torrents > Test connection: version, wrong password, wrong port.
    let version = svc.test_client(live.kind).await.expect("test connection");
    println!("{:?} {version}", live.kind);
    assert!(!version.is_empty());
    let wrong_pass = Live {
        pass: format!("{}-wrong", live.pass),
        ..live.clone()
    };
    configure(&svc, &wrong_pass);
    assert_eq!(
        svc.test_client(live.kind).await,
        Err("Invalid username or password.".into())
    );
    let wrong_port = Live {
        port: 1,
        ..live.clone()
    };
    configure(&svc, &wrong_port);
    let e = svc.test_client(live.kind).await.unwrap_err();
    assert!(e.contains("Could not connect"), "{e}");
    configure(&svc, &live);
    assert_eq!(svc.test_client(live.kind).await, Ok(version));

    // Smart select (batch for episode 2) through the download queue, with a save path.
    let files = [
        "[Seiton] Live Show - 01.mkv",
        "[Seiton] Live Show - 02.mkv",
        "[Seiton] Live Show - 03.mkv",
        "readme.txt",
    ];
    let smart_name = format!("Seiton Live Smart {unique}");
    let (smart, smart_hash) = make_torrent(&smart_name, &files, 3000);
    let smart_link = format!("https://torrents.invalid/{smart_hash}.torrent");
    host.0.lock().unwrap().insert(smart_link.clone(), smart);
    svc.download_results_checked(
        &[item(&smart_name, &smart_link, &smart_hash)],
        None,
        Some(save.clone()),
        Some(FileSelection::Episodes(vec![2])),
        None,
        false,
        true,
    );
    assert_eq!(run_jobs(&svc).await, [None]);
    assert_eq!(wanted_files(&live, &smart_hash).await, [1]);

    // "Select files...": the dialog's indices come from the .torrent, the client must agree.
    let pick_name = format!("Seiton Live Pick {unique}");
    let (pick, pick_hash) = make_torrent(&pick_name, &files, 2000);
    let pick_link = format!("https://torrents.invalid/{pick_hash}.torrent");
    host.0.lock().unwrap().insert(pick_link.clone(), pick);
    let listed = svc.torrent_files(&pick_link).await.unwrap();
    assert_eq!(listed.len(), 4);
    let deselect: Vec<u32> = listed
        .iter()
        .filter(|f| f.path.ends_with("01.mkv") || f.path.ends_with("readme.txt"))
        .map(|f| f.index)
        .collect();
    svc.download_results_checked(
        &[item(&pick_name, &pick_link, &pick_hash)],
        None,
        Some(save.clone()),
        Some(FileSelection::Deselect(deselect)),
        None,
        false,
        true,
    );
    assert_eq!(run_jobs(&svc).await, [None, None]);
    let names: Vec<String> = {
        let client = live.client();
        let all = client.files(pick_hash.clone()).await.unwrap();
        let wanted = wanted_files(&live, &pick_hash).await;
        all.into_iter()
            .filter(|f| wanted.contains(&f.index))
            .map(|f| f.path)
            .collect()
    };
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names
            .iter()
            .all(|n| n.ends_with("02.mkv") || n.ends_with("03.mkv"))
    );

    // A magnet (no peers, so it stays at "downloading metadata").
    let magnet_hash = sha1_smol::Sha1::from(format!("seiton-live-magnet-{unique}"))
        .digest()
        .to_string();
    let magnet = format!("magnet:?xt=urn:btih:{magnet_hash}&dn=Seiton%20Live%20Magnet");
    svc.download_results_checked(
        &[item("Seiton Live Magnet", &magnet, &magnet_hash)],
        None,
        Some(save.clone()),
        None,
        None,
        false,
        true,
    );
    assert_eq!(run_jobs(&svc).await, [None, None, None]);

    // Adding again: the client reports the duplicate.
    let client = live.client();
    for hash in [&smart_hash, &pick_hash, &magnet_hash] {
        assert!(client.exists(hash.clone()).await.unwrap(), "{hash}");
    }
    assert!(!client.exists("0".repeat(40)).await.unwrap());
    let again = client
        .add(AddRequest {
            magnet: Some(magnet.clone()),
            filename: "Seiton Live Magnet".into(),
            ..Default::default()
        })
        .await;
    assert_eq!(again, Ok(AddOutcome::AlreadyExists));
    let again = client
        .add(AddRequest {
            torrent_file: Some(make_torrent(&smart_name, &files, 3000).0),
            filename: smart_name.clone(),
            ..Default::default()
        })
        .await;
    assert_eq!(again, Ok(AddOutcome::AlreadyExists));

    // Transfers list: names and save path.
    let list = svc.transfers(live.kind).await.unwrap().unwrap();
    for (hash, name) in [(&smart_hash, &smart_name), (&pick_hash, &pick_name)] {
        let t = list.iter().find(|t| &t.hash == hash).expect("listed");
        assert_eq!(&t.name, name);
        assert_eq!(
            Path::new(&t.content_path),
            save.join(name),
            "{}",
            t.content_path
        );
        assert_eq!(t.size, 4 * if hash == &smart_hash { 3000 } else { 2000 });
    }
    let m = list.iter().find(|t| t.hash == magnet_hash).expect("magnet");
    assert!(
        Path::new(&m.content_path).starts_with(&save),
        "{}",
        m.content_path
    );

    // Transfers panel: pause, resume, remove.
    svc.transfer_action(live.kind, vec![smart_hash.clone()], TransferAction::Pause)
        .await
        .unwrap();
    wait_for("paused", || async {
        status_of(&svc, live.kind, &smart_hash).await == Some(TorrentStatus::Paused)
    })
    .await;
    svc.transfer_action(live.kind, vec![smart_hash.clone()], TransferAction::Resume)
        .await
        .unwrap();
    wait_for("resumed", || async {
        status_of(&svc, live.kind, &smart_hash).await == Some(TorrentStatus::Downloading)
    })
    .await;
    for hash in [&smart_hash, &pick_hash, &magnet_hash] {
        svc.transfer_action(live.kind, vec![hash.clone()], TransferAction::Remove)
            .await
            .unwrap();
    }
    wait_for("removed", || async {
        let list = svc.transfers(live.kind).await.unwrap().unwrap();
        ![&smart_hash, &pick_hash, &magnet_hash]
            .iter()
            .any(|h| list.iter().any(|t| &&t.hash == h))
    })
    .await;
    assert!(!client.exists(smart_hash.clone()).await.unwrap());

    if std::env::var("SEITON_LIVE_SAVE_DIR").is_ok() {
        let _ = std::fs::remove_dir_all(&save);
    }
}

#[tokio::test]
#[ignore = "needs a running qBittorrent (SEITON_LIVE_QBITTORRENT)"]
async fn qbittorrent_live() {
    match Live::from_env(ClientKind::QBittorrent, "QBITTORRENT") {
        Some(live) => check_client(live).await,
        None => println!("skipped: SEITON_LIVE_QBITTORRENT is not set"),
    }
}

#[tokio::test]
#[ignore = "needs a running Transmission (SEITON_LIVE_TRANSMISSION)"]
async fn transmission_live() {
    match Live::from_env(ClientKind::Transmission, "TRANSMISSION") {
        Some(live) => check_client(live).await,
        None => println!("skipped: SEITON_LIVE_TRANSMISSION is not set"),
    }
}
