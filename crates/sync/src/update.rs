//! SHELL-12: "is there a newer Seiton?" through the GitHub releases API. Only looks; never
//! downloads or installs anything. Parsing and version comparison are pure and tested.

use std::cmp::Ordering;

/// GitHub repository the releases come from.
pub const RELEASES_REPO: &str = "oTeun/seiton";

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Version without a leading `v` (`1.2.0`).
    pub version: String,
    pub name: String,
    /// Release page to open in the browser.
    pub url: String,
    pub prerelease: bool,
}

/// Parse `GET /repos/{repo}/releases/latest`. Drafts and tag-less releases are ignored.
pub fn parse_latest_release(json: &str) -> Option<ReleaseInfo> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v["draft"].as_bool().unwrap_or(false) {
        return None;
    }
    let tag = v["tag_name"].as_str()?.trim();
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    if version.is_empty() || parse_version(&version).is_none() {
        return None;
    }
    Some(ReleaseInfo {
        name: v["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(tag)
            .to_owned(),
        url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        prerelease: v["prerelease"].as_bool().unwrap_or(false),
        version,
    })
}

/// `1.2.3-beta.1` -> ([1, 2, 3], Some("beta.1")). Missing parts count as 0.
fn parse_version(s: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split('+').next().unwrap_or(s);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let nums = core
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    (!nums.is_empty()).then_some((nums, pre))
}

/// Semver-style comparison: numbers first, then a pre-release sorts before the release.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (an, ap) = parse_version(a)?;
    let (bn, bp) = parse_version(b)?;
    let len = an.len().max(bn.len());
    for i in 0..len {
        let (x, y) = (
            an.get(i).copied().unwrap_or(0),
            bn.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return Some(x.cmp(&y));
        }
    }
    Some(match (ap, bp) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => compare_pre(x, y),
    })
}

fn compare_pre(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    _ => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

/// Whether `candidate` is newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Some(Ordering::Greater)
}

/// Asks GitHub for the latest release. Cheap to clone.
#[derive(Clone)]
pub struct UpdateChecker {
    http: reqwest::Client,
    url: String,
}

impl UpdateChecker {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            url: format!("https://api.github.com/repos/{RELEASES_REPO}/releases/latest"),
        }
    }

    /// The latest release when it is newer than `current`, `None` when up to date (or no
    /// release exists yet).
    pub async fn check(&self, current: &str) -> std::result::Result<Option<ReleaseInfo>, String> {
        let resp = self
            .http
            .get(&self.url)
            .header("User-Agent", concat!("Seiton/", env!("CARGO_PKG_VERSION")))
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| {
                tracing::warn!("Update check request failed: {e}");
                "Could not reach GitHub".to_string()
            })?;
        if resp.status().as_u16() == 404 {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(format!("GitHub returned HTTP {}", resp.status().as_u16()));
        }
        let body = resp.text().await.map_err(|e| {
            tracing::warn!("Update check response read failed: {e}");
            "Could not reach GitHub".to_string()
        })?;
        Ok(parse_latest_release(&body).filter(|r| is_newer(&r.version, current)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_like_semver() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9"));
        assert!(is_newer("1.0.0", "1.0.0-beta.2"));
        assert!(is_newer("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(is_newer("1.0.0-rc", "1.0.0-beta"));
        assert!(!is_newer("1.0", "1.0.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert_eq!(
            compare_versions("1.2.3+build5", "1.2.3"),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn parses_release_json() {
        let json = r#"{"tag_name":"v0.3.1","name":"","html_url":"https://github.com/oTeun/seiton/releases/tag/v0.3.1","draft":false,"prerelease":true}"#;
        let r = parse_latest_release(json).unwrap();
        assert_eq!(r.version, "0.3.1");
        assert_eq!(r.name, "v0.3.1");
        assert!(r.prerelease);
        assert!(r.url.ends_with("v0.3.1"));
        assert!(parse_latest_release(r#"{"tag_name":"v1","draft":true}"#).is_none());
        assert!(parse_latest_release(r#"{"message":"Not Found"}"#).is_none());
        assert!(parse_latest_release("not json").is_none());
    }
}
