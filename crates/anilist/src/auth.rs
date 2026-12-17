//! AniList login (SYNC-02) with Seiton's registered AniList client.
//!
//! Release builds carry the client secret (`SEITON_ANILIST_CLIENT_SECRET` at build time) and use
//! the authorization code grant: AniList redirects to the loopback listener with `?code=...`,
//! which is exchanged for a token at [`TOKEN_URL`]. Builds without the secret (local and fork
//! builds) fall back to the implicit grant: the token arrives in the URL *fragment*, which
//! browsers never send to a server, so the listener serves a tiny page whose script moves the
//! fragment into the query string of a second request. A pasted token (or a pasted redirect
//! URL) is accepted as a fallback for both.
//!
//! Every login attempt sends a random OAuth `state`; the listener only accepts callbacks that
//! echo it, so another web page cannot log Seiton into a different account (login CSRF).

use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const AUTHORIZE_URL: &str = "https://anilist.co/api/v2/oauth/authorize";
pub const TOKEN_URL: &str = "https://anilist.co/api/v2/oauth/token";

/// Seiton's AniList API client. Its redirect URL is [`REDIRECT_URI`].
pub const CLIENT_ID: &str = "56356";
/// The redirect URL registered for [`CLIENT_ID`]; AniList requires an exact match.
pub const REDIRECT_URI: &str = "http://127.0.0.1:47653/callback";

/// The client secret baked in at build time, if any (empty counts as none, e.g. CI builds of
/// pull requests from forks, which get no secrets).
pub fn client_secret() -> Option<&'static str> {
    option_env!("SEITON_ANILIST_CLIENT_SECRET")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// AniList tokens live one year (used when the response carries no `expires_in`).
pub const DEFAULT_TOKEN_LIFETIME_SECS: i64 = 365 * 24 * 3600;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("Login timed out.")]
    Timeout,
    #[error("Login was denied: {0}")]
    Denied(String),
    #[error("No access token found.")]
    NoToken,
    #[error("Could not start sign-in listener.")]
    Io(String),
    #[error("Could not get a token from AniList: {0}")]
    Exchange(String),
}

/// OAuth grant used for the browser login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// `response_type=code`, then [`exchange_code`] (needs the client secret).
    AuthorizationCode,
    /// `response_type=token`: the token comes back in the redirect fragment.
    Implicit,
}

impl Grant {
    /// Authorization code when this build has the client secret, else implicit.
    pub fn for_build() -> Self {
        if client_secret().is_some() {
            Grant::AuthorizationCode
        } else {
            Grant::Implicit
        }
    }
}

/// Login URL to open in the browser. `redirect_uri` must exactly match the one registered for
/// the client; `state` is the listener's [`LoopbackServer::state`].
pub fn authorize_url(client_id: &str, redirect_uri: &str, grant: Grant, state: &str) -> String {
    let mut u = url::Url::parse(AUTHORIZE_URL).expect("static url");
    u.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair(
            "response_type",
            match grant {
                Grant::AuthorizationCode => "code",
                Grant::Implicit => "token",
            },
        )
        .append_pair("state", state);
    u.into()
}

/// A fresh OAuth `state` for one login attempt: 128 random bits, hex encoded.
fn new_state() -> Result<String, AuthError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| {
        tracing::warn!("Could not generate OAuth state: {e}");
        AuthError::Io(e.to_string())
    })?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

/// Whether the callback `params` carry exactly the `state` this login sent.
fn state_matches(params: &str, expected: &str) -> bool {
    url::form_urlencoded::parse(params.as_bytes())
        .find_map(|(k, v)| (k == "state").then_some(v))
        .is_some_and(|v| {
            // Constant time, so the listener's timing tells a guessing page nothing.
            let (a, b) = (v.as_bytes(), expected.as_bytes());
            a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
        })
}

/// What the browser brought back to the loopback listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    /// Authorization code grant: still to be exchanged with [`exchange_code`].
    Code(String),
    /// Implicit grant: ready to use.
    Token(AccessToken),
}

/// Exchange an authorization code for an access token (POST to [`TOKEN_URL`]).
pub async fn exchange_code(
    http: &reqwest::Client,
    client_secret: &str,
    code: &str,
    now_unix: i64,
) -> Result<AccessToken, AuthError> {
    exchange_code_at(
        http,
        TOKEN_URL,
        CLIENT_ID,
        client_secret,
        REDIRECT_URI,
        code,
        now_unix,
    )
    .await
}

/// [`exchange_code`] against any token endpoint and client (tests).
pub async fn exchange_code_at(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    now_unix: i64,
) -> Result<AccessToken, AuthError> {
    let body = serde_json::json!({
        "grant_type": "authorization_code",
        "client_id": client_id,
        "client_secret": client_secret,
        "redirect_uri": redirect_uri,
        "code": code,
    });
    let resp = http
        .post(token_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            let raw = e.without_url().to_string();
            tracing::warn!("AniList token exchange failed: {raw}");
            AuthError::Exchange("network request failed".into())
        })?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| {
        let raw = e.without_url().to_string();
        tracing::warn!("Could not read AniList token response: {raw}");
        AuthError::Exchange("network request failed".into())
    })?;
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let field = |k: &str| {
        json.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    };
    if status.is_success()
        && let Some(token) = field("access_token")
    {
        let mut t = AccessToken::from_expires_in(
            token.to_owned(),
            json.get("expires_in").and_then(serde_json::Value::as_i64),
            now_unix,
        );
        if t.expires_at.is_none() {
            t.expires_at = jwt_expiry(&t.token).or(Some(now_unix + DEFAULT_TOKEN_LIFETIME_SECS));
        }
        return Ok(t);
    }
    let reason = field("error_description")
        .or_else(|| field("message"))
        .or_else(|| field("hint"))
        .or_else(|| field("error"))
        .map_or_else(|| format!("HTTP {}", status.as_u16()), str::to_owned);
    Err(AuthError::Exchange(reason))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub token: String,
    /// Unix seconds; `None` when unknown.
    pub expires_at: Option<i64>,
}

impl AccessToken {
    /// From an `expires_in` (seconds) received at `now_unix`.
    pub fn from_expires_in(token: String, expires_in: Option<i64>, now_unix: i64) -> Self {
        Self {
            token,
            expires_at: expires_in.filter(|&s| s > 0).map(|s| now_unix + s),
        }
    }

    pub fn is_expired(&self, now_unix: i64) -> bool {
        self.expires_at.is_some_and(|e| e <= now_unix)
    }

    /// Seconds until expiry (negative when expired).
    pub fn seconds_left(&self, now_unix: i64) -> Option<i64> {
        self.expires_at.map(|e| e - now_unix)
    }
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `exp` claim of a JWT (AniList access tokens are JWTs), if decodable.
pub fn jwt_expiry(token: &str) -> Option<i64> {
    let payload = token.split('.').nth(1)?;
    let v: serde_json::Value = serde_json::from_slice(&b64url_decode(payload)?).ok()?;
    v.get("exp")?.as_i64()
}

/// Accept a pasted raw token, or a pasted redirect URL / fragment containing `access_token=`.
/// The expiry comes from `expires_in` when present, else the JWT `exp`, else one year.
pub fn parse_pasted_token(input: &str, now_unix: i64) -> Result<AccessToken, AuthError> {
    let input = input.trim().trim_matches(|c| c == '"' || c == '\'');
    if input.is_empty() {
        return Err(AuthError::NoToken);
    }
    if input.contains("access_token=") || input.contains("error=") {
        let frag = input
            .split_once('#')
            .or_else(|| input.split_once('?'))
            .map_or(input, |(_, f)| f);
        return token_from_params(frag, now_unix);
    }
    if input.chars().any(char::is_whitespace) {
        return Err(AuthError::NoToken);
    }
    let expires_at = jwt_expiry(input).or(Some(now_unix + DEFAULT_TOKEN_LIFETIME_SECS));
    Ok(AccessToken {
        token: input.to_owned(),
        expires_at,
    })
}

/// Parse `access_token=..&expires_in=..` (or `error=..`) form parameters.
pub fn token_from_params(params: &str, now_unix: i64) -> Result<AccessToken, AuthError> {
    let mut token = None;
    let mut expires_in = None;
    let mut error = None;
    for (k, v) in url::form_urlencoded::parse(params.as_bytes()) {
        match k.as_ref() {
            "access_token" => token = Some(v.into_owned()),
            "expires_in" => expires_in = v.parse::<i64>().ok(),
            "error_description" => error = Some(v.into_owned()),
            "error" if error.is_none() => error = Some(v.into_owned()),
            _ => {}
        }
    }
    match (token, error) {
        (Some(t), _) if !t.is_empty() => {
            let mut a = AccessToken::from_expires_in(t, expires_in, now_unix);
            if a.expires_at.is_none() {
                a.expires_at =
                    jwt_expiry(&a.token).or(Some(now_unix + DEFAULT_TOKEN_LIFETIME_SECS));
            }
            Ok(a)
        }
        (_, Some(e)) => Err(AuthError::Denied(e)),
        _ => Err(AuthError::NoToken),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopbackConfig {
    /// 0 picks a free port (then the redirect URI cannot be pre-registered, so use a fixed port
    /// in production).
    pub port: u16,
    /// Callback path registered on AniList, e.g. `/callback`.
    pub path: String,
}

impl Default for LoopbackConfig {
    fn default() -> Self {
        Self {
            port: 47653,
            path: "/callback".into(),
        }
    }
}

/// Local one-shot listener that captures the authorization code or the implicit-grant token.
pub struct LoopbackServer {
    listener: TcpListener,
    path: String,
    addr: SocketAddr,
    state: String,
}

impl LoopbackServer {
    pub async fn bind(cfg: &LoopbackConfig) -> Result<Self, AuthError> {
        let listener = TcpListener::bind(("127.0.0.1", cfg.port))
            .await
            .map_err(|e| {
                tracing::warn!("Could not bind sign-in listener: {e}");
                AuthError::Io(e.to_string())
            })?;
        let addr = listener.local_addr().map_err(|e| {
            tracing::warn!("Could not read sign-in listener address: {e}");
            AuthError::Io(e.to_string())
        })?;
        let mut path = cfg.path.trim_end_matches('/').to_owned();
        if !path.starts_with('/') {
            path.insert(0, '/');
        }
        Ok(Self {
            listener,
            path,
            addr,
            state: new_state()?,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The OAuth `state` of this login attempt, for [`authorize_url`]. Callbacks without it are
    /// rejected.
    pub fn state(&self) -> &str {
        &self.state
    }

    /// The redirect URI to open the login with ([`REDIRECT_URI`] with the default config).
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.addr.port(), self.path)
    }

    fn capture_path(&self) -> String {
        format!("{}/token", self.path)
    }

    /// Serve until a code or token (or an OAuth error) arrives, or `timeout` passes.
    pub async fn wait_for_callback(
        self,
        timeout: Duration,
        now_unix: impl Fn() -> i64,
    ) -> Result<Callback, AuthError> {
        let fut = async {
            loop {
                let (stream, _) = self.listener.accept().await.map_err(|e| {
                    tracing::warn!("Sign-in listener accept failed: {e}");
                    AuthError::Io(e.to_string())
                })?;
                if let Some(result) = self.handle(stream, now_unix()).await {
                    return result;
                }
            }
        };
        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| AuthError::Timeout)?
    }

    /// Handle one connection; `Some` when it carried the final outcome.
    async fn handle(&self, mut stream: TcpStream, now: i64) -> Option<Result<Callback, AuthError>> {
        let target = tokio::time::timeout(Duration::from_secs(5), read_request_target(&mut stream))
            .await
            .ok()
            .flatten()?;
        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
        let code_or_error = || {
            url::form_urlencoded::parse(query.as_bytes()).any(|(k, _)| k == "code" || k == "error")
        };
        // Authorization code grant: everything is in the query.
        let code_grant = path == self.path && code_or_error();
        if path == self.path && !code_grant {
            // Implicit grant: the token is in the fragment, only the page's script can see it.
            respond(&mut stream, 200, &landing_page(&self.capture_path())).await;
            return None;
        }
        if !code_grant && path != self.capture_path() {
            respond(&mut stream, 404, &done_page("Not found", "")).await;
            return None;
        }
        if !state_matches(query, &self.state) {
            // Not the redirect of this login (any web page can request a loopback URL): refuse
            // it and keep waiting for the real one.
            let html = done_page(
                "Login failed",
                "Login expired. Start logging in again from Seiton.",
            );
            respond(&mut stream, 400, &html).await;
            return None;
        }
        let result = if code_grant {
            code_from_params(query)
        } else {
            token_from_params(query, now).map(Callback::Token)
        };
        let (code, html) = match &result {
            Ok(_) => (
                200,
                done_page("Signed in", "You can close this tab and return to Seiton."),
            ),
            Err(AuthError::Denied(e)) => (400, done_page("Login failed", e)),
            Err(_) => (
                400,
                done_page("Login failed", "AniList did not return a token."),
            ),
        };
        respond(&mut stream, code, &html).await;
        Some(result)
    }
}

/// Parse the `code=..` (or `error=..`) query of an authorization code redirect.
fn code_from_params(params: &str) -> Result<Callback, AuthError> {
    let (mut code, mut error) = (None, None);
    for (k, v) in url::form_urlencoded::parse(params.as_bytes()) {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "error_description" | "message" => error = Some(v.into_owned()),
            "error" if error.is_none() => error = Some(v.into_owned()),
            _ => {}
        }
    }
    match (code, error) {
        (Some(c), _) if !c.is_empty() => Ok(Callback::Code(c)),
        (_, Some(e)) => Err(AuthError::Denied(e)),
        _ => Err(AuthError::NoToken),
    }
}

/// Read the request line and return the target (path + query) of a GET request.
async fn read_request_target(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    while !buf.windows(2).any(|w| w == b"\r\n") {
        if buf.len() > 16 * 1024 {
            return None;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let line = String::from_utf8_lossy(&buf).lines().next()?.to_owned();
    let mut parts = line.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    parts.next().map(str::to_owned)
}

async fn respond(stream: &mut TcpStream, status: u16, html: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Forwards the whole fragment (`access_token`, `expires_in` and the echoed `state`) as the query
/// of a request to `capture_path`, where the `state` is checked. The page itself never contains
/// the `state`.
fn landing_page(capture_path: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Seiton login</title>
<style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;display:grid;place-items:center;height:100vh;margin:0}}</style></head>
<body><p id="m">Finishing login…</p>
<script>
var h = location.hash.replace(/^#/, "");
if (h) {{
  history.replaceState(null, "", location.pathname);
  location.replace("{capture_path}?" + h);
}} else {{
  document.getElementById("m").textContent = "No token was returned. Try logging in again from Seiton, or paste the token manually.";
}}
</script></body></html>"#
    )
}

fn done_page(title: &str, detail: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Seiton</title>
<style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;display:grid;place-items:center;height:100vh;margin:0;text-align:center}}</style></head>
<body><div><h2>{}</h2><p>{}</p></div><script>history.replaceState(null,"",location.pathname)</script></body></html>"#,
        esc(title),
        esc(detail)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // header {"alg":"HS256"}, payload {"exp":1800000000,"sub":"1"}
    const JWT: &str = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjE4MDAwMDAwMDAsInN1YiI6IjEifQ.sig";

    #[test]
    fn authorize_url_shape() {
        assert_eq!(
            authorize_url(CLIENT_ID, REDIRECT_URI, Grant::AuthorizationCode, "s1"),
            "https://anilist.co/api/v2/oauth/authorize?client_id=56356\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A47653%2Fcallback&response_type=code&state=s1"
        );
        assert!(
            authorize_url("1", REDIRECT_URI, Grant::Implicit, "s2")
                .ends_with("&response_type=token&state=s2")
        );
        // The listener's default redirect is the registered one.
        assert_eq!(LoopbackConfig::default().port, 47653);
        assert!(REDIRECT_URI.ends_with(&LoopbackConfig::default().path));
    }

    #[test]
    fn jwt_and_paste() {
        assert_eq!(jwt_expiry(JWT), Some(1_800_000_000));
        let t = parse_pasted_token(&format!("  {JWT}\n"), 100).unwrap();
        assert_eq!(t.token, JWT);
        assert_eq!(t.expires_at, Some(1_800_000_000));
        // Opaque token: default one year.
        let t = parse_pasted_token("abcdef", 100).unwrap();
        assert_eq!(t.expires_at, Some(100 + DEFAULT_TOKEN_LIFETIME_SECS));
        // Whole redirect URL pasted.
        let t = parse_pasted_token(
            "http://127.0.0.1:47653/callback#access_token=tok123&token_type=Bearer&expires_in=31536000",
            1000,
        )
        .unwrap();
        assert_eq!(t.token, "tok123");
        assert_eq!(t.expires_at, Some(1000 + 31_536_000));
        assert!(!t.is_expired(2000));
        assert!(t.is_expired(1000 + 31_536_000));
        assert_eq!(t.seconds_left(1000), Some(31_536_000));
        assert_eq!(parse_pasted_token("   ", 0), Err(AuthError::NoToken));
        assert_eq!(parse_pasted_token("two words", 0), Err(AuthError::NoToken));
        assert!(matches!(
            parse_pasted_token("#error=access_denied&error_description=The+user+denied", 0),
            Err(AuthError::Denied(m)) if m == "The user denied"
        ));
    }

    async fn get(addr: SocketAddr, target: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn loopback_captures_token_via_real_socket() {
        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let addr = server.local_addr();
        assert_eq!(
            server.redirect_uri(),
            format!("http://127.0.0.1:{}/callback", addr.port())
        );
        let state = server.state().to_owned();
        let waiter = tokio::spawn(server.wait_for_callback(Duration::from_secs(10), || 5000));

        // 1. Browser lands on the callback: gets the fragment-forwarding page.
        let page = get(addr, "/callback").await;
        assert!(page.starts_with("HTTP/1.1 200"));
        assert!(page.contains("location.hash"));
        assert!(page.contains("/callback/token?"));
        assert!(!page.contains(&state));
        // Unrelated requests (favicon) do not end the wait.
        assert!(get(addr, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(!waiter.is_finished());

        // 2. The script forwards the fragment as a query.
        let ok = get(
            addr,
            &format!(
                "/callback/token?access_token=abc.def.ghi&token_type=Bearer&expires_in=3600&state={state}"
            ),
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 200"));
        let Callback::Token(tok) = waiter.await.unwrap().unwrap() else {
            panic!("expected a token");
        };
        assert_eq!(tok.token, "abc.def.ghi");
        assert_eq!(tok.expires_at, Some(5000 + 3600));
    }

    #[tokio::test]
    async fn loopback_captures_authorization_code() {
        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let addr = server.local_addr();
        let state = server.state().to_owned();
        let waiter = tokio::spawn(server.wait_for_callback(Duration::from_secs(10), || 0));
        let ok = get(
            addr,
            &format!("/callback?code=def50200abc%2B1&state={state}"),
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 200"));
        assert!(ok.contains("Signed in"));
        assert_eq!(
            waiter.await.unwrap(),
            Ok(Callback::Code("def50200abc+1".into()))
        );

        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let addr = server.local_addr();
        let state = server.state().to_owned();
        let waiter = tokio::spawn(server.wait_for_callback(Duration::from_secs(10), || 0));
        let r = get(
            addr,
            &format!(
                "/callback?error=access_denied&error_description=The+user+denied+the+request&state={state}"
            ),
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 400"));
        assert_eq!(
            waiter.await.unwrap(),
            Err(AuthError::Denied("The user denied the request".into()))
        );
    }

    #[test]
    fn state_is_random_and_checked() {
        let (a, b) = (new_state().unwrap(), new_state().unwrap());
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);

        assert!(state_matches("code=x&state=abc", "abc"));
        assert!(state_matches("state=abc&code=x", "abc"));
        assert!(!state_matches("code=x", "abc"));
        assert!(!state_matches("code=x&state=", "abc"));
        assert!(!state_matches("code=x&state=abd", "abc"));
        assert!(!state_matches("code=x&state=abcd", "abc"));
    }

    #[tokio::test]
    async fn loopback_rejects_callbacks_without_the_state() {
        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let addr = server.local_addr();
        let state = server.state().to_owned();
        let waiter = tokio::spawn(server.wait_for_callback(Duration::from_secs(10), || 0));

        // Forged callbacks (no state, wrong state; code, token or error) get an error page and
        // do not end the wait.
        for target in [
            "/callback?code=attacker".to_owned(),
            "/callback?code=attacker&state=00000000000000000000000000000000".to_owned(),
            "/callback/token?access_token=attacker".to_owned(),
            "/callback/token?access_token=attacker&state=wrong".to_owned(),
            "/callback?error=access_denied".to_owned(),
            format!("/callback?code=attacker&state={state}x"),
        ] {
            let r = get(addr, &target).await;
            assert!(r.starts_with("HTTP/1.1 400"), "{target}");
            assert!(r.contains("Login failed"), "{target}");
            assert!(!waiter.is_finished(), "{target}");
        }

        // The real redirect still completes the login.
        let ok = get(addr, &format!("/callback?code=real&state={state}")).await;
        assert!(ok.starts_with("HTTP/1.1 200"));
        assert_eq!(waiter.await.unwrap(), Ok(Callback::Code("real".into())));
    }

    /// One-shot token endpoint: replies `status`/`body` and returns the request it got.
    async fn token_endpoint(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/v2/oauth/token",
            listener.local_addr().unwrap()
        );
        let handle = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len = text[..i]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if data.len() >= i + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(resp.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&data).to_string()
        });
        (url, handle)
    }

    #[tokio::test]
    async fn exchange_posts_code_and_reads_token() {
        let (url, req) = token_endpoint(
            "200 OK",
            r#"{"token_type":"Bearer","expires_in":31536000,"access_token":"jwt.tok.en","refresh_token":"r"}"#,
        )
        .await;
        let http = reqwest::Client::new();
        let t = exchange_code_at(&http, &url, "56356", "s3cret", REDIRECT_URI, "abc", 1000)
            .await
            .unwrap();
        assert_eq!(t.token, "jwt.tok.en");
        assert_eq!(t.expires_at, Some(1000 + 31_536_000));

        let req = req.await.unwrap();
        assert!(req.starts_with("POST /api/v2/oauth/token "));
        let body: serde_json::Value =
            serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "grant_type": "authorization_code",
                "client_id": "56356",
                "client_secret": "s3cret",
                "redirect_uri": REDIRECT_URI,
                "code": "abc",
            })
        );
    }

    #[tokio::test]
    async fn exchange_reports_errors() {
        let (url, _req) = token_endpoint(
            "400 Bad Request",
            r#"{"error":"invalid_request","error_description":"The authorization code has expired","hint":"x"}"#,
        )
        .await;
        let r = exchange_code_at(&reqwest::Client::new(), &url, "1", "s", "r", "c", 0).await;
        assert_eq!(
            r,
            Err(AuthError::Exchange(
                "The authorization code has expired".into()
            ))
        );

        let (url, _req) = token_endpoint("500 Internal Server Error", "oops").await;
        let r = exchange_code_at(&reqwest::Client::new(), &url, "1", "s", "r", "c", 0).await;
        assert_eq!(r, Err(AuthError::Exchange("HTTP 500".into())));
    }

    #[tokio::test]
    async fn loopback_reports_denial_and_timeout() {
        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "cb/".into(),
        })
        .await
        .unwrap();
        let addr = server.local_addr();
        assert!(server.redirect_uri().ends_with("/cb"));
        let state = server.state().to_owned();
        let waiter = tokio::spawn(server.wait_for_callback(Duration::from_secs(10), || 0));
        let r = get(
            addr,
            &format!("/cb/token?error=access_denied&error_description=No&state={state}"),
        )
        .await;
        assert!(r.starts_with("HTTP/1.1 400"));
        assert_eq!(waiter.await.unwrap(), Err(AuthError::Denied("No".into())));

        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let r = server
            .wait_for_callback(Duration::from_millis(50), || 0)
            .await;
        assert_eq!(r, Err(AuthError::Timeout));
    }
}
