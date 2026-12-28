//! Client against a scripted local HTTP server (no real network).

use seiton_anilist::{
    Client, ClientConfig, Error, HttpConfig, ProxyConfig, ProxyKind, RateLimitConfig, UserRef,
};
use seiton_core::{AnimeId, EntryId, EntryPatch, ListStatus};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct Reply {
    status: &'static str,
    headers: &'static str,
    body: String,
}

fn reply(status: &'static str, headers: &'static str, body: &str) -> Reply {
    Reply {
        status,
        headers,
        body: body.to_owned(),
    }
}

/// Serves the scripted replies in order (one per connection); records raw requests.
async fn serve(script: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        for r in script {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buf = vec![0u8; 8192];
            loop {
                let n = s.read(&mut buf).await.unwrap();
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_string();
                if let Some(idx) = text.find("\r\n\r\n") {
                    let len = text[..idx]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if data.len() >= idx + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            seen2
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&data).to_string());
            let resp = format!(
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{}",
                r.status,
                r.body.len(),
                r.headers,
                r.body
            );
            s.write_all(resp.as_bytes()).await.unwrap();
        }
    });
    (base, seen)
}

fn client(endpoint: String, token: Option<&str>) -> Client {
    let mut cfg = ClientConfig {
        endpoint,
        token: token.map(str::to_owned),
        rate_limit: RateLimitConfig {
            per_minute: 6000,
            burst: 100,
        },
        ..Default::default()
    };
    cfg.http.proxy = ProxyConfig::Disabled;
    Client::new(cfg).unwrap()
}

const VIEWER: &str = r#"{"data":{"Viewer":{"id":5,"name":"zed","avatar":{"large":"https://a/l.png"},"mediaListOptions":{"scoreFormat":"POINT_10"}}}}"#;

#[tokio::test]
async fn viewer_sends_headers_and_body() {
    let (base, seen) = serve(vec![reply("200 OK", "", VIEWER)]).await;
    let v = client(base, Some("tok123")).viewer().await.unwrap();
    assert_eq!(v.name, "zed");
    let req = seen.lock().unwrap()[0].clone();
    assert!(req.starts_with("POST / HTTP/1.1"));
    let lower = req.to_ascii_lowercase();
    assert!(lower.contains("authorization: bearer tok123"));
    assert!(lower.contains(&format!("user-agent: seiton/{}", env!("CARGO_PKG_VERSION"))));
    assert!(req.contains("query Viewer"));
}

/// #243: a request keeps the token it started with across a 429 retry, and `viewer_as` uses
/// the token it is given without replacing the client's.
#[tokio::test]
async fn a_request_keeps_its_token() {
    let (base, seen) = serve(vec![
        reply(
            "429 Too Many Requests",
            "Retry-After: 1\r\n",
            r#"{"errors":[{"message":"Too Many Requests.","status":429}]}"#,
        ),
        reply("200 OK", "", VIEWER),
        reply("200 OK", "", VIEWER),
        reply("200 OK", "", VIEWER),
    ])
    .await;
    let c = client(base, Some("first"));
    let c2 = c.clone();
    let waiting = tokio::spawn(async move { c2.viewer().await });
    // The first attempt got its 429 and is backing off: another account's token arrives.
    while seen.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    c.set_token(Some("second".into()));
    waiting.await.unwrap().unwrap();
    c.viewer_as("third").await.unwrap();
    c.viewer().await.unwrap();
    let auth: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|r| {
            let lower = r.to_ascii_lowercase();
            let at = lower.find("authorization: bearer ").unwrap() + 22;
            lower[at..].lines().next().unwrap().trim().to_owned()
        })
        .collect();
    assert_eq!(auth, ["first", "first", "third", "second"]);
}

#[tokio::test]
async fn retries_429_with_retry_after_then_succeeds() {
    let (base, seen) = serve(vec![
        reply(
            "429 Too Many Requests",
            "Retry-After: 0\r\n",
            r#"{"errors":[{"message":"Too Many Requests.","status":429}]}"#,
        ),
        reply("200 OK", "", VIEWER),
    ])
    .await;
    let v = client(base, None).viewer().await.unwrap();
    assert_eq!(v.id, 5);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn long_429_surfaces_rate_limited() {
    let (base, _) = serve(vec![reply(
        "429 Too Many Requests",
        "Retry-After: 600\r\n",
        "{}",
    )])
    .await;
    let e = client(base, None).viewer().await.unwrap_err();
    assert_eq!(
        e,
        Error::RateLimited {
            retry_after: Some(Duration::from_secs(600))
        }
    );
}

#[tokio::test]
async fn expired_token_and_offline() {
    let (base, _) = serve(vec![reply(
        "400 Bad Request",
        "",
        r#"{"errors":[{"message":"Invalid token","status":400}],"data":null}"#,
    )])
    .await;
    let e = client(base, Some("old")).viewer().await.unwrap_err();
    assert!(matches!(e, Error::Unauthorized(m) if m.contains("expired")));

    let e = client("http://127.0.0.1:1".into(), None)
        .viewer()
        .await
        .unwrap_err();
    assert!(e.is_offline(), "{e:?}");
}

#[tokio::test]
async fn save_entry_sends_only_dirty_and_parses_response() {
    let resp = r#"{"data":{"SaveMediaListEntry":{"id":900,"status":"CURRENT","score":0,"progress":5,"repeat":0,"private":false,"notes":null,"startedAt":{},"completedAt":{},"updatedAt":1700000000,"media":{"id":42}}}}"#;
    let (base, seen) = serve(vec![reply("200 OK", "", resp)]).await;
    let patch = EntryPatch {
        progress: Some(5),
        ..Default::default()
    };
    let e = client(base, Some("t"))
        .save_entry(AnimeId(42), None, &patch)
        .await
        .unwrap();
    assert_eq!(e.remote_id, Some(EntryId(900)));
    assert_eq!(e.status, ListStatus::Current);
    assert_eq!(e.progress, 5);
    let req = seen.lock().unwrap()[0].clone();
    let body: serde_json::Value =
        serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(
        body["variables"],
        serde_json::json!({"mediaId": 42, "progress": 5})
    );
}

#[tokio::test]
async fn delete_looks_up_id_and_treats_404_as_success() {
    let entry = r#"{"data":{"MediaList":{"id":900,"status":"CURRENT","score":0,"progress":1,"media":{"id":42}}}}"#;
    let (base, seen) = serve(vec![
        reply("200 OK", "", entry),
        reply(
            "404 Not Found",
            "",
            r#"{"errors":[{"message":"Not Found.","status":404}],"data":null}"#,
        ),
    ])
    .await;
    client(base, Some("t"))
        .delete_entry(5, AnimeId(42), None)
        .await
        .unwrap();
    let reqs = seen.lock().unwrap().clone();
    assert!(reqs[0].contains("query MediaListEntry"));
    assert!(reqs[1].contains("DeleteMediaListEntry") && reqs[1].contains(r#""id":900"#));

    // Entry not on the list: nothing to delete, no second request.
    let (base, seen) = serve(vec![reply(
        "404 Not Found",
        "",
        r#"{"errors":[{"message":"Not Found.","status":404}],"data":null}"#,
    )])
    .await;
    client(base, Some("t"))
        .delete_entry(5, AnimeId(42), None)
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn fetch_list_follows_chunks() {
    let chunk = |has_next: bool, id: u32| {
        format!(
            r#"{{"data":{{"MediaListCollection":{{"hasNextChunk":{has_next},"lists":[{{"isCustomList":false,"entries":[{{"id":{id},"status":"PLANNING","score":0,"progress":0,"media":{{"id":{id},"title":{{"romaji":"T{id}"}}}}}}]}}]}}}}}}"#
        )
    };
    let (base, seen) = serve(vec![
        reply("200 OK", "", &chunk(true, 1)),
        reply("200 OK", "", &chunk(false, 2)),
    ])
    .await;
    let items = client(base, Some("t"))
        .fetch_list(&UserRef::Id(5))
        .await
        .unwrap();
    assert_eq!(items.len(), 2);
    let reqs = seen.lock().unwrap().clone();
    assert!(reqs[0].contains(r#""chunk":1"#) && reqs[1].contains(r#""chunk":2"#));
}

#[test]
fn proxy_config_builds() {
    let mk = |kind| HttpConfig {
        proxy: ProxyConfig::Custom {
            kind,
            host: "proxy.local".into(),
            port: 1080,
            username: Some("u".into()),
            password: Some("hunter2".into()),
        },
        ..Default::default()
    };
    assert_eq!(
        mk(ProxyKind::Socks5).proxy.url().as_deref(),
        Some("socks5h://proxy.local:1080")
    );
    assert_eq!(
        mk(ProxyKind::Http).proxy.url().as_deref(),
        Some("http://proxy.local:1080")
    );
    let shown = format!("{:?}", mk(ProxyKind::Socks5));
    assert!(
        shown.contains("proxy.local") && !shown.contains("hunter2"),
        "{shown}"
    );
    mk(ProxyKind::Socks5).build_client().unwrap();
    mk(ProxyKind::Http).build_client().unwrap();
    assert!(HttpConfig::default().user_agent.starts_with("Seiton/"));
}
