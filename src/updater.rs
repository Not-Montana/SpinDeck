use serde::Deserialize;
use std::process::Command;

const REPO: &str = "Not-Montana/SpinDeck";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone)]
pub enum UpdateCheck {
    UpToDate { current: String },
    Available {
        latest: String,
        page_url: String,
        asset_url: Option<String>,
        asset_name: Option<String>,
    },
    Error(String),
}

pub fn expected_asset_name() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "spindeck-linux-x86_64.tar.gz"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "spindeck-windows-x86_64.zip"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "spindeck-windows-arm64.zip"
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    )))]
    {
        ""
    }
}

pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let clean = tag.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(latest_tag: &str, current_version: &str) -> bool {
    match (parse_semver(latest_tag), parse_semver(current_version)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn check_for_updates() -> UpdateCheck {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = match Command::new("curl")
        .args([
            "-fsSL",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: SpinDeck-Updater",
            "--max-time",
            "10",
            &url,
        ])
        .output()
    {
        Ok(o) => o,
        Err(e) => return UpdateCheck::Error(format!("curl unavailable: {e}")),
    };

    if !out.status.success() {
        return UpdateCheck::Error("No published GitHub release found yet".to_string());
    }

    let release: GithubRelease = match serde_json::from_slice(&out.stdout) {
        Ok(r) => r,
        Err(e) => return UpdateCheck::Error(format!("Invalid release metadata: {e}")),
    };

    if !is_newer_version(&release.tag_name, CURRENT_VERSION) {
        return UpdateCheck::UpToDate {
            current: CURRENT_VERSION.to_string(),
        };
    }

    let want = expected_asset_name();
    let asset = if !want.is_empty() {
        release.assets.iter().find(|a| a.name == want)
    } else {
        None
    };

    UpdateCheck::Available {
        latest: release.tag_name,
        page_url: release.html_url,
        asset_url: asset.map(|a| a.browser_download_url.clone()),
        asset_name: asset.map(|a| a.name.clone()),
    }
}

/// Opens the update URL in the system default browser (cross-platform).
pub fn open_url(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_tags() {
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("v0.1.1", "0.1.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0"));
        assert!(!is_newer_version("nightly", "0.1.0"));
    }
}
