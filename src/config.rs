use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RecentKind {
    AudioCd,
    Dvd,
    DvdAudio,
    BluRay,
    Video,
    Audio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentItem {
    pub title: String,
    pub subtitle: String,
    pub path: String,
    pub kind: RecentKind,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Playlist {
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub is_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub boot_to_menu: bool,
    pub fullscreen_on_play: bool,
    pub volume: f64,
    pub dvd_region: String,
    pub bluray_region: String,
    pub hwdec: String,
    pub osd_timeout_secs: u64,
    pub optical_device: String,
    pub preferred_audio_lang: String,
    pub preferred_sub_lang: String,
    pub sub_scale: f64,
    pub accent_theme: String,
    pub oled_dim_enabled: bool,
    pub visualizer_enabled: bool,
    pub folders: Vec<String>,
    pub recents: Vec<RecentItem>,
    pub resume_positions: HashMap<String, f64>,
    pub playlists: Vec<Playlist>,
    pub hidden_items: Vec<String>,
    pub single_files: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut folders = Vec::new();
        if let Some(vid) = dirs::video_dir() {
            if vid.exists() {
                folders.push(vid.to_string_lossy().to_string());
            }
        }
        if let Some(mus) = dirs::audio_dir() {
            if mus.exists() {
                folders.push(mus.to_string_lossy().to_string());
            }
        }
        Self {
            boot_to_menu: true,
            fullscreen_on_play: false,
            volume: 85.0,
            dvd_region: "auto".to_string(),
            bluray_region: "auto".to_string(),
            hwdec: "auto-copy".to_string(),
            osd_timeout_secs: 5,
            optical_device: String::new(),
            preferred_audio_lang: "eng".to_string(),
            preferred_sub_lang: String::new(),
            sub_scale: 1.0,
            accent_theme: "cyan".to_string(),
            oled_dim_enabled: true,
            visualizer_enabled: true,
            folders,
            recents: Vec::new(),
            resume_positions: HashMap::new(),
            playlists: Vec::new(),
            hidden_items: Vec::new(),
            single_files: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("spindeck")
            .join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let mut cfg: Self = match fs::read_to_string(path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_default(),
            Err(_) => Self::default(),
        };
        cfg.dedupe_folders();
        cfg
    }

    pub fn save(&self) {
        let path = Self::config_path();
        let _ = self.save_to(&path);
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(path, json)
    }

    pub fn add_recent(&mut self, item: RecentItem) {
        self.recents.retain(|r| r.path != item.path);
        self.recents.insert(0, item);
        self.recents.truncate(12);
    }

    /// Removes any history entries whose file or folder no longer exists on disk.
    /// Returns `true` if at least one entry was removed.
    pub fn prune_missing_recents(&mut self) -> bool {
        let before = self.recents.len();
        self.recents.retain(|r| Path::new(&r.path).exists());
        self.recents.len() != before
    }

    pub fn add_folder(&mut self, path: String) -> bool {
        let norm = normalize_folder_path(&path);
        if !self.folders.iter().any(|f| normalize_folder_path(f) == norm) {
            self.folders.push(norm);
            return true;
        }
        false
    }

    pub fn remove_folder(&mut self, path: &str) {
        let norm = normalize_folder_path(path);
        self.folders.retain(|f| f != path && normalize_folder_path(f) != norm);
    }

    pub fn dedupe_folders(&mut self) {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for f in self.folders.drain(..) {
            let norm = normalize_folder_path(&f);
            if !seen.contains(&norm) {
                seen.push(norm.clone());
                out.push(norm);
            }
        }
        self.folders = out;
    }

    pub fn set_resume(&mut self, key: &str, position: f64, duration: f64) {
        if key.is_empty() || duration <= 60.0 {
            return;
        }
        if position < 15.0 || position >= duration * 0.95 {
            self.resume_positions.remove(key);
        } else {
            self.resume_positions.insert(key.to_string(), position);
        }
    }

    pub fn resume_for(&self, key: &str) -> Option<f64> {
        self.resume_positions.get(key).copied().filter(|&p| p >= 15.0)
    }

    pub fn add_playlist(&mut self, name: String, paths: Vec<String>, is_audio: bool) {
        if paths.is_empty() {
            return;
        }
        self.playlists.push(Playlist {
            name,
            paths,
            is_audio,
        });
    }

    pub fn remove_playlist(&mut self, index: usize) {
        if index < self.playlists.len() {
            self.playlists.remove(index);
        }
    }

    pub fn hide_item(&mut self, path: &str) {
        if !self.hidden_items.iter().any(|p| p == path) {
            self.hidden_items.push(path.to_string());
        }
    }

    pub fn clear_hidden_items(&mut self) {
        self.hidden_items.clear();
    }

    pub fn add_single_file(&mut self, path: String) {
        let norm = normalize_folder_path(&path);
        self.hidden_items.retain(|h| h != &path && h != &norm);
        if !self.single_files.iter().any(|f| f == &norm) {
            self.single_files.push(norm);
        }
    }
}

fn normalize_folder_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let base = if trimmed.is_empty() && path.starts_with('/') {
        "/"
    } else {
        trimmed
    };
    fs::canonicalize(base)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_recents() {
        let dir = std::env::temp_dir().join("spindeck_cfg_test.json");
        let mut cfg = AppConfig::default();
        cfg.boot_to_menu = true;
        cfg.dvd_region = "1".to_string();
        cfg.add_recent(RecentItem {
            title: "Concert DVD".into(),
            subtitle: "DVD-Video".into(),
            path: "/tmp/concert.iso".into(),
            kind: RecentKind::Dvd,
            timestamp: 100,
        });
        cfg.add_recent(RecentItem {
            title: "Concert DVD".into(),
            subtitle: "DVD-Video".into(),
            path: "/tmp/concert.iso".into(),
            kind: RecentKind::Dvd,
            timestamp: 200,
        });
        assert_eq!(cfg.recents.len(), 1);
        assert_eq!(cfg.recents[0].timestamp, 200);
        cfg.save_to(&dir).unwrap();
        let loaded = AppConfig::load_from(&dir);
        assert_eq!(loaded.dvd_region, "1");
        assert!(loaded.boot_to_menu);
        let _ = fs::remove_file(dir);
    }

    #[test]
    fn folders_deduplicate_trailing_slashes() {
        let mut cfg = AppConfig::default();
        cfg.folders.clear();
        assert!(cfg.add_folder("/tmp/my_media".into()));
        assert!(!cfg.add_folder("/tmp/my_media/".into()));
        assert_eq!(cfg.folders.len(), 1);
    }

    #[test]
    fn playlists_add_and_remove() {
        let mut cfg = AppConfig::default();
        cfg.add_playlist("Music Videos".into(), vec!["/v/1.mp4".into(), "/v/2.mkv".into()], false);
        assert_eq!(cfg.playlists.len(), 1);
        assert_eq!(cfg.playlists[0].paths.len(), 2);
        cfg.remove_playlist(0);
        assert!(cfg.playlists.is_empty());
    }

    #[test]
    fn resume_positions_save_and_clear() {
        let mut cfg = AppConfig::default();
        cfg.set_resume("/movies/a.mkv", 10.0, 3600.0);
        assert_eq!(cfg.resume_for("/movies/a.mkv"), None);
        cfg.set_resume("/movies/a.mkv", 600.0, 3600.0);
        assert_eq!(cfg.resume_for("/movies/a.mkv"), Some(600.0));
        cfg.set_resume("/movies/a.mkv", 3500.0, 3600.0);
        assert_eq!(cfg.resume_for("/movies/a.mkv"), None);
    }

    #[test]
    fn prunes_missing_recents() {
        let existing = std::env::temp_dir().join("spindeck_existing_recent.mp4");
        fs::write(&existing, b"data").unwrap();
        let mut cfg = AppConfig::default();
        cfg.add_recent(RecentItem {
            title: "Existing".into(),
            subtitle: "Video".into(),
            path: existing.to_string_lossy().to_string(),
            kind: RecentKind::Video,
            timestamp: 100,
        });
        cfg.add_recent(RecentItem {
            title: "Deleted".into(),
            subtitle: "Video".into(),
            path: "/tmp/spindeck_definitely_missing_file_98765.mkv".into(),
            kind: RecentKind::Video,
            timestamp: 200,
        });
        assert_eq!(cfg.recents.len(), 2);
        assert!(cfg.prune_missing_recents());
        assert_eq!(cfg.recents.len(), 1);
        assert_eq!(cfg.recents[0].title, "Existing");
        assert!(!cfg.prune_missing_recents());
        let _ = fs::remove_file(existing);
    }
}
