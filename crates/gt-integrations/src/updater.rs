use anyhow::{Result, bail};
use gt_core::UpdateInfo;
use serde::Deserialize;

/// Default GitHub repository slug queried for opt-in release checks.
pub const DEFAULT_RELEASE_REPO: &str = "albatrossSKY/glasstube";

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    name: Option<String>,
}

/// Performs an opt-in check against GitHub Releases for a newer GlassTube version.
pub async fn check_github_release(
    http: &reqwest::Client,
    repo: &str,
    current_version: &str,
) -> Result<UpdateInfo> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = http
        .get(&url)
        .header("User-Agent", format!("GlassTube/{current_version}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;

    if resp.status().as_u16() == 404 {
        return Ok(UpdateInfo {
            current_version: current_version.to_string(),
            latest_version: current_version.to_string(),
            update_available: false,
            release_url: format!("https://github.com/{repo}/releases"),
            summary: format!("GlassTube v{current_version} is up to date (no published tags yet)."),
        });
    }
    if !resp.status().is_success() {
        bail!("GitHub Releases API returned HTTP {}", resp.status());
    }

    let release: GitHubRelease = resp.json().await?;
    let latest_clean = release.tag_name.trim_start_matches(['v', 'V']).to_string();
    let available = is_newer_semver(current_version, &latest_clean);
    let summary = if available {
        let title = release
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("v{latest_clean}"));
        format!("Update available: {title} (current v{current_version})")
    } else {
        format!("GlassTube v{current_version} is up to date.")
    };

    Ok(UpdateInfo {
        current_version: current_version.to_string(),
        latest_version: latest_clean,
        update_available: available,
        release_url: release.html_url,
        summary,
    })
}

/// Returns `true` when `candidate` is strictly newer than `current` using numeric SemVer tuples.
pub fn is_newer_semver(current: &str, candidate: &str) -> bool {
    parse_semver_tuple(candidate) > parse_semver_tuple(current)
}

fn parse_semver_tuple(raw: &str) -> (u64, u64, u64) {
    let clean = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut parts = clean.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    (major, minor, patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_accurately() {
        assert!(is_newer_semver("0.1.0", "0.2.0"));
        assert!(is_newer_semver("0.1.0", "v1.0.0"));
        assert!(is_newer_semver("0.1.9", "0.1.10"));
        assert!(!is_newer_semver("0.2.0", "0.2.0"));
        assert!(!is_newer_semver("1.0.0", "0.9.9"));
    }
}
