use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_ID: &str = "dev.spindeck.Player";
const DARKMODE_PNG: &[u8] = include_bytes!("../assets/spindeck-darkmode.png");
const LIGHTMODE_PNG: &[u8] = include_bytes!("../assets/spindeck-lightmode.png");
const DARKMODE_SVG: &[u8] = include_bytes!("../assets/spindeck-darkmode.svg");
const LIGHTMODE_SVG: &[u8] = include_bytes!("../assets/spindeck-lightmode.svg");

/// Checks the OS light/dark preference once at startup and updates the installed
/// `dev.spindeck.Player` icon files only if they differ from the matching variant.
pub fn sync_icon_for_os_theme() {
    let Some(data_dir) = dirs::data_dir() else {
        return;
    };
    let hicolor = data_dir.join("icons").join("hicolor");
    let png_path = hicolor.join("512x512").join("apps").join(format!("{APP_ID}.png"));
    let svg_path = hicolor.join("scalable").join("apps").join(format!("{APP_ID}.svg"));
    let desktop_path = data_dir.join("applications").join(format!("{APP_ID}.desktop"));

    // Only manage installed icons if SpinDeck is installed for the current user
    if !desktop_path.exists() && !png_path.exists() && !svg_path.exists() {
        return;
    }

    let is_dark = detect_dark_os();
    let (want_png, want_svg) = if is_dark {
        (DARKMODE_PNG, DARKMODE_SVG)
    } else {
        (LIGHTMODE_PNG, LIGHTMODE_SVG)
    };

    let changed_png = write_if_changed(&png_path, want_png);
    let changed_svg = write_if_changed(&svg_path, want_svg);

    if changed_png || changed_svg {
        refresh_icon_cache(&hicolor);
    }
}

fn write_if_changed(path: &Path, desired: &[u8]) -> bool {
    if let Ok(existing) = fs::read(path) {
        if existing == desired {
            return false;
        }
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, desired).is_ok()
}

fn refresh_icon_cache(hicolor: &PathBuf) {
    #[cfg(unix)]
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(hicolor)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    #[cfg(windows)]
    let _ = hicolor;
}

pub fn parse_gsettings_color_scheme(scheme: &str, gtk_theme: &str) -> Option<bool> {
    let s = scheme.to_ascii_lowercase();
    if s.contains("prefer-dark") {
        return Some(true);
    }
    if s.contains("prefer-light") || s.contains("default") {
        return Some(gtk_theme.to_ascii_lowercase().contains("dark"));
    }
    None
}

pub fn parse_kde_color_scheme(scheme: &str) -> Option<bool> {
    let s = scheme.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s.contains("light") {
        return Some(false);
    }
    if s.contains("dark") || s.contains("breeze") {
        return Some(true);
    }
    None
}

pub fn parse_gtk_settings_ini(contents: &str) -> Option<bool> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("gtk-application-prefer-dark-theme") {
            let v = val.trim_start().strip_prefix('=')?.trim().to_ascii_lowercase();
            return match v.as_str() {
                "1" | "true" => Some(true),
                "0" | "false" => Some(false),
                _ => None,
            };
        }
    }
    None
}

fn cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(windows)]
fn detect_windows_dark_theme() -> Option<bool> {
    let out = cmd_stdout(
        "reg",
        &[
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ],
    )?;
    if out.contains("0x0") {
        Some(true)
    } else if out.contains("0x1") {
        Some(false)
    } else {
        None
    }
}

fn detect_dark_os() -> bool {
    #[cfg(windows)]
    if let Some(dark) = detect_windows_dark_theme() {
        return dark;
    }

    // 1. GNOME / freedesktop gsettings
    if let Some(scheme) = cmd_stdout("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]) {
        let gtk_theme = cmd_stdout("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"])
            .unwrap_or_default();
        if let Some(dark) = parse_gsettings_color_scheme(&scheme, &gtk_theme) {
            return dark;
        }
    }

    // 2. KDE Plasma 6 / 5
    for bin in ["kreadconfig6", "kreadconfig5"] {
        if let Some(scheme) = cmd_stdout(bin, &["--group", "General", "--key", "ColorScheme"]) {
            if let Some(dark) = parse_kde_color_scheme(&scheme) {
                return dark;
            }
        }
    }

    // 3. GTK3 settings.ini
    if let Some(cfg_dir) = dirs::config_dir() {
        if let Ok(ini) = fs::read_to_string(cfg_dir.join("gtk-3.0").join("settings.ini")) {
            if let Some(dark) = parse_gtk_settings_ini(&ini) {
                return dark;
            }
        }
    }

    // 4. GTK4 runtime preference
    if let Some(settings) = gtk4::Settings::default() {
        if settings.is_gtk_application_prefer_dark_theme() {
            return true;
        }
    }

    // Default to white-tile icon (dark-mode OS) for best contrast
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gsettings_variants() {
        assert_eq!(parse_gsettings_color_scheme("'prefer-dark'", ""), Some(true));
        assert_eq!(parse_gsettings_color_scheme("'prefer-light'", "'Adwaita'"), Some(false));
        assert_eq!(parse_gsettings_color_scheme("'default'", "'Breeze-Dark'"), Some(true));
        assert_eq!(parse_gsettings_color_scheme("", ""), None);
    }

    #[test]
    fn parses_kde_variants() {
        assert_eq!(parse_kde_color_scheme("BreezeDark"), Some(true));
        assert_eq!(parse_kde_color_scheme("BreezeLight"), Some(false));
        assert_eq!(parse_kde_color_scheme("CatppuccinMochaDark"), Some(true));
        assert_eq!(parse_kde_color_scheme(""), None);
    }

    #[test]
    fn parses_gtk_ini_variants() {
        assert_eq!(parse_gtk_settings_ini("[Settings]\ngtk-application-prefer-dark-theme=1\n"), Some(true));
        assert_eq!(parse_gtk_settings_ini("gtk-application-prefer-dark-theme = true"), Some(true));
        assert_eq!(parse_gtk_settings_ini("gtk-application-prefer-dark-theme = 0"), Some(false));
        assert_eq!(parse_gtk_settings_ini("[Settings]\n"), None);
    }
}
