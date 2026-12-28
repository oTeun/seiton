//! HTTP client: proxy, User-Agent, timeouts, bearer token, rate limiting and 429 backoff.

use crate::Result;
use crate::error::{Error, ResponseInfo, classify_response, from_reqwest};
use crate::ratelimit::{RateLimitConfig, RateLimiter};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER, SERVER};
use serde_json::{Value, json};
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub const DEFAULT_ENDPOINT: &str = "https://graphql.anilist.co";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

/// Proxy settings (SET-ADV-01).
#[derive(Clone, Default, PartialEq, Eq)]
pub enum ProxyConfig {
    /// Use the system/environment proxy (reqwest default).
    #[default]
    System,
    /// Never use a proxy.
    Disabled,
    Custom {
        kind: ProxyKind,
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
    },
}

/// Without the login: the password must not reach a log.
impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProxyConfig::System => f.write_str("System"),
            ProxyConfig::Disabled => f.write_str("Disabled"),
            ProxyConfig::Custom { .. } => (f.debug_tuple("Custom"))
                .field(&self.url().unwrap_or_default())
                .finish(),
        }
    }
}

impl ProxyConfig {
    /// Proxy URL without credentials, for display/tests.
    pub fn url(&self) -> Option<String> {
        match self {
            ProxyConfig::Custom {
                kind, host, port, ..
            } => {
                let scheme = match kind {
                    ProxyKind::Http => "http",
                    // socks5h: resolve DNS through the proxy.
                    ProxyKind::Socks5 => "socks5h",
                };
                Some(format!("{scheme}://{host}:{port}"))
            }
            _ => None,
        }
    }
}

impl ProxyConfig {
    /// Whether a client can be built with it.
    pub fn check(&self) -> Result<()> {
        self.proxy().map(|_| ())
    }

    fn proxy(&self) -> Result<Option<reqwest::Proxy>> {
        let (
            Some(url),
            ProxyConfig::Custom {
                username, password, ..
            },
        ) = (self.url(), self)
        else {
            return Ok(None);
        };
        let mut p = reqwest::Proxy::all(url).map_err(|e| Error::Config(e.to_string()))?;
        if let Some(u) = username.as_deref().filter(|u| !u.is_empty()) {
            p = p.basic_auth(u, password.as_deref().unwrap_or(""));
        }
        Ok(Some(p))
    }
}

/// Transport settings shared with other HTTP consumers (AniZip, images).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpConfig {
    pub proxy: ProxyConfig,
    pub user_agent: String,
    pub connect_timeout: Duration,
    pub timeout: Duration,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            proxy: ProxyConfig::System,
            user_agent: concat!("Seiton/", env!("CARGO_PKG_VERSION")).to_owned(),
            connect_timeout: Duration::from_secs(10),
            timeout: Duration::from_secs(30),
        }
    }
}

impl HttpConfig {
    /// Build a configured `reqwest::Client` (also used for `seiton_mapping::AniZipProvider`).
    pub fn build_client(&self) -> Result<reqwest::Client> {
        let mut b = reqwest::Client::builder()
            .user_agent(&self.user_agent)
            .connect_timeout(self.connect_timeout)
            .timeout(self.timeout);
        if self.proxy == ProxyConfig::Disabled {
            b = b.no_proxy();
        } else if let Some(p) = self.proxy.proxy()? {
            b = b.proxy(p);
        }
        b.build().map_err(|e| Error::Config(e.to_string()))
    }
}

#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub http: HttpConfig,
    pub endpoint: String,
    pub rate_limit: RateLimitConfig,
    /// Bearer token, if logged in.
    pub token: Option<String>,
    /// How many times a 429 is retried transparently.
    pub max_retries: u32,
    /// Longest wait we accept for a 429 before surfacing `RateLimited` instead.
    pub max_backoff: Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            http: HttpConfig::default(),
            endpoint: DEFAULT_ENDPOINT.to_owned(),
            rate_limit: RateLimitConfig::default(),
            token: None,
            max_retries: 3,
            max_backoff: Duration::from_secs(90),
        }
    }
}

struct Inner {
    http: reqwest::Client,
    endpoint: String,
    token: RwLock<Option<String>>,
    limiter: RateLimiter,
    max_retries: u32,
    max_backoff: Duration,
}

/// AniList GraphQL client. Cheap to clone; clones share the token and the rate limiter.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn header_num<T: std::str::FromStr>(h: &reqwest::header::HeaderMap, name: &str) -> Option<T> {
    h.get(name)?.to_str().ok()?.trim().parse().ok()
}

impl Client {
    pub fn new(cfg: ClientConfig) -> Result<Self> {
        let http = cfg.http.build_client()?;
        Ok(Self::with_parts(
            http,
            RateLimiter::new(cfg.rate_limit),
            cfg,
        ))
    }

    /// Use an existing `reqwest::Client` and limiter (shared transport, injected clock in tests).
    pub fn with_parts(http: reqwest::Client, limiter: RateLimiter, cfg: ClientConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                http,
                endpoint: cfg.endpoint,
                token: RwLock::new(cfg.token),
                limiter,
                max_retries: cfg.max_retries,
                max_backoff: cfg.max_backoff,
            }),
        }
    }

    pub fn set_token(&self, token: Option<String>) {
        *self.inner.token.write().unwrap_or_else(|p| p.into_inner()) = token;
    }

    pub fn has_token(&self) -> bool {
        self.inner
            .token
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    fn bearer(&self) -> Option<String> {
        self.inner
            .token
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Cheap connectivity probe (HEAD to the endpoint), used by the offline backoff loop.
    /// Any HTTP response counts as online.
    pub async fn probe(&self) -> bool {
        self.inner
            .http
            .head(&self.inner.endpoint)
            .send()
            .await
            .is_ok()
    }

    /// POST a GraphQL document and return `data`. Rate limited; 429s are retried with backoff.
    pub async fn execute(&self, query: &str, variables: Value) -> Result<Value> {
        // The token is read once, before the request waits for the rate limiter or backs off
        // after a 429: a request made for one account must not go out with the token of an
        // account that logs in while it waits (#243).
        let token = self.bearer();
        self.execute_as(query, variables, token).await
    }

    /// [`Client::execute`] with an explicit bearer token (or none) instead of the client's.
    pub(crate) async fn execute_as(
        &self,
        query: &str,
        variables: Value,
        token: Option<String>,
    ) -> Result<Value> {
        let body = json!({ "query": query, "variables": variables });
        let mut attempt = 0u32;
        loop {
            self.inner.limiter.acquire().await;
            let mut req = self
                .inner
                .http
                .post(&self.inner.endpoint)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json")
                .json(&body);
            if let Some(t) = &token {
                req = req.header(AUTHORIZATION, format!("Bearer {t}"));
            }
            let resp = req.send().await.map_err(from_reqwest)?;
            let h = resp.headers();
            let info = ResponseInfo {
                status: resp.status().as_u16(),
                server: h
                    .get(SERVER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
                retry_after: header_num(h, RETRY_AFTER.as_str()),
                ratelimit_reset: header_num(h, "x-ratelimit-reset"),
                ratelimit_remaining: header_num(h, "x-ratelimit-remaining"),
            };
            let text = resp.text().await.map_err(from_reqwest)?;
            let now = now_unix();

            // Quota exhausted: hold further requests until the window resets.
            if info.ratelimit_remaining == Some(0)
                && let Some(reset) = info.ratelimit_reset
            {
                let wait = Duration::from_secs((reset - now).clamp(0, 120) as u64);
                self.inner.limiter.penalize(wait);
            }

            match classify_response(&info, &text, now) {
                Err(Error::RateLimited { retry_after }) => {
                    let wait = retry_after
                        .unwrap_or_else(|| Duration::from_secs(5u64 << attempt.min(5)))
                        .max(Duration::from_secs(1).min(self.inner.max_backoff));
                    if attempt >= self.inner.max_retries || wait > self.inner.max_backoff {
                        return Err(Error::RateLimited { retry_after });
                    }
                    tracing::warn!(?wait, attempt, "AniList 429, backing off");
                    self.inner.limiter.penalize(wait);
                    attempt += 1;
                }
                other => return other,
            }
        }
    }
}
