//! Info hashes, magnet links and a minimal bencode reader (5.6, 14.4).

use crate::util::{sha1_hex, url_encode};

/// Default trackers appended to generated magnets (5.6).
pub const DEFAULT_TRACKERS: &[&str] = &[
    "http://nyaa.tracker.wf:7777/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
];

/// Normalize a hash: 40 hex (lowercased) or 32 base32 (decoded to hex).
pub fn normalize_hash(h: &str) -> Option<String> {
    let h = h.trim();
    if h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(h.to_ascii_lowercase());
    }
    if h.len() == 32 {
        return base32_decode(h).map(|b| b.iter().map(|x| format!("{x:02x}")).collect());
    }
    None
}

fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = Vec::with_capacity(20);
    for c in s.bytes() {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        bits = (bits << 5) | u64::from(v);
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    (out.len() == 20).then_some(out)
}

/// `xt=urn:btih:<h>` of a magnet URI. Of more than one the last, the one the torrent clients
/// take.
pub fn extract_info_hash(magnet: &str) -> Option<String> {
    let query = magnet.split_once('?')?.1.split('#').next()?;
    query
        .split('&')
        .filter_map(|param| {
            let (key, value) = param.split_once('=')?;
            let value = value.replace("%3A", ":").replace("%3a", ":");
            let urn = value.get(.."urn:btih:".len())?;
            (key.eq_ignore_ascii_case("xt") && urn.eq_ignore_ascii_case("urn:btih:"))
                .then(|| normalize_hash(&value[urn.len()..]))?
        })
        .next_back()
}

/// `magnet:?xt=urn:btih:{hash}&dn={title}&tr=...`.
pub fn build_magnet(hash: &str, title: &str, trackers: &[String]) -> String {
    let mut s = format!("magnet:?xt=urn:btih:{hash}");
    if !title.is_empty() {
        s.push_str("&dn=");
        s.push_str(&url_encode(title));
    }
    let defaults: Vec<String>;
    let list = if trackers.is_empty() {
        defaults = DEFAULT_TRACKERS.iter().map(|s| s.to_string()).collect();
        &defaults
    } else {
        trackers
    };
    for t in list {
        s.push_str("&tr=");
        s.push_str(&url_encode(t));
    }
    s
}

/// A parsed bencode value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bencode {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Bencode>),
    /// Keys in document order.
    Dict(Vec<(Vec<u8>, Bencode)>),
}

impl Bencode {
    pub fn get(&self, key: &str) -> Option<&Bencode> {
        match self {
            Bencode::Dict(d) => d.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<String> {
        match self {
            Bencode::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Bencode::Int(i) => Some(*i),
            _ => None,
        }
    }
}

/// Parse one value at `pos`; returns the value and the end offset.
fn parse_at(d: &[u8], pos: usize, depth: usize) -> Option<(Bencode, usize)> {
    if depth > 64 {
        return None;
    }
    match *d.get(pos)? {
        b'i' => {
            let end = pos + d[pos..].iter().position(|&c| c == b'e')?;
            let n = std::str::from_utf8(&d[pos + 1..end]).ok()?.parse().ok()?;
            Some((Bencode::Int(n), end + 1))
        }
        b'l' => {
            let mut p = pos + 1;
            let mut v = Vec::new();
            while *d.get(p)? != b'e' {
                let (x, np) = parse_at(d, p, depth + 1)?;
                v.push(x);
                p = np;
            }
            Some((Bencode::List(v), p + 1))
        }
        b'd' => {
            let mut p = pos + 1;
            let mut v = Vec::new();
            while *d.get(p)? != b'e' {
                let (k, np) = parse_at(d, p, depth + 1)?;
                let Bencode::Bytes(k) = k else { return None };
                let (x, np2) = parse_at(d, np, depth + 1)?;
                v.push((k, x));
                p = np2;
            }
            Some((Bencode::Dict(v), p + 1))
        }
        b'0'..=b'9' => {
            let colon = pos + d[pos..].iter().position(|&c| c == b':')?;
            let len: usize = std::str::from_utf8(&d[pos..colon]).ok()?.parse().ok()?;
            let start = colon + 1;
            let end = start.checked_add(len)?;
            Some((Bencode::Bytes(d.get(start..end)?.to_vec()), end))
        }
        _ => None,
    }
}

pub fn parse_bencode(d: &[u8]) -> Option<Bencode> {
    parse_at(d, 0, 0).map(|(v, _)| v)
}

/// A file inside a `.torrent`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TorrentFileEntry {
    pub index: u32,
    pub path: String,
    pub size: u64,
}

/// What Seiton reads from a `.torrent` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TorrentMeta {
    /// SHA-1 of the bencoded `info` value, lowercase hex.
    pub info_hash: String,
    pub name: String,
    pub files: Vec<TorrentFileEntry>,
}

/// Parse a `.torrent`: top-level dict with `info` (D-33). `None` = invalid.
pub fn parse_torrent(d: &[u8]) -> Option<TorrentMeta> {
    if d.first() != Some(&b'd') {
        return None;
    }
    let mut p = 1;
    let mut info: Option<(Bencode, usize, usize)> = None;
    while *d.get(p)? != b'e' {
        let (k, np) = parse_at(d, p, 1)?;
        let (v, np2) = parse_at(d, np, 1)?;
        if k == Bencode::Bytes(b"info".to_vec()) {
            info = Some((v, np, np2));
        }
        p = np2;
    }
    let (info, start, end) = info?;
    if !matches!(info, Bencode::Dict(_)) {
        return None;
    }
    let name = info
        .get("name")
        .and_then(Bencode::as_str)
        .unwrap_or_default();
    let mut files = Vec::new();
    if let Some(Bencode::List(list)) = info.get("files") {
        for (i, f) in list.iter().enumerate() {
            let size = f
                .get("length")
                .and_then(Bencode::as_int)
                .unwrap_or(0)
                .max(0) as u64;
            let path = match f.get("path") {
                Some(Bencode::List(parts)) => parts
                    .iter()
                    .filter_map(Bencode::as_str)
                    .collect::<Vec<_>>()
                    .join("/"),
                _ => String::new(),
            };
            files.push(TorrentFileEntry {
                index: i as u32,
                path: format!("{name}/{path}"),
                size,
            });
        }
    } else {
        let size = info
            .get("length")
            .and_then(Bencode::as_int)
            .unwrap_or(0)
            .max(0) as u64;
        files.push(TorrentFileEntry {
            index: 0,
            path: name.clone(),
            size,
        });
    }
    Some(TorrentMeta {
        info_hash: sha1_hex(&d[start..end]),
        name,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn hashes() {
        assert_eq!(
            extract_info_hash(&format!("magnet:?xt=urn:btih:{}&dn=x", H.to_uppercase())),
            Some(H.to_string())
        );
        // base32 of 20 zero bytes
        assert_eq!(
            extract_info_hash("magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
            Some("0".repeat(40))
        );
        assert_eq!(extract_info_hash("magnet:?dn=x"), None);
        let other = "f".repeat(40);
        for magnet in [
            format!("magnet:?xt=urn:btih:{other}&xt=urn:btih:{H}"),
            format!("magnet:?dn=xt=urn:btih:{other}&xt=urn:btih:{H}"),
            format!("magnet:?xt=urn%3Abtih%3A{H}&xt=urn:btmh:1220{other}"),
        ] {
            assert_eq!(extract_info_hash(&magnet).as_deref(), Some(H), "{magnet}");
        }
        let m = build_magnet(H, "a b", &[]);
        assert!(m.starts_with(&format!(
            "magnet:?xt=urn:btih:{H}&dn=a%20b&tr=http%3A%2F%2F"
        )));
        assert_eq!(m.matches("&tr=").count(), 5);
    }

    #[test]
    fn torrent_file() {
        let info = b"d6:lengthi10e4:name5:a.mkv12:piece lengthi16384ee";
        let mut t = b"d8:announce3:url4:info".to_vec();
        t.extend_from_slice(info);
        t.push(b'e');
        let m = parse_torrent(&t).unwrap();
        assert_eq!(m.info_hash, sha1_hex(info));
        assert_eq!(m.name, "a.mkv");
        assert_eq!(m.files[0].size, 10);
        assert!(parse_torrent(b"<!DOCTYPE html>").is_none());
        assert!(parse_torrent(b"d3:fooi1ee").is_none());
        let multi = b"d4:infod5:filesld6:lengthi5e4:pathl5:a.mkveed6:lengthi7e4:pathl1:s5:b.mkveee4:name1:Xee";
        let m = parse_torrent(multi).unwrap();
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.files[1].path, "X/s/b.mkv");
    }
}
