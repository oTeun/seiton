//! Typed errors and response classification (SYNC-07).

use serde_json::Value;
use std::time::Duration;

pub const EXPIRED_TOKEN_MESSAGE: &str = "AniList session expired. Log in again.";

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// Connect / DNS / timeout failure. A normal state for an offline-first app.
    #[error("Could not reach AniList")]
    Offline(String),
    /// HTTP 429. `retry_after` is the server's requested wait, if given.
    #[error("AniList rate limit reached")]
    RateLimited { retry_after: Option<Duration> },
    /// Missing, invalid or expired access token.
    #[error("{0}")]
    Unauthorized(String),
    /// HTTP 404 (media removed, list entry gone).
    #[error("Not found on AniList")]
    NotFound,
    /// Any other status: nothing says AniList refused this request, so it is worth retrying.
    #[error("AniList returned HTTP {status}")]
    Server { status: u16, message: String },
    /// GraphQL `errors` array (validation messages rewritten to readable text).
    #[error("{0}")]
    GraphQL(String),
    /// Cloudflare / DDoS-Guard challenge page instead of the API.
    #[error("AniList blocked the request ({server})")]
    CloudflareBlock { server: String },
    /// Response was not the expected JSON shape.
    #[error("Unexpected response from AniList")]
    Parse(String),
    /// Client construction / configuration problem (bad proxy URL etc).
    #[error("Invalid network configuration")]
    Config(String),
}

impl Error {
    /// True for errors that mean "no connectivity" (the sync engine flips to Offline).
    pub fn is_offline(&self) -> bool {
        matches!(self, Error::Offline(_))
    }

    /// True for errors worth retrying later (queue keeps the item).
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Error::Offline(_) | Error::RateLimited { .. } | Error::Server { .. }
        )
    }
}

/// Response facts needed to classify a reply; built from a `reqwest::Response` or in tests.
#[derive(Clone, Debug, Default)]
pub struct ResponseInfo {
    pub status: u16,
    /// `Server` header, lowercased.
    pub server: String,
    /// `Retry-After` header (seconds).
    pub retry_after: Option<u64>,
    /// `X-RateLimit-Reset` header (unix seconds).
    pub ratelimit_reset: Option<i64>,
    /// `X-RateLimit-Remaining` header.
    pub ratelimit_remaining: Option<u32>,
}

/// First readable message from a GraphQL `errors` array, with Taiga's rewrites
/// (validation errors and expired token).
pub fn graphql_error_message(errors: &Value) -> Option<String> {
    for err in errors.as_array()? {
        let mut message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(first) = err
            .get("validation")
            .and_then(Value::as_object)
            .and_then(|m| m.values().next())
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
        {
            message = first.to_owned();
        }
        if message == "Invalid token" {
            message = EXPIRED_TOKEN_MESSAGE.to_owned();
        }
        if !message.is_empty() {
            return Some(message);
        }
    }
    None
}

fn is_ddos_block(info: &ResponseInfo) -> bool {
    match info.status {
        403 => info.server.starts_with("ddos-guard"),
        429 | 503 => info.server.starts_with("cloudflare"),
        _ => false,
    }
}

/// Wait requested by a rate-limited reply: `Retry-After`, else `X-RateLimit-Reset - now`.
pub fn retry_after(info: &ResponseInfo, now_unix: i64) -> Option<Duration> {
    if let Some(s) = info.retry_after {
        return Some(Duration::from_secs(s));
    }
    info.ratelimit_reset
        .map(|reset| Duration::from_secs((reset - now_unix).max(0) as u64))
}

/// Turn an HTTP reply into `data` or a typed error. Pure, no IO.
pub fn classify_response(info: &ResponseInfo, body: &str, now_unix: i64) -> Result<Value, Error> {
    let json: Option<Value> = serde_json::from_str(body).ok();
    let errors = json.as_ref().and_then(|j| j.get("errors"));
    let message = errors.and_then(graphql_error_message);

    // A challenge page is HTML, never our JSON.
    if is_ddos_block(info) && errors.is_none() {
        return Err(Error::CloudflareBlock {
            server: info.server.clone(),
        });
    }

    if info.status == 429 {
        return Err(Error::RateLimited {
            retry_after: retry_after(info, now_unix),
        });
    }

    if info.status == 401 || message.as_deref() == Some(EXPIRED_TOKEN_MESSAGE) {
        return Err(Error::Unauthorized(
            message.unwrap_or_else(|| EXPIRED_TOKEN_MESSAGE.to_owned()),
        ));
    }

    if info.status == 404 {
        return Err(Error::NotFound);
    }

    let success = (200..300).contains(&info.status);
    if !success {
        // Only a bad request is AniList's verdict on the request itself. A suspended API says
        // 403 with a GraphQL message too, and queued edits must outlive that (#370).
        return match message {
            Some(m) if matches!(info.status, 400 | 422) => Err(Error::GraphQL(m)),
            m => {
                let message = m.unwrap_or_else(|| snippet(body));
                tracing::warn!(status = info.status, "AniList error response: {message}");
                Err(Error::Server {
                    status: info.status,
                    message,
                })
            }
        };
    }

    let json = json.ok_or_else(|| {
        let s = snippet(body);
        tracing::warn!("AniList returned invalid JSON: {s}");
        Error::Parse(s)
    })?;
    let data_null = json.get("data").is_none_or(Value::is_null);
    if let Some(m) = message {
        // Partial data with errors is still an error for us unless data is present.
        if data_null {
            return Err(Error::GraphQL(m));
        }
    }
    match json.get("data") {
        Some(d) if !d.is_null() => Ok(d.clone()),
        _ => Err(Error::Parse("response has no data".into())),
    }
}

fn snippet(body: &str) -> String {
    let t = body.trim();
    if t.is_empty() {
        return "empty response".into();
    }
    let mut s: String = t.chars().take(200).collect();
    if t.chars().count() > 200 {
        s.push_str("...");
    }
    s
}

/// Map a reqwest transport error to a typed error.
pub(crate) fn from_reqwest(e: reqwest::Error) -> Error {
    let builder = e.is_builder();
    let decode = e.is_decode();
    let raw = e.without_url().to_string();
    tracing::warn!("AniList request failed: {raw}");
    if builder {
        Error::Config(raw)
    } else if decode {
        Error::Parse(raw)
    } else {
        Error::Offline(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(status: u16) -> ResponseInfo {
        ResponseInfo {
            status,
            ..Default::default()
        }
    }

    #[test]
    fn ok_returns_data() {
        let d = classify_response(&info(200), r#"{"data":{"Viewer":{"id":1}}}"#, 0).unwrap();
        assert_eq!(d["Viewer"]["id"], 1);
    }

    #[test]
    fn rate_limited_uses_retry_after_then_reset() {
        let mut i = info(429);
        i.retry_after = Some(42);
        let e = classify_response(
            &i,
            r#"{"errors":[{"message":"Too Many Requests.","status":429}]}"#,
            0,
        )
        .unwrap_err();
        assert_eq!(
            e,
            Error::RateLimited {
                retry_after: Some(Duration::from_secs(42))
            }
        );

        let mut i = info(429);
        i.ratelimit_reset = Some(1_000_060);
        let e = classify_response(&i, "", 1_000_000).unwrap_err();
        assert_eq!(
            e,
            Error::RateLimited {
                retry_after: Some(Duration::from_secs(60))
            }
        );

        // Reset in the past never underflows.
        i.ratelimit_reset = Some(5);
        assert_eq!(retry_after(&i, 100), Some(Duration::ZERO));
        assert_eq!(retry_after(&info(429), 0), None);
    }

    #[test]
    fn expired_token() {
        let body = r#"{"errors":[{"message":"Invalid token","status":400}],"data":null}"#;
        let e = classify_response(&info(400), body, 0).unwrap_err();
        assert_eq!(e, Error::Unauthorized(EXPIRED_TOKEN_MESSAGE.into()));
        let e = classify_response(&info(401), "", 0).unwrap_err();
        assert!(matches!(e, Error::Unauthorized(_)));
        // Same message with a 200.
        let e = classify_response(&info(200), body, 0).unwrap_err();
        assert!(matches!(e, Error::Unauthorized(_)));
    }

    #[test]
    fn not_found_and_server() {
        let body = r#"{"data":{"Media":null},"errors":[{"message":"Not Found.","status":404}]}"#;
        assert_eq!(
            classify_response(&info(404), body, 0).unwrap_err(),
            Error::NotFound
        );
        let e = classify_response(&info(502), "<html>Bad gateway</html>", 0).unwrap_err();
        assert!(matches!(e, Error::Server { status: 502, .. }));
        assert!(e.is_transient());
    }

    /// #370: a suspended API answers 403 with a GraphQL message. That is not a verdict on the
    /// request, so the queue must keep the edit.
    #[test]
    fn only_a_bad_request_is_a_rejection() {
        let body = r#"{"data":null,"errors":[{"message":"The AniList API has been temporarily disabled","status":403}]}"#;
        for status in [403, 408, 451] {
            let e = classify_response(&info(status), body, 0).unwrap_err();
            assert!(e.is_transient(), "{status}: {e:?}");
            assert!(matches!(e, Error::Server { status: s, .. } if s == status));
        }
        for status in [400, 422] {
            let e = classify_response(&info(status), body, 0).unwrap_err();
            assert!(matches!(e, Error::GraphQL(_)), "{status}: {e:?}");
        }
    }

    #[test]
    fn validation_rewritten() {
        let body = r#"{"errors":[{"message":"validation","status":400,"validation":{"scoreRaw":["The score raw may not be greater than 100."]}}],"data":null}"#;
        let e = classify_response(&info(400), body, 0).unwrap_err();
        assert_eq!(
            e,
            Error::GraphQL("The score raw may not be greater than 100.".into())
        );
        let e = classify_response(
            &info(200),
            r#"{"errors":[{"message":"Boom"}],"data":null}"#,
            0,
        )
        .unwrap_err();
        assert_eq!(e, Error::GraphQL("Boom".into()));
    }

    #[test]
    fn cloudflare_block() {
        let mut i = info(403);
        i.server = "ddos-guard".into();
        let e = classify_response(&i, "<html>challenge</html>", 0).unwrap_err();
        assert!(matches!(e, Error::CloudflareBlock { .. }));
        assert!(e.to_string().contains("blocked the request"));

        let mut i = info(503);
        i.server = "cloudflare".into();
        assert!(matches!(
            classify_response(&i, "<html>", 0).unwrap_err(),
            Error::CloudflareBlock { .. }
        ));

        // Cloudflare-fronted 429 with a JSON body is a plain rate limit.
        let mut i = info(429);
        i.server = "cloudflare".into();
        let e = classify_response(&i, r#"{"errors":[{"message":"Too Many Requests."}]}"#, 0)
            .unwrap_err();
        assert!(matches!(e, Error::RateLimited { .. }));
    }

    #[test]
    fn garbage_is_parse_error() {
        assert!(matches!(
            classify_response(&info(200), "not json", 0).unwrap_err(),
            Error::Parse(_)
        ));
        assert!(matches!(
            classify_response(&info(200), r#"{"data":null}"#, 0).unwrap_err(),
            Error::Parse(_)
        ));
    }
}
