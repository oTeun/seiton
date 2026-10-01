//! Small pure helpers ported from Taiga (`base/string.cpp`, `base/file.cpp`,
//! `track/episode_util.cpp`) and Seanime (`util/parsing.go`): sizes, resolutions, dates,
//! entities, URL encoding, file names.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// Taiga `InStr(str, left, right)`: text after the first `left` up to the first `right`; `""`
/// when `left` is missing; the rest of the string when `right` is empty (quirk kept).
pub fn between<'a>(s: &'a str, left: &str, right: &str) -> &'a str {
    let Some(i) = s.find(left) else { return "" };
    let rest = &s[i + left.len()..];
    if right.is_empty() {
        return rest;
    }
    match rest.find(right) {
        Some(j) => &rest[..j],
        None => "",
    }
}

/// Taiga `ParseSizeString` with D-10 (`B/K/M/G/T` accepted as binary units).
pub fn parse_size(s: &str) -> u64 {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let unit = unit.trim_matches(|c| matches!(c, '\r' | '\n' | '\t' | ' '));
    let mult: f64 = match unit.to_ascii_lowercase().as_str() {
        "kb" => 1e3,
        "kib" | "k" => 1024.0,
        "mb" => 1e6,
        "mib" | "m" => 1_048_576.0,
        "gb" => 1e9,
        "gib" | "g" => 1_073_741_824.0,
        "tb" => 1e12,
        "tib" | "t" => 1_099_511_627_776.0,
        _ => 1.0,
    };
    (mult * atof(num)) as u64
}

/// C `atof` on a `[0-9.]*` prefix (`""` = 0).
fn atof(s: &str) -> f64 {
    let mut end = 0;
    let mut dot = false;
    for (i, c) in s.char_indices() {
        if c.is_ascii_digit() {
            end = i + 1;
        } else if c == '.' && !dot {
            dot = true;
            end = i + 1;
        } else {
            break;
        }
    }
    s[..end].trim_end_matches('.').parse().unwrap_or(0.0)
}

/// Taiga `ToSizeString`: one decimal, binary units.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ];
    for (div, unit) in UNITS {
        if bytes >= div {
            return format!("{:.1} {unit}", bytes as f64 / div as f64);
        }
    }
    format!("{bytes} bytes")
}

/// Seanime `util.StringToBytes` (all units binary). `None` = unparsable.
pub fn parse_bytes(s: &str) -> Option<i64> {
    let s = s.trim().to_ascii_uppercase().replace("IB", "B");
    if s.is_empty() {
        return Some(0);
    }
    for (suffix, mult) in [
        ("TB", 1024f64.powi(4)),
        ("GB", 1024f64.powi(3)),
        ("MB", 1024f64.powi(2)),
        ("KB", 1024.0),
        ("B", 1.0),
    ] {
        if let Some(n) = s.strip_suffix(suffix) {
            return n.trim().parse::<f64>().ok().map(|v| (v * mult) as i64);
        }
    }
    s.parse::<f64>().ok().map(|v| v as i64)
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Taiga `GetVideoResolutionHeight` (branch structure ported as is).
pub fn resolution_height(s: &str) -> u32 {
    let len = s.chars().count();
    if len > 6 && s.contains('x') {
        let ok = s.chars().all(|c| c == 'x' || c.is_ascii_digit());
        if !ok {
            return 0;
        }
        let after = s.rsplit_once('x').map_or("", |(_, b)| b);
        return after.parse().unwrap_or(0);
    } else if len > 3 && len <= 6 && s.ends_with('p') {
        let n = &s[..s.len() - 1];
        if all_digits(n) {
            return n.parse().unwrap_or(0);
        }
        return 0;
    }
    match s {
        "1080" => 1080,
        "720" => 720,
        "480" => 480,
        _ => 0,
    }
}

/// Taiga `NormalizeVideoResolution`.
pub fn normalize_video_resolution(s: &str) -> String {
    match resolution_height(s) {
        0 => s.to_string(),
        h => format!("{h}p"),
    }
}

/// Seanime `ExtractResolutionInt` with the D-11 fix (`^\d{3,4}[pP]$` returns the digits).
pub fn rule_resolution_int(s: &str) -> u32 {
    match seiton_matching::extract_resolution_int(s) {
        0 => {
            let t = s.trim();
            let digits = t.strip_suffix(['p', 'P']).unwrap_or("");
            if (3..=4).contains(&digits.len()) && all_digits(digits) {
                digits.parse().unwrap_or(0)
            } else {
                0
            }
        }
        n => n,
    }
}

/// C `atoi`: whitespace, sign, digits; anything else stops; no digits = 0.
pub fn atoi(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for b in rest.bytes() {
        if !b.is_ascii_digit() {
            break;
        }
        v = v.saturating_mul(10).saturating_add(i64::from(b - b'0'));
    }
    if neg { -v } else { v }
}

/// Taiga `InStr` case-insensitive (ASCII): -1 when `hay` is empty (even for an empty needle),
/// 0 for an empty needle, else the index.
pub fn find_ci(hay: &str, needle: &str) -> i64 {
    if hay.is_empty() {
        return -1;
    }
    if needle.is_empty() {
        return 0;
    }
    let h = hay.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    h.find(&n).map_or(-1, |i| i as i64)
}

/// `wcsnicmp(a, b, n)` on chars (ASCII case folding).
pub fn cmp_ignore_case_n(a: &str, b: &str, n: usize) -> std::cmp::Ordering {
    let a = a.chars().take(n).map(|c| c.to_ascii_lowercase());
    let b = b.chars().take(n).map(|c| c.to_ascii_lowercase());
    a.cmp(b)
}

/// Taiga `LimitText`: first `n` chars, no ellipsis.
pub fn limit_text(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

const URL_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Taiga `Url::Encode`: UTF-8 percent-encoding, unreserved kept, space = `%20`.
pub fn url_encode(s: &str) -> String {
    utf8_percent_encode(s, URL_SET).to_string()
}

/// URL host (lowercase), empty when unparsable.
pub fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = if host.starts_with('[') {
        host
    } else {
        host.split(':').next().unwrap_or("")
    };
    host.to_ascii_lowercase()
}

/// Accept only http(s)/magnet links from feeds (edge case 28).
pub fn is_safe_link(s: &str) -> bool {
    let l = s.trim_start().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("magnet:")
}

// ---- entities ---------------------------------------------------------------------------

const NAMED: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("hellip", '…'),
    ("mdash", '—'),
    ("ndash", '–'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("laquo", '«'),
    ("raquo", '»'),
    ("copy", '©'),
    ("reg", '®'),
    ("trade", '™'),
    ("deg", '°'),
    ("times", '×'),
    ("middot", '·'),
    ("bull", '•'),
    ("eacute", 'é'),
    ("egrave", 'è'),
    ("agrave", 'à'),
    ("aacute", 'á'),
    ("ouml", 'ö'),
    ("uuml", 'ü'),
    ("auml", 'ä'),
    ("star", '☆'),
];

/// Decode one entity at the start of `s` (which starts with `&`): (bytes consumed, char).
pub(crate) fn decode_entity(s: &str, html: bool) -> Option<(usize, char)> {
    let end = s[..s.len().min(12)].find(';')?;
    let name = &s[1..end];
    let ch = if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse().ok()?
        };
        char::from_u32(code)?
    } else {
        let table = if html { NAMED } else { &NAMED[..5] };
        table.iter().find(|(n, _)| *n == name)?.1
    };
    Some((end + 1, ch))
}

/// Decode named/numeric entities; unknown ones stay literal.
pub fn decode_entities(s: &str, html: bool) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match decode_entity(rest, html) {
            Some((n, c)) => {
                out.push(c);
                rest = &rest[n..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Escape `& < > " '` for XML output.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

// ---- dates ------------------------------------------------------------------------------

/// RFC 2822 (`Fri, 29 Mar 2024 16:35:00 -0000`) with a tolerant fallback; unix seconds.
pub fn parse_rfc822(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(d) = chrono::DateTime::parse_from_rfc2822(s) {
        return Some(d.timestamp());
    }
    // Tolerant: optional weekday, 2-digit year, GMT/UT/UTC/Z or numeric offset.
    let s = s.split_once(',').map_or(s, |(_, r)| r).trim();
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let day: u32 = parts[0].parse().ok()?;
    let month = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|m| parts[1].to_ascii_lowercase().starts_with(m))? as u32
        + 1;
    let mut year: i32 = parts[2].parse().ok()?;
    if year < 100 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut hms = parts[3].split(':').map(|p| p.parse::<u32>().unwrap_or(0));
    let (h, m, sec) = (
        hms.next().unwrap_or(0),
        hms.next().unwrap_or(0),
        hms.next().unwrap_or(0),
    );
    let offset = parts.get(4).map_or(0, |z| parse_offset(z));
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let t = date.and_hms_opt(h, m, sec)?.and_utc().timestamp();
    Some(t - offset)
}

fn parse_offset(z: &str) -> i64 {
    let z = z.trim();
    if let Some(rest) = z.strip_prefix(['+', '-']) {
        let sign = if z.starts_with('-') { -1 } else { 1 };
        if rest.len() == 4 && all_digits(rest) {
            let h: i64 = rest[..2].parse().unwrap_or(0);
            let m: i64 = rest[2..].parse().unwrap_or(0);
            return sign * (h * 3600 + m * 60);
        }
    }
    0
}

/// `YYYY-MM-DD HH:MM` in a zone `utc_offset_secs` east of UTC.
pub fn format_local(unix: i64, utc_offset_secs: i32) -> String {
    chrono::DateTime::from_timestamp(unix + i64::from(utc_offset_secs), 0)
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// RFC 3339 UTC.
pub fn format_rfc3339(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

// ---- file names -------------------------------------------------------------------------

/// Taiga `ValidateFileName` + Windows reserved names (14.3.1).
pub fn sanitize_file_name(s: &str) -> String {
    let removed: String = s
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .filter(|c| !c.is_control())
        .collect();
    let t = removed
        .trim_start()
        .trim_end_matches([' ', '.'])
        .to_string();
    let mut out = String::with_capacity(t.len());
    let mut prev_space = false;
    for c in t.chars() {
        if c == ' ' {
            if !prev_space {
                out.push(c);
            }
            prev_space = true;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    let upper = out.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        out.push('_');
    }
    out
}

/// Seanime rule-editor folder sanitizing (13.9): unsafe chars, `.`, `!`, `` ` `` become
/// spaces; `Untitled` when empty.
pub fn sanitize_folder_title(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if matches!(
                c,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '.' | '!' | '`'
            ) || c.is_control()
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = collapsed.trim_matches('.').trim().to_string();
    if t.is_empty() { "Untitled".into() } else { t }
}

/// Case-insensitive Levenshtein distance (unit costs).
pub fn levenshtein_ci(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Seanime `util.IntegerToOrdinal`.
pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// sha1 hex of bytes.
pub fn sha1_hex(data: &[u8]) -> String {
    sha1_smol::Sha1::from(data).digest().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_rows() {
        assert_eq!(between("Size: 1.4 GB<br>", "Size: ", "<"), "1.4 GB");
        assert_eq!(between("x<b>1</b>", "<b>", "<"), "1");
        assert_eq!(between("Comment: hi", "Comment: ", ""), "hi");
        assert_eq!(between("none", "Comment: ", ""), "");
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.4 GiB"), 1503238553);
        assert_eq!(parse_size("1.4 GB"), 1400000000);
        assert_eq!(parse_size("700 MiB"), 734003200);
        assert_eq!(parse_size("10 MiB"), 10485760);
        assert_eq!(parse_size("1 TiB"), 1099511627776);
        assert_eq!(parse_size("2.5 KB"), 2500);
        assert_eq!(parse_size("512"), 512);
        assert_eq!(parse_size(""), 0);
        assert_eq!(parse_size("abc"), 0);
        assert_eq!(parse_size("1.4 G"), 1503238553);
        assert_eq!(parse_size("1.2 GiB"), 1288490188);
        assert_eq!(parse_size("12.5GB"), 12500000000);
        assert_eq!(format_size(1503238553), "1.4 GiB");
        assert_eq!(format_size(734003200), "700.0 MiB");
        assert_eq!(format_size(1023), "1023 bytes");
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_size(0), "0 bytes");
    }

    #[test]
    fn string_to_bytes() {
        assert_eq!(parse_bytes("1GB"), Some(1073741824));
        assert_eq!(parse_bytes("1 GB"), Some(1073741824));
        assert_eq!(parse_bytes("1.5 GB"), Some(1610612736));
        assert_eq!(parse_bytes("1 GiB"), Some(1073741824));
        assert_eq!(parse_bytes("500MB"), Some(524288000));
        assert_eq!(parse_bytes("500 MiB"), Some(524288000));
        assert_eq!(parse_bytes("100KB"), Some(102400));
        assert_eq!(parse_bytes("1024 B"), Some(1024));
        assert_eq!(parse_bytes(""), Some(0));
        assert_eq!(parse_bytes("invalid"), None);
    }

    #[test]
    fn resolutions() {
        for (s, h) in [
            ("1080p", 1080),
            ("720p", 720),
            ("576p", 576),
            ("1920x1080", 1080),
            ("1280x720", 720),
            ("1080", 1080),
            ("720", 720),
            ("480", 480),
            ("576", 0),
            ("4k", 0),
            ("HD", 0),
            ("x1080", 0),
            ("1080P", 0),
            ("1920x1080p", 0),
        ] {
            assert_eq!(resolution_height(s), h, "{s}");
        }
        assert_eq!(rule_resolution_int("576p"), 576);
        assert_eq!(rule_resolution_int("360p"), 360);
        assert_eq!(rule_resolution_int("4K"), 2160);
        assert_eq!(rule_resolution_int("This is a test"), 0);
    }

    #[test]
    fn dates() {
        let t = 1711730100; // 2024-03-29T16:35:00Z
        assert_eq!(parse_rfc822("Fri, 29 Mar 2024 16:35:00 -0000"), Some(t));
        assert_eq!(parse_rfc822("Fri, 29 Mar 2024 16:35:00 GMT"), Some(t));
        assert_eq!(
            parse_rfc822("29 Mar 2024 16:35:00 +0900"),
            Some(t - 9 * 3600)
        );
        assert_eq!(parse_rfc822("garbage"), None);
        assert_eq!(format_local(t, 3600), "2024-03-29 17:35");
    }

    #[test]
    fn misc() {
        assert_eq!(atoi("  -12ab"), -12);
        assert_eq!(atoi("True"), 0);
        assert_eq!(find_ci("", ""), -1);
        assert_eq!(find_ci("abc", ""), 0);
        assert_eq!(find_ci("x264 AAC", "aac"), 5);
        assert_eq!(url_encode("a b/é"), "a%20b%2F%C3%A9");
        assert_eq!(url_host("https://Nyaa.si:443/?page=rss"), "nyaa.si");
        assert_eq!(
            decode_entities("&lt;a&gt; &amp;amp; &#39;x&#x27; &bogus;", true),
            "<a> &amp; 'x' &bogus;"
        );
        assert_eq!(sanitize_file_name("  a:b??  c.. "), "ab c");
        assert_eq!(sanitize_file_name("con"), "con_");
        assert_eq!(sanitize_folder_title("Re:Zero!"), "Re Zero");
        assert_eq!(sanitize_folder_title("..."), "Untitled");
        assert_eq!(levenshtein_ci("Kitten", "SITTING"), 3);
        let o: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 101]
            .iter()
            .map(|&n| ordinal(n))
            .collect();
        assert_eq!(
            o,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "101st"
            ]
        );
    }
}
