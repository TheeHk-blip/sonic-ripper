use std::cmp::Ordering;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::http;

pub const DEFAULT_REPO: &str = "TheeHk-blip/sonic-ripper";
const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_USER_AGENT: &str = concat!("sonic-ripper/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseInfo {
    pub fn version(&self) -> &str {
        normalize_version(&self.tag_name)
    }

    pub fn notes(&self) -> Option<&str> {
        self.body
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// Strip a leading `v`/`V` and trim whitespace from a version string.
pub fn normalize_version(version: &str) -> &str {
    let trimmed = version.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Normalize a user-supplied version/tag to a `v`-prefixed GitHub tag.
pub fn normalize_tag(version: &str) -> String {
    format!("v{}", normalize_version(version))
}

/// Compare two semver-like version strings (`MAJOR.MINOR.PATCH[-pre]`).
/// Returns `Some(Ordering)` when both start with numeric segments.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parse(v: &str) -> Option<(Vec<u64>, Option<&str>)> {
        let clean = normalize_version(v);
        if clean.is_empty() {
            return None;
        }
        let (core, pre) = match clean.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (clean, None),
        };
        let core = core.split_once('+').map(|(c, _)| c).unwrap_or(core);
        let nums: Vec<u64> = core
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<_>>()?;
        if nums.is_empty() {
            return None;
        }
        Some((nums, pre))
    }

    let (a_nums, a_pre) = parse(a)?;
    let (b_nums, b_pre) = parse(b)?;

    let len = a_nums.len().max(b_nums.len());
    for i in 0..len {
        let av = *a_nums.get(i).unwrap_or(&0);
        let bv = *b_nums.get(i).unwrap_or(&0);
        match av.cmp(&bv) {
            Ordering::Equal => continue,
            ord => return Some(ord),
        }
    }

    // Release version sorts after prerelease of the same core numbers.
    match (a_pre, b_pre) {
        (None, None) => Some(Ordering::Equal),
        (Some(_), None) => Some(Ordering::Less),
        (None, Some(_)) => Some(Ordering::Greater),
        (Some(ap), Some(bp)) => Some(ap.cmp(bp)),
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Some(Ordering::Greater)
}

async fn fetch_release_url(url: &str, timeout: std::time::Duration) -> AppResult<ReleaseInfo> {
    let resp = http::client()
        .get(url)
        .timeout(timeout)
        .header("User-Agent", GITHUB_USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| AppError::Other(format!("Failed to reach GitHub releases: {e}")))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(AppError::Other(format!("Release not found at {url}")));
    }
    if !resp.status().is_success() {
        return Err(AppError::Other(format!(
            "GitHub API returned {} for {url}",
            resp.status()
        )));
    }

    resp.json::<ReleaseInfo>()
        .await
        .map_err(|e| AppError::Other(format!("Invalid GitHub release response: {e}")))
}

pub async fn fetch_latest_release(repo: &str) -> AppResult<ReleaseInfo> {
    let url = format!("{GITHUB_API_BASE}/repos/{repo}/releases/latest");
    fetch_release_url(&url, std::time::Duration::from_secs(15)).await
}

pub async fn fetch_latest_release_fast(
    repo: &str,
    timeout: std::time::Duration,
) -> AppResult<ReleaseInfo> {
    let url = format!("{GITHUB_API_BASE}/repos/{repo}/releases/latest");
    fetch_release_url(&url, timeout).await
}

pub async fn fetch_release_by_version(repo: &str, version: &str) -> AppResult<ReleaseInfo> {
    let tag = normalize_tag(version);
    let url = format!("{GITHUB_API_BASE}/repos/{repo}/releases/tags/{tag}");
    fetch_release_url(&url, std::time::Duration::from_secs(15)).await
}

/// Download a release asset to `dest_path` using the shared reqwest client.
pub async fn download_asset(url: &str, dest_path: &Path) -> AppResult<u64> {
    let resp = http::client()
        .get(url)
        .timeout(std::time::Duration::from_secs(180))
        .header("User-Agent", GITHUB_USER_AGENT)
        .send()
        .await
        .map_err(|e| AppError::Other(format!("Failed to download update: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::Other(format!(
            "Download failed with HTTP {} for {url}",
            resp.status()
        )));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AppError::Other(format!("Failed to read update download: {e}")))?;

    tokio::fs::write(dest_path, &bytes)
        .await
        .map_err(|e| AppError::Other(format!("Failed to write update file: {e}")))?;

    Ok(bytes.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_versions_and_tags() {
        assert_eq!(normalize_version("v1.0.8"), "1.0.8");
        assert_eq!(normalize_version("V1.2.3"), "1.2.3");
        assert_eq!(normalize_version(" 1.0.8 "), "1.0.8");
        assert_eq!(normalize_tag("1.0.8"), "v1.0.8");
        assert_eq!(normalize_tag("v1.0.8"), "v1.0.8");
    }

    #[test]
    fn compares_semver_versions() {
        assert_eq!(compare_versions("1.0.9", "1.0.8"), Some(Ordering::Greater));
        assert_eq!(compare_versions("v1.0.8", "1.0.8"), Some(Ordering::Equal));
        assert_eq!(compare_versions("1.0.7", "1.0.8"), Some(Ordering::Less));
        assert_eq!(compare_versions("1.1.0", "1.0.99"), Some(Ordering::Greater));
        assert_eq!(compare_versions("2.0", "1.9.9"), Some(Ordering::Greater));
        assert_eq!(
            compare_versions("1.1.0-beta.1", "1.1.0"),
            Some(Ordering::Less)
        );
        assert!(is_newer_version("1.0.9", "1.0.8"));
        assert!(!is_newer_version("1.0.8", "1.0.8"));
        assert!(!is_newer_version("1.0.7", "1.0.8"));
    }
}
