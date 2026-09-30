//! AniList implicit-grant login (SYNC-02).
//!
//! AniList returns the token in the URL *fragment* (`#access_token=...`), which browsers never
//! send to a server. The loopback listener therefore serves a tiny page whose script moves the
//! fragment into the query string of a second request to the same listener, which captures it.
//! A pasted token (or a pasted redirect URL) is accepted as a fallback.

use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const AUTHORIZE_URL: &str = "https://anilist.co/api/v2/oauth/authorize";

/// AniList tokens live one year (used when the response carries no `expires_in`).
pub const DEFAULT_TOKEN_LIFETIME_SECS: i64 = 365 * 24 * 3600;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("timed out waiting for the browser login")]
    Timeout,
    #[error("login was denied: {0}")]
    Denied(String),
    #[error("no access token found")]
    NoToken,
    #[error("local login listener failed: {0}")]
    Io(String),
}

/// Login URL to open in the browser. `redirect_uri` is optional: AniList uses the redirect URL
/// registered for the client, so pass it only if the app registration needs it repeated.
pub fn authorize_url(client_id: &str, redirect_uri: Option<&str>) -> String {
    let mut u = url::Url::parse(AUTHORIZE_URL).expect("static url");
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("client_id", client_id);
        q.append_pair("response_type", "token");
        if let Some(r) = redirect_uri {
            q.append_pair("redirect_uri", r);
        }
    }
    u.into()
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

/// Local one-shot listener that captures the implicit-grant token.
pub struct LoopbackServer {
    listener: TcpListener,
    path: String,
    addr: SocketAddr,
}

impl LoopbackServer {
    pub async fn bind(cfg: &LoopbackConfig) -> Result<Self, AuthError> {
        let listener = TcpListener::bind(("127.0.0.1", cfg.port))
            .await
            .map_err(|e| AuthError::Io(e.to_string()))?;
        let addr = listener
            .local_addr()
            .map_err(|e| AuthError::Io(e.to_string()))?;
        let mut path = cfg.path.trim_end_matches('/').to_owned();
        if !path.starts_with('/') {
            path.insert(0, '/');
        }
        Ok(Self {
            listener,
            path,
            addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The redirect URI to register on AniList and to open the login with.
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.addr.port(), self.path)
    }

    fn capture_path(&self) -> String {
        format!("{}/token", self.path)
    }

    /// Serve until a token (or an OAuth error) arrives, or `timeout` passes.
    pub async fn wait_for_token(
        self,
        timeout: Duration,
        now_unix: impl Fn() -> i64,
    ) -> Result<AccessToken, AuthError> {
        let fut = async {
            loop {
                let (stream, _) = self
                    .listener
                    .accept()
                    .await
                    .map_err(|e| AuthError::Io(e.to_string()))?;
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
    async fn handle(
        &self,
        mut stream: TcpStream,
        now: i64,
    ) -> Option<Result<AccessToken, AuthError>> {
        let target = tokio::time::timeout(Duration::from_secs(5), read_request_target(&mut stream))
            .await
            .ok()
            .flatten()?;
        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
        if path == self.path {
            respond(&mut stream, 200, &landing_page(&self.capture_path())).await;
            None
        } else if path == self.capture_path() {
            let result = token_from_params(query, now);
            let (code, html) = match &result {
                Ok(_) => (
                    200,
                    done_page("Signed in", "You can close this tab and return to Seiton."),
                ),
                Err(AuthError::Denied(e)) => (400, done_page("Login failed", e)),
                Err(_) => (
                    400,
                    done_page("Login failed", "No access token was returned."),
                ),
            };
            respond(&mut stream, code, &html).await;
            Some(result)
        } else {
            respond(&mut stream, 404, &done_page("Not found", "")).await;
            None
        }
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

fn landing_page(capture_path: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Seiton login</title>
<style>body{{font-family:system-ui,sans-serif;background:#111;color:#eee;display:grid;place-items:center;height:100vh;margin:0}}</style></head>
<body><p id="m">Finishing sign-in...</p>
<script>
var h = location.hash.replace(/^#/, "");
if (h) {{
  history.replaceState(null, "", location.pathname);
  location.replace("{capture_path}?" + h);
}} else {{
  document.getElementById("m").textContent = "No token in the address. Sign in again from Seiton, or paste the token manually.";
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
        let u = authorize_url("1234", None);
        assert_eq!(
            u,
            "https://anilist.co/api/v2/oauth/authorize?client_id=1234&response_type=token"
        );
        let u = authorize_url("1", Some("http://127.0.0.1:47653/callback"));
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A47653%2Fcallback"));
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
        let waiter = tokio::spawn(server.wait_for_token(Duration::from_secs(10), || 5000));

        // 1. Browser lands on the callback: gets the fragment-forwarding page.
        let page = get(addr, "/callback").await;
        assert!(page.starts_with("HTTP/1.1 200"));
        assert!(page.contains("location.hash"));
        assert!(page.contains("/callback/token?"));
        // Unrelated requests (favicon) do not end the wait.
        assert!(get(addr, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(!waiter.is_finished());

        // 2. The script forwards the fragment as a query.
        let ok = get(
            addr,
            "/callback/token?access_token=abc.def.ghi&token_type=Bearer&expires_in=3600",
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 200"));
        let tok = waiter.await.unwrap().unwrap();
        assert_eq!(tok.token, "abc.def.ghi");
        assert_eq!(tok.expires_at, Some(5000 + 3600));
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
        let waiter = tokio::spawn(server.wait_for_token(Duration::from_secs(10), || 0));
        let r = get(addr, "/cb/token?error=access_denied&error_description=No").await;
        assert!(r.starts_with("HTTP/1.1 400"));
        assert_eq!(waiter.await.unwrap(), Err(AuthError::Denied("No".into())));

        let server = LoopbackServer::bind(&LoopbackConfig {
            port: 0,
            path: "/callback".into(),
        })
        .await
        .unwrap();
        let r = server.wait_for_token(Duration::from_millis(50), || 0).await;
        assert_eq!(r, Err(AuthError::Timeout));
    }
}
