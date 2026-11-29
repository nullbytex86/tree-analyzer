//! Opt-out update check against the public GitHub releases of this project.
//!
//! One anonymous GET for the latest release, nothing about the user or the
//! machine is sent. Downloads happen only after the user confirms, and the
//! archive is verified against the published SHA-256 before it is unpacked.
//! The running binary is never replaced: the verified binary is saved to the
//! data directory and its path is shown.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

const API_URL: &str = "https://api.github.com/repos/nullbytex86/tree-analyzer/releases/latest";
const TRUSTED_PREFIX: &str = "https://github.com/nullbytex86/tree-analyzer/";
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

#[cfg(windows)]
const ARCHIVE_SUFFIX: &str = "windows-x86_64.zip";
#[cfg(not(windows))]
const ARCHIVE_SUFFIX: &str = "linux-x86_64.tar.gz";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub archive_url: String,
    pub archive_name: String,
    pub sha256_url: String,
}

/// Parses `v1.2.3` / `1.2.3` (a pre-release suffix is ignored) into a tuple.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer(current: &str, latest: &str) -> bool {
    match (parse_version(current), parse_version(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// Picks this platform's archive and its checksum from a GitHub release JSON.
pub fn release_from_json(json: &serde_json::Value) -> Result<Release> {
    let tag = json["tag_name"]
        .as_str()
        .context("release has no tag_name")?
        .to_string();
    let assets = json["assets"].as_array().context("release has no assets")?;
    let find = |name: &str| {
        assets.iter().find_map(|a| {
            (a["name"].as_str() == Some(name))
                .then(|| a["browser_download_url"].as_str())
                .flatten()
                .map(str::to_string)
        })
    };
    let archive_name = format!("tree-analyzer-{ARCHIVE_SUFFIX}");
    let archive_url =
        find(&archive_name).with_context(|| format!("{archive_name} not in release"))?;
    let sha256_url = find(&format!("{archive_name}.sha256")).context("checksum file missing")?;
    for url in [&archive_url, &sha256_url] {
        if !url.starts_with(TRUSTED_PREFIX) {
            bail!("refusing download outside the project repository");
        }
    }
    Ok(Release {
        tag,
        archive_url,
        archive_name,
        sha256_url,
    })
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .user_agent("tree-analyzer-update-check")
        .build()
}

/// Returns the latest release when it is newer than the running version.
pub fn check_latest() -> Result<Option<Release>> {
    let body = agent()
        .get(API_URL)
        .set("Accept", "application/vnd.github+json")
        .call()
        .context("update check failed")?
        .into_string()?;
    let json: serde_json::Value = serde_json::from_str(&body)?;
    let release = release_from_json(&json)?;
    Ok(is_newer(env!("CARGO_PKG_VERSION"), &release.tag).then_some(release))
}

fn download(url: &str) -> Result<Vec<u8>> {
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(120))
        .user_agent("tree-analyzer-update-check")
        .build()
        .get(url)
        .call()
        .with_context(|| format!("download failed: {url}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_DOWNLOAD + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        bail!("download is unexpectedly large");
    }
    Ok(bytes)
}

/// Extracts the expected digest from a `hash  filename` checksum file.
pub fn expected_digest(checksum_file: &str, file_name: &str) -> Option<String> {
    checksum_file.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next().map(|n| n.trim_start_matches('*'));
        let ok = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit());
        (ok && name.is_none_or(|n| n == file_name)).then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn verify(bytes: &[u8], expected: &str) -> Result<()> {
    let actual = hex(&Sha256::digest(bytes));
    if actual != expected.to_ascii_lowercase() {
        bail!("SHA-256 mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}

/// Downloads, verifies and unpacks the release. Returns the path of the new binary.
pub fn download_and_unpack(release: &Release, base_dir: &Path) -> Result<PathBuf> {
    let archive = download(&release.archive_url)?;
    let checksum = String::from_utf8(download(&release.sha256_url)?)?;
    let digest = expected_digest(&checksum, &release.archive_name)
        .context("checksum file has no valid digest")?;
    verify(&archive, &digest)?;
    // The tag becomes a directory name, so keep it to a safe alphabet.
    let safe_tag: String = release
        .tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .collect();
    let dir = base_dir.join(safe_tag);
    std::fs::create_dir_all(&dir)?;
    unpack_binary(&archive, &dir)
}

#[cfg(windows)]
fn unpack_binary(archive: &[u8], dir: &Path) -> Result<PathBuf> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let is_binary = entry
            .enclosed_name()
            .and_then(|p| p.file_name().map(|n| n == "tree-analyzer.exe"))
            .unwrap_or(false);
        if is_binary {
            let out = dir.join("tree-analyzer.exe");
            let mut file = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut file)?;
            return Ok(out);
        }
    }
    bail!("tree-analyzer.exe not found in archive")
}

#[cfg(not(windows))]
fn unpack_binary(archive: &[u8], dir: &Path) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let decoder = flate2::read::GzDecoder::new(archive);
    let mut tar = tar::Archive::new(decoder);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let is_binary = entry
            .path()?
            .file_name()
            .is_some_and(|n| n == "tree-analyzer");
        if is_binary {
            let out = dir.join("tree-analyzer");
            let mut file = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut file)?;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
            return Ok(out);
        }
    }
    bail!("tree-analyzer not found in archive")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("1.1.5", "v1.1.6"));
        assert!(is_newer("1.9.0", "v1.10.0"));
        assert!(!is_newer("1.2.0", "v1.2.0"));
        assert!(!is_newer("1.2.0", "v1.1.9"));
        assert!(!is_newer("1.2.0", "garbage"));
        assert_eq!(parse_version("v2.0.1-rc1"), Some((2, 0, 1)));
    }

    #[test]
    fn digest_is_read_from_checksum_file() {
        let hash = "a".repeat(64);
        let file = format!("{hash}  tree-analyzer-linux-x86_64.tar.gz\n");
        assert_eq!(
            expected_digest(&file, "tree-analyzer-linux-x86_64.tar.gz"),
            Some(hash)
        );
        assert_eq!(expected_digest(&file, "other.zip"), None);
        assert_eq!(expected_digest("not a hash", "x"), None);
    }

    #[test]
    fn verify_accepts_match_and_rejects_tampering() {
        let data = b"payload";
        let good = hex(&Sha256::digest(data));
        assert!(verify(data, &good).is_ok());
        assert!(verify(b"payload2", &good).is_err());
    }

    #[test]
    fn release_json_selects_platform_assets_and_rejects_foreign_hosts() {
        let name = format!("tree-analyzer-{ARCHIVE_SUFFIX}");
        let make = |host: &str| {
            serde_json::json!({
                "tag_name": "v9.9.9",
                "assets": [
                    {"name": name, "browser_download_url": format!("{host}/a")},
                    {"name": format!("{name}.sha256"), "browser_download_url": format!("{host}/b")},
                ]
            })
        };
        let ok = release_from_json(&make(
            "https://github.com/nullbytex86/tree-analyzer/releases/download/v9.9.9",
        ))
        .unwrap();
        assert_eq!(ok.tag, "v9.9.9");
        assert!(release_from_json(&make("https://evil.example")).is_err());
    }
}
