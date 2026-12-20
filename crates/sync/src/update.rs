//! SHELL-12 / #362: check GitHub for a newer Seiton release and download + verify packages
//! against a signed `SHA256SUMS.txt` manifest before handing them to `seiton-platform` to apply.
//!
//! Parsing, version comparison, asset selection, Ed25519 signature verification and SHA-256
//! manifest lookup are all pure and unit-tested.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use ring::digest::{Context as DigestContext, SHA256};
use ring::signature::{ED25519, UnparsedPublicKey};

/// GitHub repository the releases come from.
pub const RELEASES_REPO: &str = "oTeun/seiton";

/// Checksum manifest and detached Ed25519 signature attached by `.github/workflows/release.yml`.
pub const MANIFEST_NAME: &str = "SHA256SUMS.txt";
pub const MANIFEST_SIG_NAME: &str = "SHA256SUMS.txt.sig";

/// Raw 32-byte Ed25519 public key matching the `UPDATE_SIGNING_KEY` GitHub Actions secret.
/// Hex: `f47779a0391187ce1c05fc81df529ad581a79f7fb9ebc81dce5aa9269874a788`.
pub const UPDATE_PUBLIC_KEY: [u8; 32] = [
    0xf4, 0x77, 0x79, 0xa0, 0x39, 0x11, 0x87, 0xce, 0x1c, 0x05, 0xfc, 0x81, 0xdf, 0x52, 0x9a, 0xd5,
    0x81, 0xa7, 0x9f, 0x7f, 0xb9, 0xeb, 0xc8, 0x1d, 0xce, 0x5a, 0xa9, 0x26, 0x98, 0x74, 0xa7, 0x88,
];

/// Hard caps on downloaded update files.
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_PACKAGE_BYTES: u64 = 200 * 1024 * 1024;
const ED25519_SIG_LEN: usize = 64;
/// Minimum bytes between progress callbacks so the UI does not redraw on every TCP packet.
const PROGRESS_STEP_BYTES: u64 = 128 * 1024;

/// One downloadable file attached to a GitHub release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Version without a leading `v` (`1.2.0`).
    pub version: String,
    pub name: String,
    /// Release page to open in the browser.
    pub url: String,
    pub prerelease: bool,
    pub assets: Vec<ReleaseAsset>,
}

/// Self-updatable package formats published by `.github/workflows/release.yml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePackage {
    WindowsInstaller,
    WindowsPortable,
    LinuxAppImage,
}

impl UpdatePackage {
    /// Expected filename in the GitHub release for `version` (without leading `v`).
    pub fn asset_name(self, version: &str) -> String {
        match self {
            Self::WindowsInstaller => format!("seiton-{version}-windows-x64-setup.exe"),
            Self::WindowsPortable => format!("seiton-{version}-windows-x64-portable.zip"),
            Self::LinuxAppImage => format!("Seiton-{version}-x86_64.AppImage"),
        }
    }
}

/// The three assets required for a verified in-app update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedAssets<'a> {
    pub manifest: &'a ReleaseAsset,
    pub signature: &'a ReleaseAsset,
    pub package: &'a ReleaseAsset,
}

/// A downloaded update package whose Ed25519 manifest signature and SHA-256 checksum both passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedUpdate {
    pub version: String,
    pub package: UpdatePackage,
    pub path: PathBuf,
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
    let assets = v["assets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a["name"].as_str()?.trim().to_owned();
                    let download_url = a["browser_download_url"].as_str()?.trim().to_owned();
                    let size = a["size"].as_u64().unwrap_or(0);
                    (!name.is_empty() && !download_url.is_empty()).then_some(ReleaseAsset {
                        name,
                        download_url,
                        size,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ReleaseInfo {
        name: v["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(tag)
            .to_owned(),
        url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        prerelease: v["prerelease"].as_bool().unwrap_or(false),
        version,
        assets,
    })
}

/// Only allow HTTPS downloads from GitHub's release domains.
pub fn is_allowed_download_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(
        host.to_ascii_lowercase().as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// Find the signed manifest, signature, and matching package asset for `kind`, or `None` when
/// the release cannot be verified/applied in-app (e.g. an older release without `SHA256SUMS.txt.sig`).
pub fn select_signed_assets(
    release: &ReleaseInfo,
    kind: UpdatePackage,
) -> Option<SignedAssets<'_>> {
    let want = kind.asset_name(&release.version);
    let manifest = release.assets.iter().find(|a| a.name == MANIFEST_NAME)?;
    let signature = release
        .assets
        .iter()
        .find(|a| a.name == MANIFEST_SIG_NAME)?;
    let package = release.assets.iter().find(|a| a.name == want)?;
    if !is_allowed_download_url(&manifest.download_url)
        || !is_allowed_download_url(&signature.download_url)
        || !is_allowed_download_url(&package.download_url)
    {
        return None;
    }
    Some(SignedAssets {
        manifest,
        signature,
        package,
    })
}

/// Verify `sig` is a valid raw 64-byte Ed25519 signature over `manifest` for `pub_key`.
pub fn verify_manifest_signature(
    manifest: &[u8],
    sig: &[u8],
    pub_key: &[u8; 32],
) -> Result<(), String> {
    if sig.len() != ED25519_SIG_LEN {
        return Err("Update signature has an invalid length.".into());
    }
    UnparsedPublicKey::new(&ED25519, pub_key)
        .verify(manifest, sig)
        .map_err(|_| "Update signature verification failed.".to_string())
}

/// Find the expected 32-byte SHA-256 digest for `filename` in a `sha256sum`-format manifest.
pub fn lookup_sha256(manifest: &str, filename: &str) -> Option<[u8; 32]> {
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hex_str = parts.next()?.trim();
        let rest = parts.next()?.trim_start();
        let name = rest.strip_prefix('*').unwrap_or(rest);
        if name == filename {
            return decode_sha256_hex(hex_str);
        }
    }
    None
}

fn decode_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[2 * i])?;
        let lo = hex_nibble(bytes[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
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

/// Asks GitHub for the latest release and downloads verified update packages. Cheap to clone.
#[derive(Clone)]
pub struct UpdateChecker {
    http: reqwest::Client,
    url: String,
    pub_key: [u8; 32],
}

impl UpdateChecker {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            url: format!("https://api.github.com/repos/{RELEASES_REPO}/releases/latest"),
            pub_key: UPDATE_PUBLIC_KEY,
        }
    }

    #[cfg(test)]
    fn with_key(http: reqwest::Client, url: String, pub_key: [u8; 32]) -> Self {
        Self { http, url, pub_key }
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

    /// Download `release`'s package for `kind` into `dest_dir`, verifying both the Ed25519
    /// signature on `SHA256SUMS.txt` and the package's SHA-256 digest before returning.
    pub async fn download_verified<F>(
        &self,
        release: &ReleaseInfo,
        kind: UpdatePackage,
        dest_dir: &Path,
        mut on_progress: F,
    ) -> Result<VerifiedUpdate, String>
    where
        F: FnMut(u64, Option<u64>) + Send,
    {
        let assets = select_signed_assets(release, kind)
            .ok_or_else(|| "This release does not include a signed update package.".to_string())?;
        self.download_verified_assets(&release.version, kind, assets, dest_dir, &mut on_progress)
            .await
    }

    async fn download_verified_assets(
        &self,
        version: &str,
        kind: UpdatePackage,
        assets: SignedAssets<'_>,
        dest_dir: &Path,
        on_progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<VerifiedUpdate, String> {
        let manifest_bytes = self
            .fetch_small(&assets.manifest.download_url, MAX_MANIFEST_BYTES)
            .await?;
        let sig_bytes = self
            .fetch_small(&assets.signature.download_url, ED25519_SIG_LEN)
            .await?;
        verify_manifest_signature(&manifest_bytes, &sig_bytes, &self.pub_key)?;
        let manifest_text = std::str::from_utf8(&manifest_bytes)
            .map_err(|_| "Update checksum manifest is not valid UTF-8.".to_string())?;
        let expected_sha = lookup_sha256(manifest_text, &assets.package.name)
            .ok_or_else(|| format!("Update manifest does not list {}.", assets.package.name))?;

        std::fs::create_dir_all(dest_dir)
            .map_err(|e| format!("Could not prepare update folder: {e}"))?;
        let final_path = dest_dir.join(&assets.package.name);
        let part_path = dest_dir.join(format!("{}.part", assets.package.name));
        let _ = std::fs::remove_file(&part_path);

        let result = self
            .stream_and_verify(
                &assets.package.download_url,
                assets.package.size,
                &part_path,
                &expected_sha,
                on_progress,
            )
            .await;
        if let Err(e) = result {
            let _ = std::fs::remove_file(&part_path);
            return Err(e);
        }
        let _ = std::fs::remove_file(&final_path);
        std::fs::rename(&part_path, &final_path).map_err(|e| {
            let _ = std::fs::remove_file(&part_path);
            format!("Could not finish update file: {e}")
        })?;
        Ok(VerifiedUpdate {
            version: version.to_owned(),
            package: kind,
            path: final_path,
        })
    }

    async fn fetch_small(&self, url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        let mut resp = self
            .http
            .get(url)
            .header("User-Agent", concat!("Seiton/", env!("CARGO_PKG_VERSION")))
            .send()
            .await
            .map_err(|e| {
                tracing::warn!("Update metadata fetch failed: {e}");
                "Could not download update metadata.".to_string()
            })?;
        if !resp.status().is_success() {
            return Err(format!(
                "Could not download update metadata (HTTP {}).",
                resp.status().as_u16()
            ));
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Interrupted while downloading update metadata: {e}"))?
        {
            if out.len().saturating_add(chunk.len()) > max_bytes {
                return Err("Update metadata is unexpectedly large.".into());
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    async fn stream_and_verify(
        &self,
        url: &str,
        hint_size: u64,
        part_path: &Path,
        expected_sha: &[u8; 32],
        on_progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<(), String> {
        use std::io::Write as _;

        let mut resp = self
            .http
            .get(url)
            .header("User-Agent", concat!("Seiton/", env!("CARGO_PKG_VERSION")))
            .send()
            .await
            .map_err(|e| {
                tracing::warn!("Update download failed: {e}");
                "Could not download update package.".to_string()
            })?;
        if !resp.status().is_success() {
            return Err(format!(
                "Could not download update package (HTTP {}).",
                resp.status().as_u16()
            ));
        }
        let total = resp
            .content_length()
            .or((hint_size > 0).then_some(hint_size));
        if total.is_some_and(|n| n > MAX_PACKAGE_BYTES) {
            return Err("Update package exceeds the maximum allowed size.".into());
        }
        let mut file = std::fs::File::create(part_path)
            .map_err(|e| format!("Could not create update file: {e}"))?;
        let mut hasher = DigestContext::new(&SHA256);
        let mut downloaded: u64 = 0;
        let mut last_reported: u64 = 0;
        on_progress(0, total);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Download interrupted: {e}"))?
        {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_PACKAGE_BYTES {
                return Err("Update package exceeds the maximum allowed size.".into());
            }
            file.write_all(&chunk)
                .map_err(|e| format!("Could not write update file: {e}"))?;
            hasher.update(&chunk);
            if downloaded.saturating_sub(last_reported) >= PROGRESS_STEP_BYTES {
                last_reported = downloaded;
                on_progress(downloaded, total);
            }
        }
        file.flush()
            .map_err(|e| format!("Could not flush update file: {e}"))?;
        on_progress(downloaded, total.or(Some(downloaded)));

        let actual = hasher.finish();
        if actual.as_ref() != expected_sha {
            return Err("Update checksum mismatch — download rejected.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    #[test]
    fn embedded_public_key_matches_expected_hex() {
        let hex: String = UPDATE_PUBLIC_KEY
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hex,
            "f47779a0391187ce1c05fc81df529ad581a79f7fb9ebc81dce5aa9269874a788"
        );
    }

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
    fn parses_release_json_and_assets() {
        let json = r#"{
            "tag_name": "v0.3.1",
            "name": "",
            "html_url": "https://github.com/oTeun/seiton/releases/tag/v0.3.1",
            "draft": false,
            "prerelease": true,
            "assets": [
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/oTeun/seiton/releases/download/v0.3.1/SHA256SUMS.txt", "size": 312},
                {"name": "SHA256SUMS.txt.sig", "browser_download_url": "https://github.com/oTeun/seiton/releases/download/v0.3.1/SHA256SUMS.txt.sig", "size": 64},
                {"name": "seiton-0.3.1-windows-x64-setup.exe", "browser_download_url": "https://github.com/oTeun/seiton/releases/download/v0.3.1/seiton-0.3.1-windows-x64-setup.exe", "size": 16000000}
            ]
        }"#;
        let r = parse_latest_release(json).unwrap();
        assert_eq!(r.version, "0.3.1");
        assert_eq!(r.name, "v0.3.1");
        assert!(r.prerelease);
        assert!(r.url.ends_with("v0.3.1"));
        assert_eq!(r.assets.len(), 3);
        let picked = select_signed_assets(&r, UpdatePackage::WindowsInstaller).unwrap();
        assert_eq!(picked.package.name, "seiton-0.3.1-windows-x64-setup.exe");
        assert!(select_signed_assets(&r, UpdatePackage::LinuxAppImage).is_none());

        assert!(parse_latest_release(r#"{"tag_name":"v1","draft":true}"#).is_none());
        assert!(parse_latest_release(r#"{"message":"Not Found"}"#).is_none());
        assert!(parse_latest_release("not json").is_none());
    }

    #[test]
    fn download_url_allowlist_blocks_non_github_hosts_and_http() {
        assert!(is_allowed_download_url(
            "https://github.com/oTeun/seiton/releases/download/v0.3.1/SHA256SUMS.txt"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/some/blob"
        ));
        assert!(is_allowed_download_url(
            "https://release-assets.githubusercontent.com/some/blob"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/oTeun/seiton/releases/download/v0.3.1/SHA256SUMS.txt"
        ));
        assert!(!is_allowed_download_url("https://evil.example/seiton.exe"));
        assert!(!is_allowed_download_url(
            "https://github.com.evil.example/seiton.exe"
        ));
    }

    #[test]
    fn ed25519_verification_accepts_valid_and_rejects_tampered() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_key: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        let manifest =
            b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  seiton.exe\n";
        let sig = kp.sign(manifest);

        assert!(verify_manifest_signature(manifest, sig.as_ref(), &pub_key).is_ok());

        let mut bad_manifest = manifest.to_vec();
        bad_manifest[0] ^= 1;
        assert!(verify_manifest_signature(&bad_manifest, sig.as_ref(), &pub_key).is_err());

        let mut bad_sig = sig.as_ref().to_vec();
        bad_sig[0] ^= 1;
        assert!(verify_manifest_signature(manifest, &bad_sig, &pub_key).is_err());
        assert!(verify_manifest_signature(manifest, &bad_sig[..63], &pub_key).is_err());
    }

    #[test]
    fn manifest_lookup_handles_text_and_binary_modes() {
        let sha_hex = "a".repeat(64);
        let manifest = format!(
            "{sha_hex}  seiton-0.3.1-windows-x64-setup.exe\n\
             {} *Seiton-0.3.1-x86_64.AppImage\n",
            "0f".repeat(32)
        );
        assert_eq!(
            lookup_sha256(&manifest, "seiton-0.3.1-windows-x64-setup.exe"),
            Some([0xaa; 32])
        );
        assert_eq!(
            lookup_sha256(&manifest, "Seiton-0.3.1-x86_64.AppImage"),
            Some([0x0f; 32])
        );
        assert_eq!(lookup_sha256(&manifest, "missing.exe"), None);
    }

    #[tokio::test]
    async fn download_verified_checks_signature_and_sha256_end_to_end() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pub_key: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();

        let payload = b"fake-appimage-binary-contents".to_vec();
        let digest = ring::digest::digest(&SHA256, &payload);
        let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let filename = "Seiton-0.3.1-x86_64.AppImage";
        let manifest = format!("{hex}  {filename}\n").into_bytes();
        let sig = kp.sign(&manifest).as_ref().to_vec();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let (m, s, p) = (manifest.clone(), sig.clone(), payload.clone());
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("");
                let body = match path {
                    "/SHA256SUMS.txt" => m.as_slice(),
                    "/SHA256SUMS.txt.sig" => s.as_slice(),
                    "/pkg" => p.as_slice(),
                    _ => b"",
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                sock.write_all(head.as_bytes()).await.unwrap();
                sock.write_all(body).await.unwrap();
            }
        });

        let checker = UpdateChecker::with_key(
            reqwest::Client::new(),
            format!("http://{addr}/latest"),
            pub_key,
        );
        let m_asset = ReleaseAsset {
            name: MANIFEST_NAME.into(),
            download_url: format!("http://{addr}/SHA256SUMS.txt"),
            size: manifest.len() as u64,
        };
        let s_asset = ReleaseAsset {
            name: MANIFEST_SIG_NAME.into(),
            download_url: format!("http://{addr}/SHA256SUMS.txt.sig"),
            size: sig.len() as u64,
        };
        let p_asset = ReleaseAsset {
            name: filename.into(),
            download_url: format!("http://{addr}/pkg"),
            size: payload.len() as u64,
        };
        let assets = SignedAssets {
            manifest: &m_asset,
            signature: &s_asset,
            package: &p_asset,
        };

        let tmp = tempfile::tempdir().unwrap();
        let mut seen_progress = Vec::new();
        let verified = checker
            .download_verified_assets(
                "0.3.1",
                UpdatePackage::LinuxAppImage,
                assets,
                tmp.path(),
                &mut |got, total| seen_progress.push((got, total)),
            )
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(verified.version, "0.3.1");
        assert_eq!(std::fs::read(&verified.path).unwrap(), payload);
        assert!(seen_progress.last() == Some(&(payload.len() as u64, Some(payload.len() as u64))));
    }
}
