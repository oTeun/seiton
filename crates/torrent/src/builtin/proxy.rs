//! The proxy of the built-in client, the app's (SET-ADV-01) or its own (SET-TOR-01, #392): with
//! one set, nothing of the client goes around it, and when that is impossible the client does
//! not run.
//!
//! librqbit sends peers and HTTP trackers through a SOCKS5 proxy. The rest is switched off
//! ([`super::engine`]), and UDP trackers are taken out of everything the engine is given: it
//! can only turn off all trackers or none.

use crate::clients::{ClientError, ClientResult};
use crate::util::url_encode;
use reqwest::Url;
use seiton_store::settings::{ProxyKind, ProxySettings};
use std::fmt;

/// On a torrent: nobody can be asked for peers.
pub(super) const NO_HTTP_TRACKER: &str = "No HTTP tracker.";

/// The URL of a SOCKS5 proxy that librqbit can use. It holds the password, so it is never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct Socks5(String);

impl Socks5 {
    pub(crate) fn url(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Socks5 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Socks5(..)")
    }
}

/// How the engine reaches the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Direct,
    Socks5(Socks5),
    /// Not at all, and why.
    Blocked(&'static str),
}

impl Route {
    pub fn new(p: &ProxySettings) -> Self {
        match p.kind {
            ProxyKind::None => Route::Direct,
            ProxyKind::Http => Route::Blocked("Needs a SOCKS5 proxy."),
            ProxyKind::Socks5 => match socks5(p) {
                Ok(proxy) => Route::Socks5(proxy),
                Err(e) => Route::Blocked(e),
            },
        }
    }
}

/// Strict, because the HTTP client inside librqbit connects directly, without a word, when it
/// cannot read the proxy's URL.
fn socks5(p: &ProxySettings) -> Result<Socks5, &'static str> {
    if p.host.is_empty() || p.port == 0 {
        return Err("The proxy is incomplete.");
    }
    // librqbit looks `[::1]` up as a name for peers, brackets included.
    if p.host.contains(':') {
        return Err("IPv6 proxies are not supported.");
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_".contains(c);
    if p.host.len() > 255 || !p.host.chars().all(plain) {
        return Err("Invalid proxy host.");
    }
    // socks5h: the proxy looks names up, not this computer.
    if p.username.is_empty() {
        return Ok(Socks5(format!("socks5h://{}:{}", p.host, p.port)));
    }
    // Not in the keyring, or it could not be read.
    if p.password.is_empty() {
        return Err("The proxy password is missing.");
    }
    // The HTTP client decodes them and the part for peers does not, so what a URL has to encode
    // is only right for one of the two.
    let same_encoded = |s: &str| {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"!$&'()*+,-._~".contains(&b);
        s.len() <= 255 && s.bytes().all(plain)
    };
    if !same_encoded(&p.username) || !same_encoded(&p.password) {
        return Err("Unsupported characters in the proxy login.");
    }
    let ProxySettings {
        host,
        port,
        username,
        password,
        ..
    } = p;
    Ok(Socks5(format!(
        "socks5h://{username}:{password}@{host}:{port}"
    )))
}

/// The trackers that go through the proxy, each once, read as librqbit reads them.
fn http_trackers<'a>(trackers: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut http = Vec::new();
    for tracker in trackers {
        if let Ok(url) = Url::parse(tracker)
            && matches!(url.scheme(), "http" | "https")
            && !http.contains(&url.to_string())
        {
            http.push(url.into());
        }
    }
    http
}

/// A `.torrent` without its trackers, and the ones to give to the engine next to it.
pub(super) fn torrent_for_proxy(bytes: &[u8]) -> ClientResult<(Vec<u8>, Vec<String>)> {
    let torrent = librqbit::torrent_from_bytes(bytes)
        .map_err(|e| ClientError::Rejected(format!("Invalid torrent file: {e}")))?;
    // Also the single `announce`, which librqbit skips when there is a list: here the list can
    // be all UDP.
    let trackers = (torrent.announce_list.iter().flatten())
        .chain(&torrent.announce)
        .filter_map(|t| std::str::from_utf8(t.as_ref()).ok());
    let trackers = http_trackers(trackers);
    // The bytes themselves, so the hash stays the same.
    Ok((torrent_file(torrent.info.raw_bytes.as_ref(), &[]), trackers))
}

fn magnet_trackers(magnet: &str) -> Vec<String> {
    librqbit::Magnet::parse(magnet).map_or_else(|_| Vec::new(), |m| m.trackers)
}

/// The magnet for the engine, `None` without a tracker that is left. Written anew: only the hash
/// and the trackers matter for the metadata.
pub(super) fn magnet_for_proxy(hash: &str, magnet: &str) -> Option<String> {
    let all = magnet_trackers(magnet);
    let trackers = http_trackers(all.iter().map(String::as_str));
    (!trackers.is_empty()).then(|| {
        let tr = |t: &String| format!("&tr={}", url_encode(t));
        let trackers: String = trackers.iter().map(tr).collect();
        format!("magnet:?xt=urn:btih:{hash}{trackers}")
    })
}

/// The `.torrent` the engine made of a magnet it got from [`magnet_for_proxy`], with every
/// tracker of the original: without a proxy they count again.
pub(super) fn with_trackers_of(magnet: &str, torrent: &[u8]) -> Option<Vec<u8>> {
    let info = librqbit::torrent_from_bytes(torrent).ok()?.info.raw_bytes;
    Some(torrent_file(info.as_ref(), &magnet_trackers(magnet)))
}

fn torrent_file(info: &[u8], trackers: &[String]) -> Vec<u8> {
    let mut out = b"d".to_vec();
    if !trackers.is_empty() {
        let list: String = (trackers.iter())
            .map(|t| format!("l{}:{t}e", t.len()))
            .collect();
        out.extend(format!("13:announce-listl{list}e").bytes());
    }
    out.extend(b"4:info");
    out.extend(info);
    out.push(b'e');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(host: &str, port: u16, username: &str, password: &str) -> ProxySettings {
        ProxySettings {
            kind: ProxyKind::Socks5,
            host: host.into(),
            port,
            username: username.into(),
            password: password.into(),
            ..Default::default()
        }
    }

    fn url(p: &ProxySettings) -> Result<String, &'static str> {
        match Route::new(p) {
            Route::Socks5(proxy) => Ok(proxy.url().into()),
            Route::Blocked(e) => Err(e),
            Route::Direct => panic!("a proxy is set"),
        }
    }

    #[test]
    fn a_socks5_proxy_becomes_a_url() {
        let url = |host: &str, user: &str, pass: &str| url(&settings(host, 1080, user, pass));
        for host in ["127.0.0.1", "proxy.lan", "my_proxy-1"] {
            let expected = format!("socks5h://{host}:1080");
            assert_eq!(url(host, "", ""), Ok(expected.clone()));
            // The field is still filled, but nobody logs in without a name.
            assert_eq!(url(host, "", "p@ss"), Ok(expected));
        }
        let login = "aZ9!$&'()*+,-._~";
        let full = url("proxy.lan", login, login).unwrap();
        assert_eq!(full, format!("socks5h://{login}:{login}@proxy.lan:1080"));
        // The same on both ways: as written, and decoded.
        let parsed = Url::parse(&full).unwrap();
        assert_eq!((parsed.username(), parsed.password()), (login, Some(login)));
        assert_eq!(parsed.host_str(), Some("proxy.lan"));
        assert_eq!(parsed.port(), Some(1080));
    }

    /// Whatever cannot be used stops the client; nothing is left out or falls back.
    #[test]
    fn what_librqbit_cannot_use_is_blocked() {
        let none = ProxySettings {
            kind: ProxyKind::None,
            ..settings("proxy.lan", 1080, "me", "secret")
        };
        assert_eq!(Route::new(&none), Route::Direct);
        let http = ProxySettings {
            kind: ProxyKind::Http,
            ..none
        };
        assert_eq!(Route::new(&http), Route::Blocked("Needs a SOCKS5 proxy."));

        let incomplete = Err("The proxy is incomplete.");
        assert_eq!(url(&settings("", 1080, "", "")), incomplete);
        assert_eq!(url(&settings("proxy.lan", 0, "", "")), incomplete);
        for host in ["[::1]", "::1", "127.0.0.1:1080"] {
            let e = Err("IPv6 proxies are not supported.");
            assert_eq!(url(&settings(host, 1080, "", "")), e, "{host}");
        }
        for host in ["a b", "a/b", "me@proxy", "a?b", "a#b", "pröxy", "a%41"] {
            let e = Err("Invalid proxy host.");
            assert_eq!(url(&settings(host, 1080, "", "")), e, "{host}");
        }
        let e = Err("The proxy password is missing.");
        assert_eq!(url(&settings("proxy.lan", 1080, "me", "")), e);
        let long = "x".repeat(256);
        for odd in [
            "p@ss", "p:ss", "p/ss", "p%ss", "p%41", "p#ss", "p ss", "é", &long,
        ] {
            let e = Err("Unsupported characters in the proxy login.");
            assert_eq!(url(&settings("proxy.lan", 1080, "me", odd)), e, "{odd}");
            assert_eq!(url(&settings("proxy.lan", 1080, odd, "secret")), e, "{odd}");
        }
    }

    /// The client's own choice next to what the app has.
    #[test]
    fn the_choice_of_the_client_counts() {
        use crate::settings::{BuiltinProxy, BuiltinProxyKind};
        let app = settings("app.lan", 1, "", "");
        let http = ProxySettings {
            kind: ProxyKind::Http,
            ..app.clone()
        };
        let route = |kind, app: &ProxySettings| {
            let own = BuiltinProxy {
                kind,
                host: "own.lan".into(),
                port: 2,
                username: "me".into(),
            };
            Route::new(&own.effective("secret", app))
        };
        let through = |url: &str| Route::Socks5(Socks5(url.into()));
        let own = through("socks5h://me:secret@own.lan:2");
        let none = ProxySettings::default();
        for (app, same) in [
            (&none, Route::Direct),
            (&app, through("socks5h://app.lan:1")),
            (&http, Route::Blocked("Needs a SOCKS5 proxy.")),
        ] {
            assert_eq!(route(BuiltinProxyKind::App, app), same);
            assert_eq!(route(BuiltinProxyKind::Socks5, app), own);
            assert_eq!(route(BuiltinProxyKind::None, app), Route::Direct);
        }
        // Nothing of the app's fills a gap.
        let empty = BuiltinProxy {
            kind: BuiltinProxyKind::Socks5,
            ..Default::default()
        };
        let incomplete = Route::Blocked("The proxy is incomplete.");
        assert_eq!(Route::new(&empty.effective("", &app)), incomplete);
    }

    #[test]
    fn the_password_is_never_shown() {
        let p = settings("proxy.lan", 1080, "me", "hunter2");
        let route = Route::new(&p);
        assert!(matches!(route, Route::Socks5(_)));
        let shown = format!("{route:?} {p:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        for bad in ["hunter2 ", "hunter2@"] {
            let e = url(&settings("proxy.lan", 1080, "me", bad)).unwrap_err();
            assert!(!e.contains("hunter2"));
        }
    }

    const INFO: &str = "d6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:\
                        xxxxxxxxxxxxxxxxxxxxe";

    fn hash(torrent: &[u8]) -> String {
        let torrent = librqbit::torrent_from_bytes(torrent).unwrap();
        torrent.info_hash.as_string()
    }

    fn announced(torrent: &[u8]) -> Vec<String> {
        let torrent = librqbit::torrent_from_bytes(torrent).unwrap();
        let all = torrent.iter_announce();
        all.map(|t| String::from_utf8_lossy(t.as_ref()).into_owned())
            .collect()
    }

    #[test]
    fn a_torrent_keeps_its_hash_and_its_http_trackers() {
        let text = |s: &str| format!("{}:{s}", s.len());
        let tier = |all: &[&str]| {
            let all: String = all.iter().map(|t| text(t)).collect();
            format!("l{all}e")
        };
        let torrent = |announce: &str, tiers: &[&[&str]]| {
            let tiers: String = tiers.iter().map(|t| tier(t)).collect();
            format!(
                "d8:announce{}13:announce-listl{tiers}e4:info{INFO}e",
                text(announce)
            )
        };
        let own = hash(format!("d4:info{INFO}e").as_bytes());
        let read = |torrent: &str| {
            let (bytes, trackers) = torrent_for_proxy(torrent.as_bytes()).unwrap();
            assert_eq!(hash(&bytes), own);
            assert!(announced(&bytes).is_empty(), "the engine sees no other");
            trackers
        };
        let mixed = torrent(
            "udp://a.test:1/announce",
            &[
                &["udp://a.test:1/announce", "http://b.test:2/announce"],
                &["https://c.test/x?key=1", "wss://d.test", "nonsense"],
                &[
                    "UDP://e.test:3",
                    " udp://f.test:4",
                    "http://b.test:2/announce",
                ],
            ],
        );
        assert_eq!(
            read(&mixed),
            ["http://b.test:2/announce", "https://c.test/x?key=1"]
        );
        // The one librqbit would skip.
        let single = torrent("http://a.test/announce", &[&["udp://b.test:1"]]);
        assert_eq!(read(&single), ["http://a.test/announce"]);
        assert!(read(&torrent("udp://a.test:1", &[&["udp://b.test:1"]])).is_empty());
        assert!(read(&format!("d4:info{INFO}e")).is_empty());
        assert!(torrent_for_proxy(b"nonsense").is_err());
    }

    #[test]
    fn a_magnet_keeps_its_hash_and_its_http_trackers() {
        let own = "a".repeat(40);
        let magnet = |tr: &str| format!("magnet:?xt=urn:btih:{own}&dn=Show&so=0{tr}");
        let read = |tr: &str| {
            let read = magnet_for_proxy(&own, &magnet(tr))?;
            let parsed = librqbit::Magnet::parse(&read).unwrap();
            assert_eq!(parsed.as_id20().unwrap().as_string(), own);
            Some(parsed.trackers)
        };
        assert_eq!(
            read("&tr=udp%3A%2F%2Fa.test%3A1&tr=http%3A%2F%2Fb.test%2Fannounce&tr=UDP://c.test:2"),
            Some(vec!["http://b.test/announce".to_string()])
        );
        // A tracker cannot bring another one along.
        assert_eq!(
            read("&tr=http%3A%2F%2Fb.test%2F%3Fa%3D1%26tr%3Dudp%3A%2F%2Fc.test%3A2"),
            Some(vec!["http://b.test/?a=1&tr=udp://c.test:2".to_string()])
        );
        assert_eq!(read("&tr=udp://a.test:1"), None);
        assert_eq!(read(""), None);
    }

    #[test]
    fn a_resolved_magnet_is_stored_with_all_its_trackers() {
        let own = hash(format!("d4:info{INFO}e").as_bytes());
        let magnet =
            format!("magnet:?xt=urn:btih:{own}&tr=udp://a.test:1&tr=http://b.test/announce");
        let engine = torrent_file(INFO.as_bytes(), &["http://b.test/announce".into()]);
        let stored = with_trackers_of(&magnet, &engine).unwrap();
        assert_eq!(hash(&stored), own);
        assert_eq!(
            announced(&stored),
            ["udp://a.test:1", "http://b.test/announce"]
        );
        let bare = with_trackers_of(&format!("magnet:?xt=urn:btih:{own}"), &engine).unwrap();
        assert!(announced(&bare).is_empty());
    }
}
