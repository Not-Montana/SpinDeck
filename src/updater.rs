use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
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

#[cfg(target_os = "linux")]
fn running_appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn expected_asset_name() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        if running_appimage_path().is_some() {
            "SpinDeck-x86_64.AppImage"
        } else {
            "spindeck-linux-x86_64.tar.gz"
        }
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

/// Downloads the release archive and replaces the running SpinDeck installation.
/// Returns `Ok(exe_to_relaunch)` when ready to restart.
pub fn download_and_install(asset_url: &str, asset_name: &str) -> Result<PathBuf, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Could not locate current binary: {e}"))?;
    let tmp_dir = std::env::temp_dir().join(format!("spindeck-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("Could not create temp dir: {e}"))?;

    let archive = tmp_dir.join(asset_name);
    let dl = Command::new("curl")
        .args(["-fsSL", "-L", "--max-time", "120", "-o"])
        .arg(&archive)
        .arg(asset_url)
        .output()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !dl.status.success() {
        return Err("Failed to download update archive".to_string());
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;

        if asset_name.ends_with(".AppImage") {
            let target = running_appimage_path().unwrap_or(current_exe);
            let _ = fs::set_permissions(&archive, fs::Permissions::from_mode(0o755));

            let staged = target.with_extension("AppImage.new");
            let _ = fs::remove_file(&staged);
            fs::copy(&archive, &staged)
                .map_err(|e| format!("Could not stage updated AppImage: {e}"))?;
            let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
            if let Err(e) = fs::rename(&staged, &target) {
                let _ = fs::remove_file(&staged);
                return Err(format!("Could not replace AppImage: {e}"));
            }
            let _ = fs::remove_dir_all(&tmp_dir);
            return Ok(target);
        }

        let ext = Command::new("tar")
            .args(["-xzf"])
            .arg(&archive)
            .arg("-C")
            .arg(&tmp_dir)
            .output()
            .map_err(|e| format!("Extract failed: {e}"))?;
        if !ext.status.success() {
            return Err("Failed to extract Linux update archive".to_string());
        }
        let new_bin = tmp_dir.join("spindeck-bundle").join("spindeck");
        if !new_bin.exists() {
            return Err("Update archive did not contain spindeck binary".to_string());
        }
        let backup = current_exe.with_extension("old");
        let _ = fs::remove_file(&backup);
        if fs::rename(&current_exe, &backup).is_ok() {
            if let Err(e) = fs::copy(&new_bin, &current_exe) {
                let _ = fs::rename(&backup, &current_exe);
                return Err(format!("Could not install updated binary: {e}"));
            }
        } else {
            fs::copy(&new_bin, &current_exe)
                .map_err(|e| format!("Could not replace binary: {e}"))?;
        }
        let _ = fs::set_permissions(&current_exe, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_file(&backup);
        let _ = fs::remove_dir_all(&tmp_dir);
        return Ok(current_exe);
    }

    #[cfg(target_os = "windows")]
    {
        let extract_dir = tmp_dir.join("extracted");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("Could not create extract dir: {e}"))?;
        let ps_extract = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            archive.to_string_lossy().replace('\'', "''"),
            extract_dir.to_string_lossy().replace('\'', "''")
        );
        let ext = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps_extract])
            .output()
            .map_err(|e| format!("Extract failed: {e}"))?;
        if !ext.status.success() {
            return Err("Failed to extract Windows update zip".to_string());
        }
        let install_dir = current_exe
            .parent()
            .ok_or_else(|| "Could not determine install directory".to_string())?;
        let script = tmp_dir.join("apply-update.ps1");
        let pid = std::process::id();
        let ps_apply = format!(
            "while (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ Start-Sleep -Milliseconds 250 }}\n\
             Copy-Item -Path '{src}\\*' -Destination '{dst}' -Recurse -Force\n\
             Start-Process -FilePath '{exe}'\n\
             Remove-Item -Path '{tmp}' -Recurse -Force -ErrorAction SilentlyContinue\n",
            pid = pid,
            src = extract_dir.to_string_lossy().replace('\'', "''"),
            dst = install_dir.to_string_lossy().replace('\'', "''"),
            exe = current_exe.to_string_lossy().replace('\'', "''"),
            tmp = tmp_dir.to_string_lossy().replace('\'', "''"),
        );
        fs::write(&script, ps_apply)
            .map_err(|e| format!("Could not write updater script: {e}"))?;
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script)
            .spawn()
            .map_err(|e| format!("Could not launch updater script: {e}"))?;
        return Ok(current_exe);
    }

    #[allow(unreachable_code)]
    Err("Unsupported platform for self-update".to_string())
}

/// Relaunches SpinDeck after an in-place Linux update and closes the old process.
pub fn relaunch_now(exe: &PathBuf) {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new(exe);
        for var in [
            "APPIMAGE",
            "APPDIR",
            "ARGV0",
            "OWD",
            "GDK_PIXBUF_MODULE_FILE",
            "GSETTINGS_SCHEMA_DIR",
        ] {
            cmd.env_remove(var);
        }
        let _ = cmd.spawn();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = exe;
    std::process::exit(0);
}

/// Opens the update URL in the system default browser (fallback).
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
