use crate::config::RecentKind;
use crate::disc::{classify_local_disc_path, DiscKind};
use std::fs;
use std::path::{Path, PathBuf};

const VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "m4v", "mpg", "mpeg", "wmv", "flv", "ts", "m2ts", "ogv",
    "vob",
];
const AUDIO_EXTS: &[&str] = &[
    "flac", "mp3", "ogg", "opus", "wav", "m4a", "aac", "wv", "ape", "alac", "aiff", "wma",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaFilter {
    All,
    Discs,
    Videos,
    Music,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    DvdDisc,
    BluRayDisc,
    DvdAudioDisc,
    Video,
    Audio,
}

impl MediaKind {
    pub fn badge(self) -> &'static str {
        match self {
            MediaKind::DvdDisc => "DVD",
            MediaKind::BluRayDisc => "BLU-RAY",
            MediaKind::DvdAudioDisc => "DVD-AUDIO",
            MediaKind::Video => "VIDEO",
            MediaKind::Audio => "AUDIO",
        }
    }

    pub fn is_disc(self) -> bool {
        matches!(
            self,
            MediaKind::DvdDisc | MediaKind::BluRayDisc | MediaKind::DvdAudioDisc
        )
    }

    pub fn to_recent_kind(self) -> RecentKind {
        match self {
            MediaKind::DvdDisc => RecentKind::Dvd,
            MediaKind::BluRayDisc => RecentKind::BluRay,
            MediaKind::DvdAudioDisc => RecentKind::DvdAudio,
            MediaKind::Video => RecentKind::Video,
            MediaKind::Audio => RecentKind::Audio,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub title: String,
    pub subtitle: String,
    pub path: PathBuf,
    pub kind: MediaKind,
    #[allow(dead_code)]
    pub size_bytes: u64,
}

impl MediaItem {
    pub fn matches_filter(&self, filter: MediaFilter) -> bool {
        match filter {
            MediaFilter::All => true,
            MediaFilter::Discs => self.kind.is_disc(),
            MediaFilter::Videos => self.kind == MediaKind::Video,
            MediaFilter::Music => self.kind == MediaKind::Audio,
        }
    }
}

pub fn is_video_file(path: &Path) -> bool {
    path.extension()
        .map(|e| VIDEO_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .map(|e| AUDIO_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn prettify_title(path: &Path) -> String {
    let raw = if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem().or_else(|| path.file_name())
    }
    .map(|s| s.to_string_lossy().to_string())
    .unwrap_or_else(|| "Untitled".to_string());

    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '_' | '.' => ' ',
            other => other,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        raw
    } else {
        collapsed
    }
}

pub fn format_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".to_string();
    }
    let total = secs.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_size(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else if bytes as f64 >= MIB {
        format!("{:.0} MB", bytes as f64 / MIB)
    } else if bytes > 0 {
        format!("{} KB", (bytes + 1023) / 1024)
    } else {
        String::new()
    }
}

pub fn scan_single_file(path: &Path) -> Option<MediaItem> {
    if !path.is_file() {
        return None;
    }
    let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let size = format_size(size_bytes);
    let folder_label = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let subtitle = if folder_label.is_empty() {
        size
    } else if size.is_empty() {
        folder_label
    } else {
        format!("{folder_label} · {size}")
    };
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let kind = if ext == "iso" || ext == "img" {
        match classify_local_disc_path(path) {
            Some(DiscKind::BluRay) => MediaKind::BluRayDisc,
            Some(DiscKind::DvdAudio) => MediaKind::DvdAudioDisc,
            _ => MediaKind::DvdDisc,
        }
    } else if is_video_file(path) {
        MediaKind::Video
    } else if is_audio_file(path) {
        MediaKind::Audio
    } else {
        return None;
    };
    Some(MediaItem {
        title: prettify_title(path),
        subtitle,
        path: path.to_path_buf(),
        kind,
        size_bytes,
    })
}

pub fn scan_folders(folders: &[String]) -> Vec<MediaItem> {
    let mut items = Vec::new();
    for folder in folders {
        let root = Path::new(folder);
        if root.is_dir() {
            scan_dir(root, 0, &mut items);
        }
    }
    // Deduplicate overlapping folders (e.g. parent + subfolder, trailing slash, or symlinks)
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| {
        let key = fs::canonicalize(&item.path).unwrap_or_else(|_| item.path.clone());
        seen.insert(key)
    });
    items.sort_by(|a, b| {
        let order = |k: MediaKind| match k {
            MediaKind::BluRayDisc => 0,
            MediaKind::DvdDisc => 1,
            MediaKind::DvdAudioDisc => 2,
            MediaKind::Video => 3,
            MediaKind::Audio => 4,
        };
        order(a.kind)
            .cmp(&order(b.kind))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    items
}

fn scan_dir(dir: &Path, depth: usize, out: &mut Vec<MediaItem>) {
    if depth > 4 || out.len() >= 1500 {
        return;
    }

    // If this directory itself is a disc structure (contains VIDEO_TS / BDMV / AUDIO_TS), treat it as one disc item
    if let Some(disc_kind) = classify_local_disc_path(dir) {
        let upper_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_uppercase())
            .unwrap_or_default();
        if !matches!(upper_name.as_str(), "VIDEO_TS" | "BDMV" | "AUDIO_TS") {
            let kind = match disc_kind {
                DiscKind::BluRay => MediaKind::BluRayDisc,
                DiscKind::DvdAudio => MediaKind::DvdAudioDisc,
                _ => MediaKind::DvdDisc,
            };
            let parent = dir
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Disc Folder".to_string());
            out.push(MediaItem {
                title: prettify_title(dir),
                subtitle: format!("{} · {}", kind.badge(), parent),
                path: dir.to_path_buf(),
                kind,
                size_bytes: 0,
            });
            return;
        }
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            scan_dir(&path, depth + 1, out);
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let folder_label = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        if ext == "iso" || ext == "img" {
            let kind = match classify_local_disc_path(&path) {
                Some(DiscKind::BluRay) => MediaKind::BluRayDisc,
                Some(DiscKind::DvdAudio) => MediaKind::DvdAudioDisc,
                _ => MediaKind::DvdDisc,
            };
            let size = format_size(size_bytes);
            let subtitle = if size.is_empty() {
                format!("ISO · {}", kind.badge())
            } else {
                format!("ISO · {} · {}", kind.badge(), size)
            };
            out.push(MediaItem {
                title: prettify_title(&path),
                subtitle,
                path,
                kind,
                size_bytes,
            });
        } else if is_video_file(&path) {
            let size = format_size(size_bytes);
            let subtitle = if folder_label.is_empty() {
                size
            } else if size.is_empty() {
                folder_label
            } else {
                format!("{folder_label} · {size}")
            };
            out.push(MediaItem {
                title: prettify_title(&path),
                subtitle,
                path,
                kind: MediaKind::Video,
                size_bytes,
            });
        } else if is_audio_file(&path) {
            let subtitle = if folder_label.is_empty() {
                ext.to_ascii_uppercase()
            } else {
                format!("{folder_label} · {}", ext.to_ascii_uppercase())
            };
            out.push(MediaItem {
                title: prettify_title(&path),
                subtitle,
                path,
                kind: MediaKind::Audio,
                size_bytes,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_helpers() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(65.9), "1:05");
        assert_eq!(format_time(3723.0), "1:02:03");
        assert_eq!(prettify_title(Path::new("/a/Blade.Runner_2049.mkv")), "Blade Runner 2049");
    }

    #[test]
    fn scans_disc_folder_as_single_item() {
        let base = std::env::temp_dir().join("spindeck_scan_test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("MyDVD/VIDEO_TS")).unwrap();
        fs::write(base.join("MyDVD/VIDEO_TS/VTS_01_1.VOB"), b"x").unwrap();
        fs::write(base.join("clip.mp4"), b"x").unwrap();
        fs::write(base.join("song.flac"), b"x").unwrap();
        let found = scan_folders(&[base.to_string_lossy().to_string()]);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].kind, MediaKind::DvdDisc);
        assert_eq!(found[0].title, "MyDVD");
        assert_eq!(found[1].kind, MediaKind::Video);
        assert_eq!(found[2].kind, MediaKind::Audio);
        let _ = fs::remove_dir_all(&base);
    }
}
