//! Live smoke test of the built-in feed presets (U-1). Not run by default:
//! `cargo test -p seiton-torrent --test feeds_alive -- --ignored --nocapture`

use seiton_torrent::feed::{builtin_sources, extract_all, parse_rss};
use seiton_torrent::net::{FeedFetch, Http, ReqwestHttp, fetch_feed};

#[tokio::test]
#[ignore = "hits the real feeds"]
async fn feeds_alive() {
    let client = reqwest::Client::builder()
        .user_agent(concat!("Seiton/", env!("CARGO_PKG_VERSION")))
        .gzip(true)
        .build()
        .unwrap();
    let http = ReqwestHttp(client);
    let mut failures = Vec::new();
    for s in builtin_sources() {
        let urls = std::iter::once(s.latest_url.clone()).chain(
            s.search_url
                .iter()
                .map(|t| seiton_torrent::search::search_url(t, "frieren")),
        );
        for url in urls {
            let r = fetch_feed(&http as &dyn Http, &url, None, None).await;
            let count = match r {
                Ok(FeedFetch::Body { body, .. }) => match parse_rss(&body) {
                    Ok(f) => extract_all(&f, &s, &url, &[]).len(),
                    Err(e) => {
                        failures.push(format!("{url}: {e}"));
                        continue;
                    }
                },
                Ok(FeedFetch::NotModified) => 0,
                Err(e) => {
                    failures.push(format!("{url}: {e}"));
                    continue;
                }
            };
            println!("{:>4} items  {url}", count);
            if count == 0 {
                failures.push(format!("{url}: no items"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
