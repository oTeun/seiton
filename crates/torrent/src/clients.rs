//! BitTorrent client APIs (section 15): qBittorrent Web API v2 and Transmission RPC over the
//! [`Http`] transport. Calls are serialized per client (cookie / session id).

use crate::model::MediaId;
use crate::net::{BoxFuture, Http, HttpError, HttpRequest, HttpResponse};
use crate::settings::{
    ClientKind, ClientSecrets, ClientSettings, QBittorrentSettings, TransmissionSettings,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    /// Not reachable (not running, wrong host/port).
    #[error("{0}")]
    Unreachable(String),
    #[error("Invalid username or password.")]
    Auth,
    /// The client rejected the request.
    #[error("{0}")]
    Rejected(String),
    #[error("{0}")]
    Other(String),
}

impl ClientError {
    pub fn is_unreachable(&self) -> bool {
        matches!(self, ClientError::Unreachable(_))
    }
}

pub type ClientResult<T> = Result<T, ClientError>;

/// What to add.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddRequest {
    pub magnet: Option<String>,
    pub torrent_file: Option<Vec<u8>>,
    pub filename: String,
    pub destination: Option<PathBuf>,
    /// The anime it is for. Only the built-in client keeps it.
    pub media_id: Option<MediaId>,
    pub paused: bool,
    /// The files are chosen afterwards. The built-in client downloads none until then; the
    /// others start with all of them.
    pub choose_files: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    AlreadyExists,
}

/// Normalized torrent status (`fromQbitTorrentStatus` / `fromTransmissionTorrentStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TorrentStatus {
    Downloading,
    Seeding,
    Paused,
    Stopped,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClientTorrent {
    pub name: String,
    pub hash: String,
    pub size: u64,
    /// 0.0-1.0.
    pub progress: f64,
    pub download_speed: u64,
    pub upload_speed: u64,
    pub eta: i64,
    pub seeds: i64,
    pub status: TorrentStatus,
    /// Why it stopped by itself; resuming tries again.
    pub error: Option<String>,
    pub content_path: String,
    /// Only the built-in client has these.
    #[serde(default)]
    pub preload: Option<PreloadOf>,
}

/// The episode a torrent is fetched for before anybody asked for it (#415).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreloadOf {
    pub media_id: MediaId,
    pub episode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientFile {
    pub index: u32,
    pub path: String,
    pub size: u64,
}

/// A remote BitTorrent client.
pub trait ClientBackend: Send + Sync {
    /// Version string.
    fn test(&self) -> BoxFuture<'_, ClientResult<String>>;
    fn add(&self, req: AddRequest) -> BoxFuture<'_, ClientResult<AddOutcome>>;
    fn exists(&self, hash: String) -> BoxFuture<'_, ClientResult<bool>>;
    fn list(&self) -> BoxFuture<'_, ClientResult<Vec<ClientTorrent>>>;
    fn pause(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>>;
    fn resume(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>>;
    fn remove(&self, hashes: Vec<String>, delete_files: bool) -> BoxFuture<'_, ClientResult<()>>;
    fn files(&self, hash: String) -> BoxFuture<'_, ClientResult<Vec<ClientFile>>>;
    /// Priority 0 = do not download, 1 = normal.
    fn set_file_priority(
        &self,
        hash: String,
        indices: Vec<u32>,
        priority: u8,
    ) -> BoxFuture<'_, ClientResult<()>>;
    /// Display name for messages.
    fn name(&self) -> &'static str;
}

fn base_url(host: &str, port: u16, tls: bool) -> String {
    let (scheme, h) = if let Some(h) = host.strip_prefix("https://") {
        ("https", h)
    } else if let Some(h) = host.strip_prefix("http://") {
        (if tls { "https" } else { "http" }, h)
    } else {
        (if tls { "https" } else { "http" }, host)
    };
    let h = h.trim_end_matches('/');
    let h = if h.is_empty() { "127.0.0.1" } else { h };
    if port == 0 {
        format!("{scheme}://{h}")
    } else {
        format!("{scheme}://{h}:{port}")
    }
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                crate::util::url_encode(k),
                crate::util::url_encode(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

fn unreachable(e: HttpError, what: &str) -> ClientError {
    if e.is_connect() {
        ClientError::Unreachable(what.to_string())
    } else {
        ClientError::Other(e.to_string())
    }
}

// ---- qBittorrent ------------------------------------------------------------------------

pub struct QBittorrent {
    http: Arc<dyn Http>,
    base: String,
    settings: QBittorrentSettings,
    password: String,
    sid: Mutex<Option<String>>,
}

/// qBittorrent state -> status (15.1).
pub fn qbit_status(state: &str) -> TorrentStatus {
    match state {
        "queuedUP" | "stalledUP" | "forcedUP" | "uploading" => TorrentStatus::Seeding,
        "pausedDL" | "stoppedDL" => TorrentStatus::Paused,
        "downloading" | "stalledDL" | "queuedDL" | "metaDL" | "allocating" | "forcedDL" => {
            TorrentStatus::Downloading
        }
        "pausedUP" | "stoppedUP" => TorrentStatus::Stopped,
        // Checking (`checkingUP`, `checkingDL`, `checkingResumeData`), `moving`, `error`,
        // `missingFiles` and unknown states are `Other` so they are never mistaken for an
        // unfinished download.
        _ => TorrentStatus::Other,
    }
}

/// Why qBittorrent stopped a torrent. It keeps the reason to itself.
fn qbit_error(state: &str) -> Option<String> {
    match state {
        "missingFiles" => Some("Files missing".into()),
        "error" => Some("Error".into()),
        _ => None,
    }
}

/// `content_path`; empty while a magnet waits for metadata, then `save_path/name` like
/// Transmission so the Transfers panel can still open the folder (#6).
fn qbit_content_path(t: &Value) -> String {
    match t["content_path"].as_str().unwrap_or_default() {
        "" => {
            let save = t["save_path"].as_str().unwrap_or_default();
            let name = t["name"].as_str().unwrap_or_default();
            if save.is_empty() {
                String::new()
            } else {
                format!("{}/{name}", save.trim_end_matches(['/', '\\']))
            }
        }
        p => p.to_string(),
    }
}

impl QBittorrent {
    pub fn new(http: Arc<dyn Http>, settings: QBittorrentSettings, password: String) -> Self {
        QBittorrent {
            base: format!("{}/api/v2", base_url(&settings.host, settings.port, false)),
            http,
            settings,
            password,
            sid: Mutex::new(None),
        }
    }

    fn unreachable_msg(&self) -> String {
        format!(
            "Could not connect to qBittorrent at {}:{}. Start it and turn on its Web UI.",
            self.settings.host, self.settings.port
        )
    }

    async fn login(&self, sid: &mut Option<String>) -> ClientResult<()> {
        let body = form(&[
            ("username", &self.settings.username),
            ("password", &self.password),
        ]);
        let req = HttpRequest::post(
            format!("{}/auth/login", self.base),
            "application/x-www-form-urlencoded",
            body,
        )
        .header(
            "Referer",
            base_url(&self.settings.host, self.settings.port, false),
        );
        let r = self
            .http
            .send(req)
            .await
            .map_err(|e| unreachable(e, &self.unreachable_msg()))?;
        // A wrong login: 403 or "Fails." (401 from some newer versions and proxies).
        if r.status == 401 || r.status == 403 || r.text().trim() == "Fails." {
            return Err(ClientError::Auth);
        }
        if r.status >= 300 {
            return Err(ClientError::Other(format!(
                "Unexpected response (HTTP {})",
                r.status
            )));
        }
        let cookie = r
            .header("set-cookie")
            .and_then(|c| c.split(';').next())
            .map(str::to_string);
        // D-41: "Ok." without a cookie = authentication bypass for localhost.
        *sid = cookie.or(Some(String::new()));
        Ok(())
    }

    /// Send with the session cookie; re-login once on 403.
    async fn call(
        &self,
        path: &str,
        make: impl Fn(String) -> HttpRequest,
    ) -> ClientResult<HttpResponse> {
        let mut sid = self.sid.lock().await;
        if sid.is_none() {
            self.login(&mut sid).await?;
        }
        for attempt in 0..2 {
            let mut req = make(format!("{}{path}", self.base));
            if let Some(c) = sid.as_ref().filter(|c| !c.is_empty()) {
                req = req.header("Cookie", c.clone());
            }
            let r = self
                .http
                .send(req)
                .await
                .map_err(|e| unreachable(e, &self.unreachable_msg()))?;
            if r.status == 403 && attempt == 0 {
                self.login(&mut sid).await?;
                continue;
            }
            return Ok(r);
        }
        Err(ClientError::Auth)
    }

    async fn post_form(&self, path: &str, pairs: &[(&str, &str)]) -> ClientResult<HttpResponse> {
        let body = form(pairs);
        self.call(path, |u| {
            HttpRequest::post(u, "application/x-www-form-urlencoded", body.clone())
        })
        .await
    }

    async fn get(&self, path: &str) -> ClientResult<HttpResponse> {
        self.call(path, HttpRequest::get).await
    }

    fn check(r: HttpResponse) -> ClientResult<HttpResponse> {
        if r.status >= 400 {
            Err(ClientError::Rejected(format!(
                "Unexpected response (HTTP {})",
                r.status
            )))
        } else {
            Ok(r)
        }
    }

    /// Multipart body for `/torrents/add`.
    pub fn add_body(&self, req: &AddRequest, boundary: &str) -> Vec<u8> {
        let s = &self.settings;
        let mut fields: Vec<(&str, String)> = Vec::new();
        if let Some(m) = &req.magnet {
            fields.push(("urls", m.clone()));
        }
        if let Some(d) = &req.destination {
            fields.push(("savepath", d.to_string_lossy().into_owned()));
            fields.push(("autoTMM", "false".into())); // D-42
        } else if s.auto_tmm {
            fields.push(("autoTMM", "true".into()));
        }
        if !s.category.is_empty() {
            fields.push(("category", s.category.clone()));
        }
        if !s.tags.is_empty() {
            fields.push(("tags", s.tags.clone()));
        }
        if req.paused || s.add_paused {
            fields.push(("paused", "true".into()));
            fields.push(("stopped", "true".into()));
        }
        if s.sequential {
            fields.push(("sequentialDownload", "true".into()));
        }
        let mut b = Vec::new();
        for (k, v) in fields {
            b.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
                )
                .as_bytes(),
            );
        }
        if let Some(t) = &req.torrent_file {
            b.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"{}.torrent\"\r\nContent-Type: application/x-bittorrent\r\n\r\n",
                    crate::util::sanitize_file_name(&req.filename).replace('"', "")
                )
                .as_bytes(),
            );
            b.extend_from_slice(t);
            b.extend_from_slice(b"\r\n");
        }
        b.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        b
    }
}

impl ClientBackend for QBittorrent {
    fn name(&self) -> &'static str {
        "qBittorrent"
    }

    fn test(&self) -> BoxFuture<'_, ClientResult<String>> {
        Box::pin(async move {
            Ok(Self::check(self.get("/app/version").await?)?
                .text()
                .trim()
                .to_string())
        })
    }

    fn add(&self, req: AddRequest) -> BoxFuture<'_, ClientResult<AddOutcome>> {
        Box::pin(async move {
            let boundary = "----SeitonBoundary7MA4YWxkTrZu0gW";
            let body = self.add_body(&req, boundary);
            let ct = format!("multipart/form-data; boundary={boundary}");
            let r = Self::check(
                self.call("/torrents/add", |u| HttpRequest::post(u, &ct, body.clone()))
                    .await?,
            )?;
            if r.text().trim() == "Fails." {
                let hash = req
                    .magnet
                    .as_deref()
                    .and_then(crate::magnet::extract_info_hash)
                    .or_else(|| {
                        req.torrent_file
                            .as_deref()
                            .and_then(crate::magnet::parse_torrent)
                            .map(|m| m.info_hash)
                    });
                if let Some(h) = hash
                    && self.exists(h).await.unwrap_or(false)
                {
                    return Ok(AddOutcome::AlreadyExists);
                }
                return Err(ClientError::Rejected(
                    "qBittorrent rejected the torrent".into(),
                ));
            }
            Ok(AddOutcome::Added)
        })
    }

    fn exists(&self, hash: String) -> BoxFuture<'_, ClientResult<bool>> {
        Box::pin(async move {
            let r = self
                .get(&format!("/torrents/properties?hash={hash}"))
                .await?;
            match r.status {
                200 => Ok(true),
                404 => Ok(false),
                s => Err(ClientError::Other(format!(
                    "Unexpected response (HTTP {s})"
                ))),
            }
        })
    }

    fn list(&self) -> BoxFuture<'_, ClientResult<Vec<ClientTorrent>>> {
        Box::pin(async move {
            let r = Self::check(
                self.get("/torrents/info?filter=all&sort=added_on&reverse=true")
                    .await?,
            )?;
            let v: Vec<Value> = serde_json::from_slice(&r.body).map_err(|e| {
                tracing::warn!("Invalid qBittorrent response JSON: {e}");
                ClientError::Other("Unexpected response from client.".into())
            })?;
            Ok(v.iter()
                .map(|t| ClientTorrent {
                    name: t["name"].as_str().unwrap_or_default().into(),
                    hash: t["hash"].as_str().unwrap_or_default().to_ascii_lowercase(),
                    size: t["size"].as_u64().unwrap_or(0),
                    progress: t["progress"].as_f64().unwrap_or(0.0),
                    download_speed: t["dlspeed"].as_u64().unwrap_or(0),
                    upload_speed: t["upspeed"].as_u64().unwrap_or(0),
                    eta: t["eta"].as_i64().unwrap_or(-1),
                    seeds: t["num_seeds"].as_i64().unwrap_or(0),
                    status: qbit_status(t["state"].as_str().unwrap_or_default()),
                    error: qbit_error(t["state"].as_str().unwrap_or_default()),
                    content_path: qbit_content_path(t),
                    preload: None,
                })
                .collect())
        })
    }

    fn pause(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            let h = hashes.join("|");
            let r = self.post_form("/torrents/pause", &[("hashes", &h)]).await?;
            if r.status >= 400 {
                Self::check(self.post_form("/torrents/stop", &[("hashes", &h)]).await?)?;
            }
            Ok(())
        })
    }

    fn resume(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            let h = hashes.join("|");
            let r = self
                .post_form("/torrents/resume", &[("hashes", &h)])
                .await?;
            if r.status >= 400 {
                Self::check(self.post_form("/torrents/start", &[("hashes", &h)]).await?)?;
            }
            Ok(())
        })
    }

    fn remove(&self, hashes: Vec<String>, delete_files: bool) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            let h = hashes.join("|");
            let d = if delete_files { "true" } else { "false" };
            Self::check(
                self.post_form("/torrents/delete", &[("hashes", &h), ("deleteFiles", d)])
                    .await?,
            )?;
            Ok(())
        })
    }

    fn files(&self, hash: String) -> BoxFuture<'_, ClientResult<Vec<ClientFile>>> {
        Box::pin(async move {
            let r = Self::check(self.get(&format!("/torrents/files?hash={hash}")).await?)?;
            let v: Vec<Value> = serde_json::from_slice(&r.body).map_err(|e| {
                tracing::warn!("Invalid qBittorrent response JSON: {e}");
                ClientError::Other("Unexpected response from client.".into())
            })?;
            Ok(v.iter()
                .enumerate()
                .map(|(i, f)| ClientFile {
                    index: f["index"].as_u64().unwrap_or(i as u64) as u32,
                    path: f["name"].as_str().unwrap_or_default().into(),
                    size: f["size"].as_u64().unwrap_or(0),
                })
                .collect())
        })
    }

    fn set_file_priority(
        &self,
        hash: String,
        indices: Vec<u32>,
        priority: u8,
    ) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            let ids = indices
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join("|");
            let p = priority.to_string();
            Self::check(
                self.post_form(
                    "/torrents/filePrio",
                    &[("hash", &hash), ("id", &ids), ("priority", &p)],
                )
                .await?,
            )?;
            Ok(())
        })
    }
}

// ---- Transmission -----------------------------------------------------------------------

pub struct Transmission {
    http: Arc<dyn Http>,
    url: String,
    settings: TransmissionSettings,
    password: String,
    session: Mutex<Option<String>>,
    /// JSON-RPC 2.0 (U-4): set once `session-get` reports `rpc-version-semver >= 6.0.0`.
    jsonrpc: AtomicBool,
    /// A classic `session-get` succeeded, so `jsonrpc` is known.
    negotiated: AtomicBool,
}

/// Transmission status code -> status (15.2).
pub fn transmission_status(code: i64, finished: bool) -> TorrentStatus {
    match code {
        5 | 6 => TorrentStatus::Seeding,
        0 if finished => TorrentStatus::Stopped,
        0 => TorrentStatus::Paused,
        3 | 4 => TorrentStatus::Downloading,
        _ => TorrentStatus::Other,
    }
}

/// Why Transmission stopped a torrent: its own errors (3), such as missing files or a full disk.
/// 1 and 2 are what a tracker says, and the torrent goes on.
fn transmission_error(t: &Value) -> Option<String> {
    (t["error"].as_i64() == Some(3)).then(|| {
        let text = t["errorString"].as_str().unwrap_or_default().trim();
        if text.is_empty() { "Error" } else { text }.into()
    })
}

const FIELDS: &[&str] = &[
    "id",
    "name",
    "hashString",
    "peersSendingToUs",
    "rateUpload",
    "rateDownload",
    "percentDone",
    "totalSize",
    "eta",
    "status",
    "downloadDir",
    "addedDate",
    "isFinished",
    "error",
    "errorString",
];

impl Transmission {
    pub fn new(http: Arc<dyn Http>, settings: TransmissionSettings, password: String) -> Self {
        Transmission {
            url: format!(
                "{}/transmission/rpc",
                base_url(&settings.host, settings.port, settings.tls)
            ),
            http,
            settings,
            password,
            session: Mutex::new(None),
            jsonrpc: AtomicBool::new(false),
            negotiated: AtomicBool::new(false),
        }
    }

    /// Whether requests use the JSON-RPC 2.0 protocol (Transmission 4.1+, U-4).
    pub fn uses_jsonrpc(&self) -> bool {
        self.jsonrpc.load(Ordering::Relaxed)
    }

    async fn rpc(&self, method: &str, arguments: Value) -> ClientResult<Value> {
        // Negotiate the protocol once per client (U-4, #6): the first call of a fresh client
        // asks `session-get` for `rpc-version-semver` so JSON-RPC 2.0 is used from then on.
        if method != "session-get"
            && !self.negotiated.load(Ordering::Relaxed)
            && let Err(e @ (ClientError::Unreachable(_) | ClientError::Auth)) =
                self.rpc_as("session-get", &json!({}), false).await
        {
            return Err(e);
        }
        let jsonrpc = self.uses_jsonrpc();
        match self.rpc_as(method, &arguments, jsonrpc).await {
            // A JSON-RPC request answered in the classic format: the client was replaced by
            // an older version behind the same address. Fall back and ask again.
            Err(ClientError::Other(e)) if jsonrpc && e == LEGACY_REPLY => {
                self.jsonrpc.store(false, Ordering::Relaxed);
                self.rpc_as(method, &arguments, false).await
            }
            r => r,
        }
    }

    async fn rpc_as(&self, method: &str, arguments: &Value, jsonrpc: bool) -> ClientResult<Value> {
        let body = if jsonrpc {
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "method": snake_case(method),
                "params": jsonrpc_params(arguments),
                "id": 1,
            }))
        } else {
            serde_json::to_vec(&json!({"method": method, "arguments": arguments, "tag": 1}))
        }
        .unwrap_or_default();
        let mut session = self.session.lock().await;
        for _ in 0..2 {
            let mut req = HttpRequest::post(&self.url, "application/json", body.clone());
            if let Some(s) = session.as_ref() {
                req = req.header("X-Transmission-Session-Id", s.clone());
            }
            if !self.settings.username.is_empty() {
                let cred = base64::engine::general_purpose::STANDARD
                    .encode(format!("{}:{}", self.settings.username, self.password));
                req = req.header("Authorization", format!("Basic {cred}"));
            }
            let r = self.http.send(req).await.map_err(|e| {
                unreachable(
                    e,
                    &format!(
                        "Could not connect to Transmission at {}:{}. Start it and enable remote access.",
                        self.settings.host, self.settings.port
                    ),
                )
            })?;
            match r.status {
                409 => {
                    *session = r.header("x-transmission-session-id").map(str::to_string);
                    continue;
                }
                401 => return Err(ClientError::Auth),
                s if s >= 400 => {
                    return Err(ClientError::Other(format!(
                        "Unexpected response (HTTP {s})"
                    )));
                }
                _ => {}
            }
            let v: Value = serde_json::from_slice(&r.body).map_err(|e| {
                tracing::warn!("Invalid Transmission response JSON: {e}");
                ClientError::Other("Unexpected response from client.".into())
            })?;
            if jsonrpc {
                if v.get("jsonrpc").is_none() {
                    return Err(ClientError::Other(LEGACY_REPLY.into()));
                }
                if let Some(e) = v.get("error") {
                    let msg = e["message"]
                        .as_str()
                        .unwrap_or("Request rejected")
                        .to_string();
                    return Err(ClientError::Rejected(msg));
                }
                return match v.get("result") {
                    Some(r) => Ok(legacy_keys(r)),
                    None => Err(ClientError::Other(
                        "Unexpected response from Transmission.".into(),
                    )),
                };
            }
            return match v["result"].as_str() {
                Some("success") => {
                    let args = v["arguments"].clone();
                    if method == "session-get" {
                        let v6 = args["rpc-version-semver"]
                            .as_str()
                            .and_then(|s| s.split('.').next()?.parse::<u32>().ok())
                            .is_some_and(|major| major >= 6);
                        self.jsonrpc.store(v6, Ordering::Relaxed);
                        self.negotiated.store(true, Ordering::Relaxed);
                    }
                    Ok(args)
                }
                Some(e) => Err(ClientError::Rejected(e.to_string())),
                None => Err(ClientError::Other(
                    "Unexpected response from Transmission.".into(),
                )),
            };
        }
        Err(ClientError::Other(
            "Could not establish a session with Transmission.".into(),
        ))
    }
}

/// Internal marker: a JSON-RPC 2.0 request got a classic reply.
const LEGACY_REPLY: &str = "classic RPC reply";

/// `torrent-add` / `hashString` -> `torrent_add` / `hash_string` (JSON-RPC 2.0 names).
fn snake_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c == '-' {
            out.push('_');
        } else if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Classic arguments -> JSON-RPC 2.0 params: snake_case keys and `fields` names.
fn jsonrpc_params(v: &Value) -> Value {
    let Value::Object(m) = v else {
        return v.clone();
    };
    Value::Object(
        m.iter()
            .map(|(k, v)| {
                let v = match (k.as_str(), v) {
                    ("fields", Value::Array(a)) => Value::Array(
                        a.iter()
                            .map(|f| {
                                f.as_str()
                                    .map_or_else(|| f.clone(), |s| json!(snake_case(s)))
                            })
                            .collect(),
                    ),
                    _ => v.clone(),
                };
                (snake_case(k), v)
            })
            .collect(),
    )
}

/// JSON-RPC 2.0 result -> the classic key names the parsers read (`hash_string` ->
/// `hashString`, `torrent_added` -> `torrent-added`).
fn legacy_keys(v: &Value) -> Value {
    fn key(k: &str) -> String {
        if matches!(
            k,
            "torrent_added" | "torrent_duplicate" | "rpc_version" | "rpc_version_semver"
        ) {
            return k.replace('_', "-");
        }
        let mut out = String::with_capacity(k.len());
        let mut up = false;
        for c in k.chars() {
            if c == '_' {
                up = true;
            } else if up {
                out.push(c.to_ascii_uppercase());
                up = false;
            } else {
                out.push(c);
            }
        }
        out
    }
    match v {
        Value::Object(m) => {
            Value::Object(m.iter().map(|(k, v)| (key(k), legacy_keys(v))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(legacy_keys).collect()),
        other => other.clone(),
    }
}

impl ClientBackend for Transmission {
    fn name(&self) -> &'static str {
        "Transmission"
    }

    fn test(&self) -> BoxFuture<'_, ClientResult<String>> {
        Box::pin(async move {
            let a = self.rpc("session-get", json!({})).await?;
            Ok(a["version"].as_str().unwrap_or_default().to_string())
        })
    }

    fn add(&self, req: AddRequest) -> BoxFuture<'_, ClientResult<AddOutcome>> {
        Box::pin(async move {
            let mut args = json!({"paused": req.paused});
            if let Some(t) = &req.torrent_file {
                args["metainfo"] = json!(base64::engine::general_purpose::STANDARD.encode(t));
            } else if let Some(m) = &req.magnet {
                args["filename"] = json!(m);
            }
            if let Some(d) = &req.destination {
                args["download-dir"] = json!(d.to_string_lossy());
            }
            let a = self.rpc("torrent-add", args).await?;
            if a.get("torrent-duplicate").is_some() {
                Ok(AddOutcome::AlreadyExists)
            } else {
                Ok(AddOutcome::Added)
            }
        })
    }

    fn exists(&self, hash: String) -> BoxFuture<'_, ClientResult<bool>> {
        Box::pin(async move {
            let a = self
                .rpc("torrent-get", json!({"fields": ["id"], "ids": [hash]}))
                .await?;
            Ok(a["torrents"].as_array().is_some_and(|t| !t.is_empty()))
        })
    }

    fn list(&self) -> BoxFuture<'_, ClientResult<Vec<ClientTorrent>>> {
        Box::pin(async move {
            let a = self.rpc("torrent-get", json!({ "fields": FIELDS })).await?;
            Ok(a["torrents"]
                .as_array()
                .map(|v| {
                    v.iter()
                        .map(|t| ClientTorrent {
                            name: t["name"].as_str().unwrap_or_default().into(),
                            hash: t["hashString"]
                                .as_str()
                                .unwrap_or_default()
                                .to_ascii_lowercase(),
                            size: t["totalSize"].as_u64().unwrap_or(0),
                            progress: t["percentDone"].as_f64().unwrap_or(0.0),
                            download_speed: t["rateDownload"].as_u64().unwrap_or(0),
                            upload_speed: t["rateUpload"].as_u64().unwrap_or(0),
                            eta: t["eta"].as_i64().unwrap_or(-1),
                            seeds: t["peersSendingToUs"].as_i64().unwrap_or(0),
                            status: transmission_status(
                                t["status"].as_i64().unwrap_or(-1),
                                t["isFinished"].as_bool().unwrap_or(false),
                            ),
                            error: transmission_error(t),
                            content_path: format!(
                                "{}/{}",
                                t["downloadDir"].as_str().unwrap_or_default(),
                                t["name"].as_str().unwrap_or_default()
                            ),
                            preload: None,
                        })
                        .collect()
                })
                .unwrap_or_default())
        })
    }

    fn pause(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            self.rpc("torrent-stop", json!({ "ids": hashes }))
                .await
                .map(|_| ())
        })
    }

    fn resume(&self, hashes: Vec<String>) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            self.rpc("torrent-start", json!({ "ids": hashes }))
                .await
                .map(|_| ())
        })
    }

    fn remove(&self, hashes: Vec<String>, delete_files: bool) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            self.rpc(
                "torrent-remove",
                json!({"ids": hashes, "delete-local-data": delete_files}),
            )
            .await
            .map(|_| ())
        })
    }

    fn files(&self, hash: String) -> BoxFuture<'_, ClientResult<Vec<ClientFile>>> {
        Box::pin(async move {
            let a = self
                .rpc(
                    "torrent-get",
                    json!({"fields": ["files", "fileStats"], "ids": [hash]}),
                )
                .await?;
            Ok(a["torrents"][0]["files"]
                .as_array()
                .map(|v| {
                    v.iter()
                        .enumerate()
                        .map(|(i, f)| ClientFile {
                            index: i as u32,
                            path: f["name"].as_str().unwrap_or_default().into(),
                            size: f["length"].as_u64().unwrap_or(0),
                        })
                        .collect()
                })
                .unwrap_or_default())
        })
    }

    fn set_file_priority(
        &self,
        hash: String,
        indices: Vec<u32>,
        priority: u8,
    ) -> BoxFuture<'_, ClientResult<()>> {
        Box::pin(async move {
            let key = if priority == 0 {
                "files-unwanted"
            } else {
                "files-wanted"
            };
            let mut args = json!({ "ids": [hash] });
            args[key] = json!(indices);
            self.rpc("torrent-set", args).await.map(|_| ())
        })
    }
}

/// What a cached client was built from; any change builds a new client.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CacheKey {
    QBittorrent(QBittorrentSettings, String),
    Transmission(TransmissionSettings, String),
}

/// One API client per kind, kept while its settings and password stay the same (#6), so the
/// qBittorrent cookie, the Transmission session id and the negotiated JSON-RPC 2.0 protocol
/// survive between calls instead of being set up again for every request.
#[derive(Default)]
pub struct ClientCache {
    slots: std::sync::Mutex<Vec<(CacheKey, Arc<dyn ClientBackend>)>>,
}

impl ClientCache {
    /// The client for `kind` (`None` for the external application, and for the built-in client,
    /// which the service owns), built on first use and
    /// rebuilt when its settings or password change.
    pub fn get(
        &self,
        http: &Arc<dyn Http>,
        kind: ClientKind,
        clients: &ClientSettings,
        secrets: &ClientSecrets,
    ) -> Option<Arc<dyn ClientBackend>> {
        let key = match kind {
            ClientKind::Builtin | ClientKind::External => return None,
            ClientKind::QBittorrent => CacheKey::QBittorrent(
                clients.qbittorrent.clone(),
                secrets.qbittorrent_password.clone(),
            ),
            ClientKind::Transmission => CacheKey::Transmission(
                clients.transmission.clone(),
                secrets.transmission_password.clone(),
            ),
        };
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        let same_kind = |k: &CacheKey| std::mem::discriminant(k) == std::mem::discriminant(&key);
        if let Some((_, c)) = slots.iter().find(|(k, _)| *k == key) {
            return Some(c.clone());
        }
        let client: Arc<dyn ClientBackend> = match &key {
            CacheKey::QBittorrent(s, p) => {
                Arc::new(QBittorrent::new(http.clone(), s.clone(), p.clone()))
            }
            CacheKey::Transmission(s, p) => {
                Arc::new(Transmission::new(http.clone(), s.clone(), p.clone()))
            }
        };
        slots.retain(|(k, _)| !same_kind(k));
        slots.push((key, client.clone()));
        Some(client)
    }
}

/// Process name of a client executable for "is it running" checks.
pub fn process_name(kind: crate::settings::ClientKind) -> &'static str {
    match (kind, cfg!(windows)) {
        (crate::settings::ClientKind::QBittorrent, true) => "qbittorrent.exe",
        (crate::settings::ClientKind::QBittorrent, false) => "qbittorrent",
        (crate::settings::ClientKind::Transmission, true) => "transmission-qt.exe",
        (crate::settings::ClientKind::Transmission, false) => "transmission-qt",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fake::{FakeHttp, resp};

    fn qbit(http: Arc<FakeHttp>) -> QBittorrent {
        QBittorrent::new(
            http,
            QBittorrentSettings {
                username: "u".into(),
                category: "anime".into(),
                tags: "a,b".into(),
                ..Default::default()
            },
            "p".into(),
        )
    }

    #[tokio::test]
    async fn qbittorrent_flow() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[("Set-Cookie", "SID=x; path=/")], "Ok."));
        http.push(resp(403, &[], ""));
        http.push(resp(200, &[("Set-Cookie", "SID=y")], "Ok."));
        http.push(resp(200, &[], "v4.6.5"));
        let q = qbit(http.clone());
        assert_eq!(q.test().await.unwrap(), "v4.6.5");
        let reqs = http.requests();
        assert_eq!(reqs.len(), 4);
        assert!(
            reqs[3]
                .headers
                .iter()
                .any(|(k, v)| k == "Cookie" && v == "SID=y")
        );

        http.push(resp(200, &[], "Ok."));
        let out = q
            .add(AddRequest {
                magnet: Some("magnet:?xt=urn:btih:abc".into()),
                destination: Some("D:/A".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(out, AddOutcome::Added);
        let body = String::from_utf8(http.requests()[4].body.clone().unwrap()).unwrap();
        for f in [
            "name=\"urls\"",
            "name=\"savepath\"",
            "name=\"autoTMM\"\r\n\r\nfalse",
            "name=\"category\"",
            "name=\"tags\"",
        ] {
            assert!(body.contains(f), "{f}");
        }
        http.push(resp(404, &[], ""));
        assert!(!q.exists("h".into()).await.unwrap());
        assert_eq!(qbit_status("stalledUP"), TorrentStatus::Seeding);
        assert_eq!(qbit_status("stoppedDL"), TorrentStatus::Paused);
        assert_eq!(qbit_status("metaDL"), TorrentStatus::Downloading);
        assert_eq!(qbit_status("pausedUP"), TorrentStatus::Stopped);
        assert_eq!(qbit_status("error"), TorrentStatus::Other);
        assert_eq!(qbit_status("checkingDL"), TorrentStatus::Other);
        assert_eq!(qbit_status("checkingUP"), TorrentStatus::Other);
        assert_eq!(qbit_status("checkingResumeData"), TorrentStatus::Other);
        assert_eq!(qbit_status("moving"), TorrentStatus::Other);

        http.push(resp(200, &[], ""));
        q.set_file_priority("h".into(), vec![0, 2, 5], 0)
            .await
            .unwrap();
        let body =
            String::from_utf8(http.requests().last().unwrap().body.clone().unwrap()).unwrap();
        assert_eq!(body, "hash=h&id=0%7C2%7C5&priority=0");
    }

    #[tokio::test]
    async fn qbittorrent_errors() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[], "Fails."));
        assert_eq!(qbit(http.clone()).test().await, Err(ClientError::Auth));
        let http = Arc::new(FakeHttp::default());
        let e = qbit(http).test().await.unwrap_err();
        assert!(e.is_unreachable());
        assert!(e.to_string().contains("turn on its Web UI"));
    }

    #[tokio::test]
    async fn qbittorrent_says_what_stopped() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[("Set-Cookie", "SID=1")], "Ok."));
        http.push(resp(
            200,
            &[],
            r#"[{"hash":"a","state":"missingFiles"},{"hash":"b","state":"error"},{"hash":"c","state":"stalledDL"}]"#,
        ));
        let list = qbit(http).list().await.unwrap();
        let errors: Vec<_> = list.iter().map(|t| t.error.as_deref()).collect();
        assert_eq!(errors, [Some("Files missing"), Some("Error"), None]);
    }

    #[tokio::test]
    async fn transmission_flow() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(409, &[("X-Transmission-Session-Id", "abc")], ""));
        http.push(resp(
            200,
            &[],
            r#"{"result":"success","arguments":{"version":"4.0.5"}}"#,
        ));
        http.push(resp(
            200,
            &[],
            r#"{"result":"success","arguments":{"torrent-duplicate":{}}}"#,
        ));
        let t = Transmission::new(
            http.clone(),
            TransmissionSettings {
                username: "u".into(),
                ..Default::default()
            },
            "p".into(),
        );
        assert_eq!(t.test().await.unwrap(), "4.0.5");
        let reqs = http.requests();
        assert!(
            reqs[1]
                .headers
                .iter()
                .any(|(k, v)| k == "X-Transmission-Session-Id" && v == "abc")
        );
        assert!(reqs[1].headers.iter().any(|(k, _)| k == "Authorization"));
        assert_eq!(
            t.add(AddRequest {
                magnet: Some("m".into()),
                ..Default::default()
            })
            .await
            .unwrap(),
            AddOutcome::AlreadyExists
        );
        http.push(resp(401, &[], ""));
        assert_eq!(t.test().await, Err(ClientError::Auth));
        assert_eq!(transmission_status(6, false), TorrentStatus::Seeding);
        assert_eq!(transmission_status(0, true), TorrentStatus::Stopped);
        assert_eq!(transmission_status(0, false), TorrentStatus::Paused);
        assert_eq!(transmission_status(4, false), TorrentStatus::Downloading);
        assert_eq!(transmission_status(2, false), TorrentStatus::Other);
        assert_eq!(base_url("https://box", 0, false), "https://box");
    }

    #[tokio::test]
    async fn transmission_jsonrpc_after_semver_6() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(
            200,
            &[],
            r#"{"result":"success","arguments":{"version":"4.1.0","rpc-version-semver":"6.0.0"}}"#,
        ));
        http.push(resp(
            200,
            &[],
            r#"{"jsonrpc":"2.0","result":{"torrents":[{"name":"A","hash_string":"AB","percent_done":0.5,"is_finished":false,"status":4,"download_dir":"D"}]},"id":1}"#,
        ));
        http.push(resp(
            200,
            &[],
            r#"{"jsonrpc":"2.0","error":{"code":1,"message":"nope"},"id":1}"#,
        ));
        let t = Transmission::new(http.clone(), TransmissionSettings::default(), String::new());
        assert_eq!(t.test().await.unwrap(), "4.1.0");
        assert!(t.uses_jsonrpc());
        let list = t.list().await.unwrap();
        assert_eq!(list[0].hash, "ab");
        assert_eq!(list[0].status, TorrentStatus::Downloading);
        assert_eq!(list[0].content_path, "D/A");
        let body: Value =
            serde_json::from_slice(http.requests()[1].body.as_ref().unwrap()).unwrap();
        assert_eq!(body["method"], "torrent_get");
        assert_eq!(body["jsonrpc"], "2.0");
        assert!(
            body["params"]["fields"]
                .as_array()
                .unwrap()
                .contains(&json!("hash_string"))
        );
        assert_eq!(
            t.pause(vec!["ab".into()]).await,
            Err(ClientError::Rejected("nope".into()))
        );
        assert_eq!(snake_case("delete-local-data"), "delete_local_data");
        assert_eq!(snake_case("peersSendingToUs"), "peers_sending_to_us");
    }

    #[tokio::test]
    async fn only_a_local_error_stops_a_transmission_torrent() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[], SESSION_V6));
        http.push(resp(
            200,
            &[],
            r#"{"jsonrpc":"2.0","result":{"torrents":[{"error":0,"error_string":""},{"error":1,"error_string":"tracker warning"},{"error":2,"error_string":"tracker error"},{"error":3,"error_string":"No data found!"},{"error":3,"error_string":""}]},"id":1}"#,
        ));
        let t = Transmission::new(http.clone(), TransmissionSettings::default(), String::new());
        let list = t.list().await.unwrap();
        let errors: Vec<_> = list.iter().map(|t| t.error.as_deref()).collect();
        assert_eq!(
            errors,
            [None, None, None, Some("No data found!"), Some("Error")]
        );
        let body: Value =
            serde_json::from_slice(http.requests()[1].body.as_ref().unwrap()).unwrap();
        let fields = body["params"]["fields"].as_array().unwrap();
        assert!(fields.contains(&json!("error")) && fields.contains(&json!("error_string")));
    }

    #[test]
    fn qbittorrent_content_path_of_a_magnet_without_metadata() {
        let t = json!({"name": "Show", "save_path": "/dl/", "content_path": ""});
        assert_eq!(qbit_content_path(&t), "/dl/Show");
        let t = json!({"name": "Show", "save_path": "/dl", "content_path": "/dl/Show/a.mkv"});
        assert_eq!(qbit_content_path(&t), "/dl/Show/a.mkv");
        assert_eq!(qbit_content_path(&json!({"name": "Show"})), "");
    }

    const SESSION_V6: &str =
        r#"{"result":"success","arguments":{"version":"4.1.0","rpc-version-semver":"6.0.0"}}"#;
    const LIST_V6: &str = r#"{"jsonrpc":"2.0","result":{"torrents":[]},"id":1}"#;

    #[tokio::test]
    async fn transmission_negotiates_before_the_first_call() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[], SESSION_V6));
        http.push(resp(200, &[], LIST_V6));
        http.push(resp(200, &[], LIST_V6));
        let t = Transmission::new(http.clone(), TransmissionSettings::default(), String::new());
        assert!(t.list().await.unwrap().is_empty());
        assert!(t.list().await.unwrap().is_empty());
        let methods: Vec<Value> = http
            .requests()
            .iter()
            .map(|r| {
                serde_json::from_slice::<Value>(r.body.as_ref().unwrap()).unwrap()["method"].clone()
            })
            .collect();
        assert_eq!(
            methods,
            [
                json!("session-get"),
                json!("torrent_get"),
                json!("torrent_get")
            ]
        );
    }

    #[tokio::test]
    async fn transmission_falls_back_after_a_classic_reply() {
        let http = Arc::new(FakeHttp::default());
        http.push(resp(200, &[], SESSION_V6));
        // The client was replaced by an older Transmission behind the same port.
        http.push(resp(
            200,
            &[],
            r#"{"result":"method name not recognized","arguments":{}}"#,
        ));
        http.push(resp(
            200,
            &[],
            r#"{"result":"success","arguments":{"torrents":[]}}"#,
        ));
        let t = Transmission::new(http.clone(), TransmissionSettings::default(), String::new());
        t.test().await.unwrap();
        assert!(t.uses_jsonrpc());
        assert!(t.list().await.unwrap().is_empty());
        assert!(!t.uses_jsonrpc());
        let last: Value =
            serde_json::from_slice(http.requests()[2].body.as_ref().unwrap()).unwrap();
        assert_eq!(last["method"], "torrent-get");
    }

    #[tokio::test]
    async fn transmission_unreachable_skips_the_call() {
        let http = Arc::new(FakeHttp::default());
        let t = Transmission::new(http.clone(), TransmissionSettings::default(), String::new());
        assert!(t.list().await.unwrap_err().is_unreachable());
        assert_eq!(http.requests().len(), 1);
    }

    #[test]
    fn cache_keeps_a_client_per_settings() {
        let http: Arc<dyn Http> = Arc::new(FakeHttp::default());
        let cache = ClientCache::default();
        let mut clients = ClientSettings::default();
        let mut secrets = ClientSecrets::default();
        let get = |k, c: &ClientSettings, s: &ClientSecrets| cache.get(&http, k, c, s).unwrap();
        assert!(
            cache
                .get(&http, ClientKind::External, &clients, &secrets)
                .is_none()
        );

        let q1 = get(ClientKind::QBittorrent, &clients, &secrets);
        let t1 = get(ClientKind::Transmission, &clients, &secrets);
        assert_eq!(q1.name(), "qBittorrent");
        assert_eq!(t1.name(), "Transmission");
        // Same settings: the same client (and its session / protocol) for both kinds.
        assert!(Arc::ptr_eq(
            &q1,
            &get(ClientKind::QBittorrent, &clients, &secrets)
        ));
        assert!(Arc::ptr_eq(
            &t1,
            &get(ClientKind::Transmission, &clients, &secrets)
        ));

        // A changed password or setting builds a new client of that kind only.
        secrets.transmission_password = "new".into();
        let t2 = get(ClientKind::Transmission, &clients, &secrets);
        assert!(!Arc::ptr_eq(&t1, &t2));
        assert!(Arc::ptr_eq(
            &q1,
            &get(ClientKind::QBittorrent, &clients, &secrets)
        ));
        clients.qbittorrent.port = 8081;
        let q2 = get(ClientKind::QBittorrent, &clients, &secrets);
        assert!(!Arc::ptr_eq(&q1, &q2));
        assert!(Arc::ptr_eq(
            &t2,
            &get(ClientKind::Transmission, &clients, &secrets)
        ));
        // Going back to the old settings does not resurrect the old client.
        clients.qbittorrent.port = 8080;
        assert!(!Arc::ptr_eq(
            &q1,
            &get(ClientKind::QBittorrent, &clients, &secrets)
        ));
        assert_eq!(cache.slots.lock().unwrap().len(), 2);
    }
}
