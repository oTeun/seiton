//! IO boundary: an object-safe HTTP transport (reqwest in the app, scripted fakes in tests),
//! feed fetching with conditional GET and the error texts of 6.2, and the process launcher
//! used for the external client (15.3).

use crate::util::{format_size, url_host};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Body size cap.
    pub max_bytes: usize,
    pub timeout: Duration,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        HttpRequest {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            max_bytes: crate::feed::MAX_BODY,
            timeout: Duration::from_secs(30),
        }
    }
    pub fn post(url: impl Into<String>, content_type: &str, body: Vec<u8>) -> Self {
        HttpRequest {
            method: Method::Post,
            body: Some(body),
            ..Self::get(url)
        }
        .header("Content-Type", content_type)
    }
    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_string(), v.into()));
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// Header names lowercased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        let n = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    /// DNS, refused connection, unreachable network.
    #[error("{0}")]
    Connect(String),
    #[error("Request timed out")]
    Timeout,
    #[error("Response is too large")]
    TooLarge,
    #[error("{0}")]
    Other(String),
}

impl HttpError {
    /// Connection-level failures (treated as offline / client not running).
    pub fn is_connect(&self) -> bool {
        matches!(self, HttpError::Connect(_) | HttpError::Timeout)
    }
}

/// Object-safe HTTP transport.
pub trait Http: Send + Sync {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>>;
}

/// [`Http`] over a configured `reqwest::Client` (share the app's client for feeds; use a
/// proxy-free one for local torrent clients).
#[derive(Clone)]
pub struct ReqwestHttp(pub reqwest::Client);

impl ReqwestHttp {
    /// A client for local BitTorrent clients: no proxy, short connect timeout.
    pub fn local() -> Result<Self, String> {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("Seiton/", env!("CARGO_PKG_VERSION")))
            .build()
            .map(ReqwestHttp)
            .map_err(|e| e.to_string())
    }

    /// A client that sends everything through `proxy`, and has it look the names up.
    #[cfg(feature = "builtin-client")]
    pub(crate) fn through(proxy: &crate::builtin::Socks5) -> Result<Self, HttpError> {
        // Not the error itself, which can hold the proxy's password.
        let failed = |_| HttpError::Other("Invalid proxy.".into());
        reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(proxy.url()).map_err(failed)?)
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("Seiton/", env!("CARGO_PKG_VERSION")))
            .build()
            .map(ReqwestHttp)
            .map_err(failed)
    }
}

fn map_err(e: reqwest::Error) -> HttpError {
    if e.is_timeout() {
        HttpError::Timeout
    } else if e.is_connect() {
        let host = e.url().map(|u| url_host(u.as_str())).unwrap_or_default();
        HttpError::Connect(if host.is_empty() {
            "Could not connect".into()
        } else {
            format!("Could not connect to {host}")
        })
    } else {
        tracing::warn!("HTTP request failed: {e}");
        HttpError::Other("Network request failed".into())
    }
}

impl Http for ReqwestHttp {
    fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            let mut b = match req.method {
                Method::Get => self.0.get(&req.url),
                Method::Post => self.0.post(&req.url),
            }
            .timeout(req.timeout);
            for (k, v) in &req.headers {
                b = b.header(k, v);
            }
            if let Some(body) = req.body {
                b = b.body(body);
            }
            let mut resp = b.send().await.map_err(map_err)?;
            let status = resp.status().as_u16();
            let headers = resp
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_ascii_lowercase(),
                        v.to_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            let mut body = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(map_err)? {
                body.extend_from_slice(&chunk);
                if body.len() > req.max_bytes {
                    return Err(HttpError::TooLarge);
                }
            }
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        })
    }
}

// ---- feed fetching (6.1, 6.2) -----------------------------------------------------------

/// Result of a feed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedFetch {
    /// 304: the stored snapshot is current.
    NotModified,
    Body {
        body: String,
        etag: Option<String>,
        last_modified: Option<String>,
        status: u16,
    },
}

/// Feed request failure with the user-visible message (6.2).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct FeedFetchError {
    pub message: String,
    /// Transport failure (offline-like) rather than an HTTP error.
    pub transport: bool,
}

/// `IsDdosProtectionEnabled`.
pub fn ddos_message(host: &str, status: u16, server: &str) -> Option<String> {
    let s = server.to_ascii_lowercase();
    let ddos = (status == 403 && s.starts_with("ddos-guard"))
        || ((status == 429 || status == 503) && s.starts_with("cloudflare"));
    ddos.then(|| format!("{host} blocked the request ({server})."))
}

fn reason(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// Fetch a feed URL with conditional headers.
pub async fn fetch_feed(
    http: &dyn Http,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<FeedFetch, FeedFetchError> {
    let host = url_host(url);
    let mut req = HttpRequest::get(url).header(
        "Accept",
        "application/rss+xml, application/xml;q=0.9, */*;q=0.8",
    );
    if let Some(e) = etag {
        req = req.header("If-None-Match", e);
    }
    if let Some(l) = last_modified {
        req = req.header("If-Modified-Since", l);
    }
    let resp = http.send(req).await.map_err(|e| FeedFetchError {
        message: match &e {
            HttpError::Connect(_) if !host.is_empty() => format!("Could not connect to {host}"),
            _ => e.to_string(),
        },
        transport: e.is_connect(),
    })?;
    if resp.status == 304 {
        return Ok(FeedFetch::NotModified);
    }
    if resp.status >= 400 {
        let server = resp.header("server").unwrap_or_default();
        let message = ddos_message(&host, resp.status, server).unwrap_or_else(|| {
            format!(
                "{host} returned an error ({} {})",
                resp.status,
                reason(resp.status)
            )
            .replace(" )", ")")
        });
        return Err(FeedFetchError {
            message,
            transport: false,
        });
    }
    Ok(FeedFetch::Body {
        body: resp.text(),
        etag: resp.header("etag").map(str::to_string),
        last_modified: resp.header("last-modified").map(str::to_string),
        status: resp.status,
    })
}

/// "Checking new torrents via {host}... ({progress})".
pub fn progress_text(host: &str, current: u64, total: Option<u64>) -> String {
    let p = match total {
        Some(t) if t > 0 => format!("{}%", current * 100 / t),
        _ => format_size(current),
    };
    format!("Checking new torrents via {host}... ({p})")
}

// ---- process launcher ---------------------------------------------------------------------

/// Starts external programs (OS handler / custom torrent client / client executables).
pub trait Launcher: Send + Sync {
    /// Open a file or URI (`magnet:`) with the OS default handler.
    fn open(&self, target: &str) -> std::io::Result<()>;
    /// Spawn a program with an argv array (never a shell string).
    fn spawn(&self, program: &str, args: &[String], hidden: bool) -> std::io::Result<()>;
    /// The installed executable of an API client, found without a configured path (#285).
    /// The lookup is OS-specific, so the app supplies it (`seiton-platform`); none by default.
    fn find_client(&self, _kind: crate::settings::ClientKind) -> Option<std::path::PathBuf> {
        None
    }
}

/// The real launcher.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemLauncher;

impl Launcher for SystemLauncher {
    fn open(&self, target: &str) -> std::io::Result<()> {
        open::that_detached(target)
    }

    fn spawn(&self, program: &str, args: &[String], hidden: bool) -> std::io::Result<()> {
        spawn_command(program, args, hidden).spawn().map(|_| ())
    }
}

/// The process behind [`SystemLauncher::spawn`]. `.bat`/`.cmd` clients go through
/// `Command::new` too, never a hand-made `cmd /C`: std runs them via cmd.exe and escapes every
/// argument for it (magnet links from feeds contain `&`, `%`, `^`, `"`), and `spawn` fails
/// instead of running anything when an argument can't be escaped safely (#53).
fn spawn_command(program: &str, args: &[String], hidden: bool) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if hidden {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
    }
    #[cfg(not(windows))]
    let _ = hidden;
    cmd
}

#[cfg(test)]
pub(crate) mod fake {
    //! Scripted transport for tests.
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    pub type Handler =
        Box<dyn Fn(&HttpRequest) -> Option<Result<HttpResponse, HttpError>> + Send + Sync>;

    #[derive(Default)]
    pub struct FakeHttp {
        pub requests: Mutex<Vec<HttpRequest>>,
        pub queue: Mutex<VecDeque<Result<HttpResponse, HttpError>>>,
        pub handler: Option<Handler>,
        /// How long every answer takes (tokio time, so paused clocks measure it).
        pub delay: std::time::Duration,
    }

    impl FakeHttp {
        pub fn with(handler: Handler) -> Self {
            FakeHttp {
                handler: Some(handler),
                ..Default::default()
            }
        }
        pub fn push(&self, r: Result<HttpResponse, HttpError>) {
            self.queue.lock().unwrap().push_back(r);
        }
        pub fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    pub fn resp(
        status: u16,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Result<HttpResponse, HttpError> {
        Ok(HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
        })
    }

    impl Http for FakeHttp {
        fn send(&self, req: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
            self.requests.lock().unwrap().push(req.clone());
            let r = self
                .handler
                .as_ref()
                .and_then(|h| h(&req))
                .or_else(|| self.queue.lock().unwrap().pop_front())
                .unwrap_or_else(|| Err(HttpError::Connect("no route".into())));
            let delay = self.delay;
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                r
            })
        }
    }

    #[derive(Default)]
    pub struct FakeLauncher {
        pub calls: Mutex<Vec<(String, Vec<String>, bool)>>,
        /// What [`Launcher::find_client`] reports for every API client.
        pub found: Mutex<Option<std::path::PathBuf>>,
    }

    impl Launcher for FakeLauncher {
        fn open(&self, target: &str) -> std::io::Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push(("open".into(), vec![target.into()], false));
            Ok(())
        }
        fn spawn(&self, program: &str, args: &[String], hidden: bool) -> std::io::Result<()> {
            self.calls
                .lock()
                .unwrap()
                .push((program.into(), args.to_vec(), hidden));
            Ok(())
        }
        fn find_client(&self, _kind: crate::settings::ClientKind) -> Option<std::path::PathBuf> {
            self.found.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::*;
    use super::*;

    #[tokio::test]
    async fn feed_errors() {
        let http = FakeHttp::default();
        http.push(resp(403, &[("Server", "ddos-guard")], ""));
        http.push(resp(500, &[], ""));
        http.push(resp(304, &[], ""));
        http.push(Err(HttpError::Connect("Could not connect".into())));
        let url = "https://nyaa.si/?page=rss";
        let e = fetch_feed(&http, url, None, None).await.unwrap_err();
        assert_eq!(e.message, "nyaa.si blocked the request (ddos-guard).");
        let e = fetch_feed(&http, url, None, None).await.unwrap_err();
        assert_eq!(
            e.message,
            "nyaa.si returned an error (500 Internal Server Error)"
        );
        assert_eq!(
            fetch_feed(&http, url, Some("e"), None).await.unwrap(),
            FeedFetch::NotModified
        );
        assert!(
            http.requests()[2]
                .headers
                .iter()
                .any(|(k, v)| k == "If-None-Match" && v == "e")
        );
        assert!(
            fetch_feed(&http, url, None, None)
                .await
                .unwrap_err()
                .transport
        );
        assert_eq!(
            progress_text("h", 50, Some(100)),
            "Checking new torrents via h... (50%)"
        );
    }

    /// #53: a `.cmd` custom client receives feed magnets whole. `&`, `%`, `^` and `"` neither
    /// split the argument nor run another command.
    #[cfg(windows)]
    #[test]
    fn batch_client_args_are_escaped() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("client.cmd");
        std::fs::write(&script, "@echo off\r\n>\"%~dp0args.txt\" echo %*\r\n").unwrap();
        let program = script.to_str().unwrap();
        let marker = dir.path().join("injected");
        let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567\
                      &dn=%5BGroup%5D%20Show%20-%2001^x\"y\"&tr=udp%3A%2F%2Ftracker";
        // A hostile feed item: without escaping cmd would run `md,<marker>`.
        let evil = format!("magnet:?xt=urn:btih:0123&md,{}&", marker.display());
        let args = vec![magnet.to_string(), evil.clone()];
        let status = spawn_command(program, &args, true).status().unwrap();
        assert!(status.success());
        // `%*` is the raw command line: every argument quoted, inner `"` doubled.
        let quoted = |a: &str| format!("\"{}\"", a.replace('"', "\"\""));
        let got = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
        assert_eq!(
            got.trim_end(),
            format!("{} {}", quoted(magnet), quoted(&evil))
        );
        assert!(!marker.exists());
        // An argument std can't escape for cmd is a launch error and nothing runs.
        let bad = vec![format!("a\nb&md,{}", marker.display())];
        assert!(SystemLauncher.spawn(program, &bad, true).is_err());
        assert!(!marker.exists());
    }
}
