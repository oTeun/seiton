//! BitTorrent client APIs (section 15): qBittorrent Web API v2 and Transmission RPC over the
//! [`Http`] transport. Calls are serialized per client (cookie / session id).

use crate::net::{BoxFuture, Http, HttpError, HttpRequest, HttpResponse};
use crate::settings::{QBittorrentSettings, TransmissionSettings};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClientError {
    /// Not reachable (not running, wrong host/port).
    #[error("{0}")]
    Unreachable(String),
    #[error("invalid username or password")]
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
    pub paused: bool,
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
    pub content_path: String,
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
        "queuedUP" | "stalledUP" | "forcedUP" | "checkingUP" | "uploading" => {
            TorrentStatus::Seeding
        }
        "pausedDL" | "stoppedDL" => TorrentStatus::Paused,
        "downloading" | "checkingDL" | "stalledDL" | "queuedDL" | "metaDL" | "allocating"
        | "forcedDL" => TorrentStatus::Downloading,
        "pausedUP" | "stoppedUP" => TorrentStatus::Stopped,
        _ => TorrentStatus::Other,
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
            "Could not connect to qBittorrent at {}:{}. Start qBittorrent and turn on its Web UI \
             (Tools > Options > Web UI), or pick another client in Settings > Torrents.",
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
        if r.status == 403 || r.text().trim() == "Fails." {
            return Err(ClientError::Auth);
        }
        if r.status >= 300 {
            return Err(ClientError::Other(format!("invalid status {}", r.status)));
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
                "invalid status {}",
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
                s => Err(ClientError::Other(format!("invalid status {s}"))),
            }
        })
    }

    fn list(&self) -> BoxFuture<'_, ClientResult<Vec<ClientTorrent>>> {
        Box::pin(async move {
            let r = Self::check(
                self.get("/torrents/info?filter=all&sort=added_on&reverse=true")
                    .await?,
            )?;
            let v: Vec<Value> =
                serde_json::from_slice(&r.body).map_err(|e| ClientError::Other(e.to_string()))?;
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
                    content_path: t["content_path"].as_str().unwrap_or_default().into(),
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
            let v: Vec<Value> =
                serde_json::from_slice(&r.body).map_err(|e| ClientError::Other(e.to_string()))?;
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
    jsonrpc: std::sync::atomic::AtomicBool,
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
            jsonrpc: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Whether requests use the JSON-RPC 2.0 protocol (Transmission 4.1+, U-4).
    pub fn uses_jsonrpc(&self) -> bool {
        self.jsonrpc.load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn rpc(&self, method: &str, arguments: Value) -> ClientResult<Value> {
        let jsonrpc = self.uses_jsonrpc();
        let body = if jsonrpc {
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "method": snake_case(method),
                "params": jsonrpc_params(&arguments),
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
                        "Could not connect to Transmission at {}:{}",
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
                s if s >= 400 => return Err(ClientError::Other(format!("invalid status {s}"))),
                _ => {}
            }
            let v: Value =
                serde_json::from_slice(&r.body).map_err(|e| ClientError::Other(e.to_string()))?;
            if jsonrpc {
                if let Some(e) = v.get("error") {
                    let msg = e["message"].as_str().unwrap_or("RPC error").to_string();
                    return Err(ClientError::Rejected(msg));
                }
                return match v.get("result") {
                    Some(r) => Ok(legacy_keys(r)),
                    None => Err(ClientError::Other("invalid RPC response".into())),
                };
            }
            return match v["result"].as_str() {
                Some("success") => {
                    let args = v["arguments"].clone();
                    if method == "session-get"
                        && args["rpc-version-semver"]
                            .as_str()
                            .and_then(|s| s.split('.').next()?.parse::<u32>().ok())
                            .is_some_and(|major| major >= 6)
                    {
                        self.jsonrpc
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    Ok(args)
                }
                Some(e) => Err(ClientError::Rejected(e.to_string())),
                None => Err(ClientError::Other("invalid RPC response".into())),
            };
        }
        Err(ClientError::Other(
            "Transmission session handshake failed".into(),
        ))
    }
}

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
                            content_path: format!(
                                "{}/{}",
                                t["downloadDir"].as_str().unwrap_or_default(),
                                t["name"].as_str().unwrap_or_default()
                            ),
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
}
