//! Parsers for settings text fields (#36). Each takes the raw text and returns the value to
//! save, or the message shown under the field.

use std::path::Path;

/// A whole number from `lo` to `hi`.
pub(crate) fn number(text: &str, lo: u32, hi: u32) -> Result<u32, String> {
    let text = text.trim();
    match text.parse::<u32>() {
        Ok(v) if (lo..=hi).contains(&v) => Ok(v),
        _ if text.is_empty() => Err(format!("Enter a number from {lo} to {hi}.")),
        _ => Err(format!("Use a whole number from {lo} to {hi}.")),
    }
}

/// Like [`number`], but empty means "off".
pub(crate) fn optional_number(text: &str, lo: u32, hi: u32) -> Result<Option<u32>, String> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        number(text, lo, hi).map(Some)
    }
}

/// A TCP port, 1-65535.
pub(crate) fn port(text: &str) -> Result<u16, String> {
    number(text, 1, 65535)
        .map(|v| v as u16)
        .map_err(|_| "Enter a port from 1 to 65535.".into())
}

/// A port, or empty for none (0).
pub(crate) fn optional_port(text: &str) -> Result<u16, String> {
    if text.trim().is_empty() {
        Ok(0)
    } else {
        port(text)
    }
}

/// A host name or address, optionally with `http(s)://`; empty is allowed (the caller's
/// default applies).
pub(crate) fn host(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.chars().any(char::is_whitespace) {
        return Err("A host name cannot contain spaces.".into());
    }
    Ok(text.to_string())
}

/// An `http://` or `https://` address with a host.
pub(crate) fn http_url(text: &str) -> Result<String, String> {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .ok_or("Enter an address starting with http:// or https://.")?;
    if rest.is_empty() || rest.starts_with('/') || text.chars().any(char::is_whitespace) {
        return Err("Enter a complete address, like https://example.org/rss.".into());
    }
    Ok(text.to_string())
}

/// Empty, or an address with `%title%` where the search title goes.
pub(crate) fn search_url(text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let url = http_url(text)?;
    if !url.contains("%title%") {
        return Err("Put %title% where the search title goes.".into());
    }
    Ok(url)
}

/// Empty, or the path of an existing file.
pub(crate) fn optional_file(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || Path::new(text).is_file() {
        Ok(text.to_string())
    } else {
        Err("No file at this path.".into())
    }
}

/// Empty, or an existing folder.
pub(crate) fn optional_folder(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || Path::new(text).is_dir() {
        Ok(text.to_string())
    } else {
        Err("No folder at this path.".into())
    }
}

/// Any text, trimmed.
pub(crate) fn trimmed(text: &str) -> Result<String, String> {
    Ok(text.trim().to_string())
}

/// Any text, untouched (passwords).
pub(crate) fn raw(text: &str) -> Result<String, String> {
    Ok(text.to_string())
}

/// The tags of a comma-separated list (qBittorrent's format), trimmed, without empties.
pub(crate) fn split_tags(tags: &str) -> Vec<String> {
    tags.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `tags` with the tags typed in `new` added (commas separate several); duplicates are
/// skipped, ignoring case like qBittorrent does.
pub(crate) fn add_tags(tags: &str, new: &str) -> String {
    let mut list = split_tags(tags);
    for tag in split_tags(new) {
        if !list.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
            list.push(tag);
        }
    }
    list.join(",")
}

/// `tags` without `tag`.
pub(crate) fn remove_tag(tags: &str, tag: &str) -> String {
    split_tags(tags)
        .into_iter()
        .filter(|t| t != tag)
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_lists() {
        assert_eq!(split_tags(" anime, ,seiton ,"), ["anime", "seiton"]);
        assert_eq!(add_tags("anime", "Seiton, ANIME , new"), "anime,Seiton,new");
        assert_eq!(add_tags("", "  "), "");
        assert_eq!(remove_tag("anime,seiton", "anime"), "seiton");
        assert_eq!(remove_tag("anime", "other"), "anime");
    }

    #[test]
    fn numbers_and_ranges() {
        assert_eq!(number(" 30 ", 0, 1440), Ok(30));
        assert!(number("", 1, 60).unwrap_err().contains("1 to 60"));
        assert!(number("61", 1, 60).is_err());
        assert!(number("1.5", 1, 60).is_err());
        assert!(number("-1", 0, 60).is_err());
        assert_eq!(optional_number("", 0, 3600), Ok(None));
        assert_eq!(optional_number("0", 0, 3600), Ok(Some(0)));
        assert!(optional_number("4000", 0, 3600).is_err());
    }

    #[test]
    fn ports_and_hosts() {
        assert_eq!(port("8080"), Ok(8080));
        assert!(port("0").is_err());
        assert!(port("70000").is_err());
        assert!(port("").is_err());
        assert_eq!(optional_port(""), Ok(0));
        assert_eq!(optional_port("1080"), Ok(1080));
        assert_eq!(host(" http://nas.local "), Ok("http://nas.local".into()));
        assert_eq!(host(""), Ok(String::new()));
        assert!(host("my host").is_err());
    }

    #[test]
    fn urls() {
        assert_eq!(
            http_url("https://nyaa.si/?page=rss"),
            Ok("https://nyaa.si/?page=rss".into())
        );
        assert!(http_url("nyaa.si").is_err());
        assert!(http_url("https://").is_err());
        assert!(http_url("https://a b").is_err());
        assert_eq!(search_url(""), Ok(String::new()));
        assert!(search_url("https://nyaa.si/?q=x").is_err());
        assert!(search_url("https://nyaa.si/?q=%title%").is_ok());
    }

    #[test]
    fn paths() {
        let dir = std::env::temp_dir();
        let shown = dir.display().to_string();
        assert_eq!(optional_folder(""), Ok(String::new()));
        assert_eq!(optional_folder(&shown), Ok(shown.clone()));
        assert!(optional_file(&shown).is_err(), "a folder is not a file");
        assert!(optional_folder(&format!("{shown}/seiton-no-such-dir")).is_err());
    }
}
