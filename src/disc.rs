use std::ffi::{CStr, CString};
use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::os::raw::{c_char, c_int};
#[cfg(unix)]
use std::os::raw::c_ulong;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(unix)]
const O_NONBLOCK: c_int = 0x800;
#[cfg(unix)]
const CDROM_DRIVE_STATUS: c_ulong = 0x5326;
#[cfg(unix)]
const CDS_NO_DISC: c_int = 1;
#[cfg(unix)]
const CDS_TRAY_OPEN: c_int = 2;
#[cfg(unix)]
const CDS_DISC_OK: c_int = 4;

#[cfg(unix)]
extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

#[cfg(windows)]
const DRIVE_CDROM: u32 = 5;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeA(lp_root_path_name: *const c_char) -> u32;
}

#[repr(C)]
struct CdIoT {
    _private: [u8; 0],
}

#[repr(C)]
struct CdTextT {
    _private: [u8; 0],
}

const DRIVER_UNKNOWN: c_int = 0;

// discmode_t from <cdio/disc.h>
const CDIO_DISC_MODE_CD_DA: c_int = 0;
const CDIO_DISC_MODE_CD_DATA: c_int = 1;
const CDIO_DISC_MODE_CD_XA: c_int = 2;
const CDIO_DISC_MODE_CD_MIXED: c_int = 3;
const CDIO_DISC_MODE_DVD_ROM: c_int = 4;
const CDIO_DISC_MODE_DVD_OTHER: c_int = 15;
const CDIO_DISC_MODE_NO_INFO: c_int = 16;
const CDIO_DISC_MODE_ERROR: c_int = 17;

// track_format_t from <cdio/track.h>
const TRACK_FORMAT_AUDIO: c_int = 0;

// cdtext_field_t from <cdio/cdtext.h>
const CDTEXT_FIELD_TITLE: c_int = 0;
const CDTEXT_FIELD_PERFORMER: c_int = 1;

const CDIO_CD_FRAMES_PER_SEC: i32 = 75;

#[link(name = "cdio")]
extern "C" {
    fn cdio_open(psz_source: *const c_char, driver_id: c_int) -> *mut CdIoT;
    fn cdio_destroy(p_cdio: *mut CdIoT);
    fn cdio_get_discmode(p_cdio: *mut CdIoT) -> c_int;
    fn cdio_get_first_track_num(p_cdio: *const CdIoT) -> u8;
    fn cdio_get_num_tracks(p_cdio: *const CdIoT) -> u8;
    fn cdio_get_track_format(p_cdio: *const CdIoT, i_track: u8) -> c_int;
    fn cdio_get_track_lsn(p_cdio: *const CdIoT, i_track: u8) -> i32;
    fn cdio_get_track_last_lsn(p_cdio: *const CdIoT, i_track: u8) -> i32;
    fn cdio_get_cdtext(p_cdio: *mut CdIoT) -> *mut CdTextT;
    fn cdtext_get_const(p_cdtext: *const CdTextT, field: c_int, track: u8) -> *const c_char;
    fn cdio_eject_media_drive(psz_drive: *const c_char) -> c_int;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscKind {
    Empty,
    AudioCd,
    DvdVideo,
    DvdAudio,
    BluRay,
    DataDisc,
}

impl DiscKind {
    pub fn label(self) -> &'static str {
        match self {
            DiscKind::Empty => "No Disc",
            DiscKind::AudioCd => "Audio CD",
            DiscKind::DvdVideo => "DVD-Video",
            DiscKind::DvdAudio => "DVD-Audio",
            DiscKind::BluRay => "Blu-ray",
            DiscKind::DataDisc => "Data Disc",
        }
    }

    pub fn supports_disc_menu(self) -> bool {
        matches!(self, DiscKind::DvdVideo | DiscKind::BluRay)
    }
}

#[derive(Debug, Clone)]
pub struct AudioTrack {
    pub number: u8,
    pub title: String,
    pub performer: String,
    pub duration_secs: f64,
}

#[derive(Debug, Clone)]
pub struct DiscInfo {
    pub kind: DiscKind,
    pub device: Option<String>,
    pub title: String,
    pub artist: String,
    pub tracks: Vec<AudioTrack>,
    #[allow(dead_code)]
    pub mount_point: Option<String>,
}

impl DiscInfo {
    pub fn empty(device: Option<String>) -> Self {
        Self {
            kind: DiscKind::Empty,
            device,
            title: "No Disc Inserted".to_string(),
            artist: "Insert an Audio CD, DVD, or Blu-ray".to_string(),
            tracks: Vec::new(),
            mount_point: None,
        }
    }

    pub fn has_disc(&self) -> bool {
        self.kind != DiscKind::Empty
    }
}

#[derive(Debug, Clone)]
pub struct PlaybackTarget {
    pub url: String,
    pub device_option: Option<(&'static str, String)>,
    pub title: String,
    pub subtitle: String,
    pub disc_kind: Option<DiscKind>,
    pub is_audio_only: bool,
    pub use_disc_menu: bool,
}

pub fn find_optical_devices(preferred: &str) -> Vec<String> {
    let mut devices = Vec::new();
    if !preferred.trim().is_empty() {
        let p = preferred.trim();
        if Path::new(p).exists() {
            devices.push(p.to_string());
        }
    }
    #[cfg(unix)]
    {
        for i in 0..8 {
            let dev = format!("/dev/sr{i}");
            if Path::new(&dev).exists() && !devices.contains(&dev) {
                devices.push(dev);
            }
        }
        for alias in ["/dev/cdrom", "/dev/dvd", "/dev/cdrw", "/dev/dvdrw"] {
            if Path::new(alias).exists() {
                let resolved = fs::canonicalize(alias)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| alias.to_string());
                if !devices.contains(&resolved) {
                    devices.push(resolved);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if (mask & (1 << i)) != 0 {
                let letter = (b'A' + i as u8) as char;
                let root = format!("{letter}:\\");
                if let Ok(croot) = CString::new(root.as_str()) {
                    if unsafe { GetDriveTypeA(croot.as_ptr()) } == DRIVE_CDROM {
                        devices.push(format!("{letter}:"));
                    }
                }
            }
        }
    }
    devices
}

pub fn has_java_runtime() -> bool {
    Command::new("which")
        .arg("java")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn find_mount_point_for_device(device: &str) -> Option<String> {
    let canonical = fs::canonicalize(device)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| device.to_string());
    let mounts = fs::read_to_string("/proc/mounts").ok()?;
    for line in mounts.lines() {
        let mut parts = line.split_whitespace();
        let dev = parts.next()?;
        let mount = parts.next()?;
        if dev == device || dev == canonical {
            return Some(mount.replace("\\040", " "));
        }
    }
    None
}

fn classify_mounted_dir(path: &Path) -> Option<DiscKind> {
    if path.join("BDMV").is_dir() || path.join("bdmv").is_dir() {
        return Some(DiscKind::BluRay);
    }
    if path.join("AUDIO_TS").is_dir() {
        // Hybrid DVD-Video/DVD-Audio: check if AUDIO_TS actually contains files
        if let Ok(entries) = fs::read_dir(path.join("AUDIO_TS")) {
            if entries.filter_map(|e| e.ok()).next().is_some() {
                return Some(DiscKind::DvdAudio);
            }
        }
    }
    if path.join("VIDEO_TS").is_dir() || path.join("video_ts").is_dir() {
        return Some(DiscKind::DvdVideo);
    }
    None
}

/// Detect whether a local path (folder or .iso file) is a DVD, DVD-Audio, or Blu-ray structure.
pub fn classify_local_disc_path(path: &Path) -> Option<DiscKind> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default();

    if path.is_dir() {
        if name == "BDMV" {
            return Some(DiscKind::BluRay);
        }
        if name == "VIDEO_TS" {
            return Some(DiscKind::DvdVideo);
        }
        if name == "AUDIO_TS" {
            return Some(DiscKind::DvdAudio);
        }
        return classify_mounted_dir(path);
    }

    if path.is_file() {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "iso" || ext == "img" {
            // Heuristic: peek at ISO for BDMV / AUDIO_TS / VIDEO_TS signatures safely
            return sniff_iso_kind(path);
        }
    }
    None
}

fn sniff_iso_kind(path: &Path) -> Option<DiscKind> {
    // Check filename hints first, then peek UDF/ISO volume descriptor area without reading full image.
    let lower = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower.contains("bluray") || lower.contains("blu-ray") || lower.contains("bdmv") || lower.contains("bdrip") {
        return Some(DiscKind::BluRay);
    }
    if lower.contains("dvda") || lower.contains("dvd-audio") {
        return Some(DiscKind::DvdAudio);
    }
    if let Ok(mut file) = fs::File::open(path) {
        use std::io::{Read, Seek, SeekFrom};
        let mut buf = vec![0u8; 1024 * 1024]; // first 1 MiB covers ISO9660/UDF directory records on most images
        let n = file.read(&mut buf).unwrap_or(0);
        let slice = &buf[..n];
        if contains_ascii(slice, b"BDMV") {
            return Some(DiscKind::BluRay);
        }
        if contains_ascii(slice, b"VIDEO_TS") {
            return Some(DiscKind::DvdVideo);
        }
        if contains_ascii(slice, b"AUDIO_TS") {
            return Some(DiscKind::DvdAudio);
        }
        if file.seek(SeekFrom::Start(2 * 1024 * 1024)).is_ok() {
            let n2 = file.read(&mut buf).unwrap_or(0);
            let slice2 = &buf[..n2];
            if contains_ascii(slice2, b"BDMV") {
                return Some(DiscKind::BluRay);
            }
            if contains_ascii(slice2, b"VIDEO_TS") {
                return Some(DiscKind::DvdVideo);
            }
        }
    }
    // Default .iso images to DVD-Video so mpv opens them with DVD/disc-menu probing
    Some(DiscKind::DvdVideo)
}

fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn cdtext_field(cdtext: *const CdTextT, field: c_int, track: u8) -> Option<String> {
    if cdtext.is_null() {
        return None;
    }
    unsafe {
        let ptr = cdtext_get_const(cdtext, field, track);
        if ptr.is_null() {
            return None;
        }
        let s = CStr::from_ptr(ptr).to_string_lossy().trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

pub fn probe_optical_disc(preferred_device: &str) -> DiscInfo {
    let devices = find_optical_devices(preferred_device);
    let Some(device) = devices.first().cloned() else {
        return DiscInfo::empty(None);
    };

    let c_dev = match CString::new(device.as_str()) {
        Ok(c) => c,
        Err(_) => return DiscInfo::empty(Some(device)),
    };

    let cdio = unsafe { cdio_open(c_dev.as_ptr(), DRIVER_UNKNOWN) };
    if cdio.is_null() {
        // Fallback: check if device is mounted
        if let Some(mount) = find_mount_point_for_device(&device) {
            if let Some(kind) = classify_mounted_dir(Path::new(&mount)) {
                let label = Path::new(&mount)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| kind.label().to_string());
                return DiscInfo {
                    kind,
                    device: Some(device),
                    title: label,
                    artist: kind.label().to_string(),
                    tracks: Vec::new(),
                    mount_point: Some(mount),
                };
            }
        }
        return DiscInfo::empty(Some(device));
    }

    let mode = unsafe { cdio_get_discmode(cdio) };
    let mount_point = find_mount_point_for_device(&device);

    if mode == CDIO_DISC_MODE_NO_INFO || mode == CDIO_DISC_MODE_ERROR {
        unsafe { cdio_destroy(cdio) };
        if let Some(ref mount) = mount_point {
            if let Some(kind) = classify_mounted_dir(Path::new(mount)) {
                let label = Path::new(mount)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| kind.label().to_string());
                return DiscInfo {
                    kind,
                    device: Some(device),
                    title: label,
                    artist: kind.label().to_string(),
                    tracks: Vec::new(),
                    mount_point,
                };
            }
        }
        return DiscInfo::empty(Some(device));
    }

    let first_track = unsafe { cdio_get_first_track_num(cdio) };
    let num_tracks = unsafe { cdio_get_num_tracks(cdio) };
    let mut audio_tracks = Vec::new();
    let cdtext = unsafe { cdio_get_cdtext(cdio) };
    let album_title = cdtext_field(cdtext, CDTEXT_FIELD_TITLE, 0);
    let album_artist = cdtext_field(cdtext, CDTEXT_FIELD_PERFORMER, 0);

    if first_track != 0xFF && num_tracks > 0 && num_tracks < 100 {
        for idx in 0..num_tracks {
            let track_num = first_track.saturating_add(idx);
            let fmt = unsafe { cdio_get_track_format(cdio, track_num) };
            if fmt == TRACK_FORMAT_AUDIO {
                let start = unsafe { cdio_get_track_lsn(cdio, track_num) };
                let last = unsafe { cdio_get_track_last_lsn(cdio, track_num) };
                let dur = if start >= 0 && last >= start {
                    (last - start + 1) as f64 / CDIO_CD_FRAMES_PER_SEC as f64
                } else {
                    0.0
                };
                let title = cdtext_field(cdtext, CDTEXT_FIELD_TITLE, track_num)
                    .unwrap_or_else(|| format!("Track {track_num:02}"));
                let performer = cdtext_field(cdtext, CDTEXT_FIELD_PERFORMER, track_num)
                    .or_else(|| album_artist.clone())
                    .unwrap_or_default();
                audio_tracks.push(AudioTrack {
                    number: track_num,
                    title,
                    performer,
                    duration_secs: dur,
                });
            }
        }
    }

    unsafe { cdio_destroy(cdio) };

    let kind = if mode == CDIO_DISC_MODE_CD_DA
        || (mode == CDIO_DISC_MODE_CD_MIXED && !audio_tracks.is_empty())
        || !audio_tracks.is_empty()
    {
        DiscKind::AudioCd
    } else if let Some(ref mount) = mount_point {
        classify_mounted_dir(Path::new(mount)).unwrap_or({
            if (CDIO_DISC_MODE_DVD_ROM..=CDIO_DISC_MODE_DVD_OTHER).contains(&mode) {
                DiscKind::DvdVideo
            } else {
                DiscKind::DataDisc
            }
        })
    } else if (CDIO_DISC_MODE_DVD_ROM..=CDIO_DISC_MODE_DVD_OTHER).contains(&mode) {
        DiscKind::DvdVideo
    } else if mode == CDIO_DISC_MODE_CD_DATA || mode == CDIO_DISC_MODE_CD_XA {
        DiscKind::DataDisc
    } else {
        DiscKind::DataDisc
    };

    let default_title = mount_point
        .as_deref()
        .and_then(|m| Path::new(m).file_name())
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| kind.label().to_string());

    let title = if kind == DiscKind::AudioCd {
        album_title.unwrap_or_else(|| format!("Audio CD ({} tracks)", audio_tracks.len()))
    } else {
        default_title
    };

    let artist = if kind == DiscKind::AudioCd {
        album_artist.unwrap_or_else(|| "Compact Disc Digital Audio".to_string())
    } else {
        kind.label().to_string()
    };

    DiscInfo {
        kind,
        device: Some(device),
        title,
        artist,
        tracks: audio_tracks,
        mount_point,
    }
}

pub fn eject_disc(preferred_device: &str) -> Result<String, String> {
    let devices = find_optical_devices(preferred_device);
    let Some(device) = devices.first().cloned() else {
        return Err("No optical disc drive detected".to_string());
    };

    match Command::new("eject").arg(&device).output() {
        Ok(out) if out.status.success() => return Ok(format!("Ejected {device}")),
        _ => {}
    }

    if let Ok(c_dev) = CString::new(device.as_str()) {
        let rc = unsafe { cdio_eject_media_drive(c_dev.as_ptr()) };
        if rc == 0 {
            return Ok(format!("Ejected {device}"));
        }
    }

    Err(format!("Could not eject {device}"))
}

/// Queries Linux `CDROM_DRIVE_STATUS` on the optical drive.
/// Returns `Some(true)` if the tray is open, `Some(false)` if closed, or `None` if unknown.
#[cfg(unix)]
pub fn is_tray_open(preferred_device: &str) -> Option<bool> {
    let devices = find_optical_devices(preferred_device);
    let device = devices.first()?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(device)
        .ok()?;
    let status = unsafe { ioctl(file.as_raw_fd(), CDROM_DRIVE_STATUS, 0) };
    match status {
        CDS_TRAY_OPEN => Some(true),
        CDS_NO_DISC | CDS_DISC_OK => Some(false),
        _ => None,
    }
}

#[cfg(windows)]
pub fn is_tray_open(_preferred_device: &str) -> Option<bool> {
    None
}

/// Smart tray toggle: closes if open (`eject -t`), opens if closed (`eject`),
/// or delegates to `eject -T` if drive status cannot be queried.
/// Returns `(status_message, tray_is_now_open)`.
pub fn toggle_disc_tray(preferred_device: &str) -> Result<(String, bool), String> {
    let devices = find_optical_devices(preferred_device);
    let Some(device) = devices.first().cloned() else {
        return Err("No optical disc drive detected".to_string());
    };

    match is_tray_open(preferred_device) {
        Some(true) => close_disc_tray(preferred_device).map(|m| (m, false)),
        Some(false) => eject_disc(preferred_device).map(|m| (m, true)),
        None => match Command::new("eject").args(["-T", &device]).output() {
            Ok(out) if out.status.success() => {
                let open_now = is_tray_open(preferred_device).unwrap_or(false);
                let msg = if open_now {
                    format!("Ejected {device}")
                } else {
                    format!("Closed tray on {device}")
                };
                Ok((msg, open_now))
            }
            _ => eject_disc(preferred_device).map(|m| (m, true)),
        },
    }
}

pub fn close_disc_tray(preferred_device: &str) -> Result<String, String> {
    let devices = find_optical_devices(preferred_device);
    let Some(device) = devices.first().cloned() else {
        return Err("No optical disc drive detected".to_string());
    };

    match Command::new("eject").args(["-t", &device]).output() {
        Ok(out) if out.status.success() => Ok(format!("Closed tray on {device}")),
        _ => Err(format!("Could not close tray on {device}")),
    }
}

/// Normalize a disc directory path (e.g. strip trailing VIDEO_TS / BDMV / AUDIO_TS to disc root).
pub fn normalize_disc_root(path: &Path) -> PathBuf {
    let upper = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default();
    if matches!(upper.as_str(), "VIDEO_TS" | "BDMV" | "AUDIO_TS") {
        path.parent().unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    }
}

pub fn build_disc_target(info: &DiscInfo, boot_to_menu: bool, track: Option<u8>) -> Option<PlaybackTarget> {
    let device = info.device.clone()?;
    match info.kind {
        DiscKind::AudioCd => {
            let url = match track {
                Some(t) => format!("cdda://{t}"),
                None => "cdda://".to_string(),
            };
            Some(PlaybackTarget {
                url,
                device_option: Some(("cdda-device", device)),
                title: info.title.clone(),
                subtitle: info.artist.clone(),
                disc_kind: Some(DiscKind::AudioCd),
                is_audio_only: true,
                use_disc_menu: false,
            })
        }
        DiscKind::DvdVideo => Some(PlaybackTarget {
            url: if boot_to_menu {
                "dvd://menu".to_string()
            } else {
                "dvd://".to_string()
            },
            device_option: Some(("dvd-device", device)),
            title: info.title.clone(),
            subtitle: if boot_to_menu {
                "DVD-Video · Disc Menu".to_string()
            } else {
                "DVD-Video".to_string()
            },
            disc_kind: Some(DiscKind::DvdVideo),
            is_audio_only: false,
            use_disc_menu: boot_to_menu,
        }),
        DiscKind::BluRay => Some(PlaybackTarget {
            url: if boot_to_menu {
                "bd://menu".to_string()
            } else {
                "bd://".to_string()
            },
            device_option: Some(("bluray-device", device)),
            title: info.title.clone(),
            subtitle: if boot_to_menu {
                "Blu-ray · Disc Menu".to_string()
            } else {
                "Blu-ray".to_string()
            },
            disc_kind: Some(DiscKind::BluRay),
            is_audio_only: false,
            use_disc_menu: boot_to_menu,
        }),
        DiscKind::DvdAudio => Some(PlaybackTarget {
            url: "dvda://".to_string(),
            device_option: Some(("dvda-device", device)),
            title: info.title.clone(),
            subtitle: "DVD-Audio".to_string(),
            disc_kind: Some(DiscKind::DvdAudio),
            is_audio_only: false,
            use_disc_menu: false,
        }),
        _ => None,
    }
}

pub fn build_path_target(path: &Path, title_override: Option<&str>, boot_to_menu: bool) -> PlaybackTarget {
    let disc_kind = classify_local_disc_path(path);
    let root = if path.is_dir() {
        normalize_disc_root(path)
    } else {
        path.to_path_buf()
    };
    let title = title_override
        .map(|s| s.to_string())
        .unwrap_or_else(|| crate::library::prettify_title(&root));

    match disc_kind {
        Some(DiscKind::DvdVideo) => PlaybackTarget {
            url: if boot_to_menu {
                "dvd://menu".to_string()
            } else {
                "dvd://".to_string()
            },
            device_option: Some(("dvd-device", root.to_string_lossy().to_string())),
            title,
            subtitle: if boot_to_menu {
                "DVD-Video · Disc Menu".to_string()
            } else {
                "DVD-Video".to_string()
            },
            disc_kind: Some(DiscKind::DvdVideo),
            is_audio_only: false,
            use_disc_menu: boot_to_menu,
        },
        Some(DiscKind::BluRay) => PlaybackTarget {
            url: if boot_to_menu {
                "bd://menu".to_string()
            } else {
                "bd://".to_string()
            },
            device_option: Some(("bluray-device", root.to_string_lossy().to_string())),
            title,
            subtitle: if boot_to_menu {
                "Blu-ray · Disc Menu".to_string()
            } else {
                "Blu-ray".to_string()
            },
            disc_kind: Some(DiscKind::BluRay),
            is_audio_only: false,
            use_disc_menu: boot_to_menu,
        },
        Some(DiscKind::DvdAudio) => PlaybackTarget {
            url: "dvda://".to_string(),
            device_option: Some(("dvda-device", root.to_string_lossy().to_string())),
            title,
            subtitle: "DVD-Audio".to_string(),
            disc_kind: Some(DiscKind::DvdAudio),
            is_audio_only: false,
            use_disc_menu: false,
        },
        _ => {
            let is_audio = crate::library::is_audio_file(path);
            let subtitle = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| if is_audio { "Audio" } else { "Video" }.to_string());
            PlaybackTarget {
                url: path.to_string_lossy().to_string(),
                device_option: None,
                title,
                subtitle,
                disc_kind: None,
                is_audio_only: is_audio,
                use_disc_menu: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_disc_folders() {
        assert_eq!(
            normalize_disc_root(Path::new("/media/MyMovie/VIDEO_TS")),
            PathBuf::from("/media/MyMovie")
        );
        assert_eq!(
            normalize_disc_root(Path::new("/media/Concert/BDMV")),
            PathBuf::from("/media/Concert")
        );
        assert_eq!(
            normalize_disc_root(Path::new("/media/Album/AUDIO_TS")),
            PathBuf::from("/media/Album")
        );
    }

    #[test]
    fn build_targets_for_menu() {
        let info = DiscInfo {
            kind: DiscKind::DvdVideo,
            device: Some("/dev/sr0".into()),
            title: "Sci-Fi Anthology".into(),
            artist: "DVD-Video".into(),
            tracks: vec![],
            mount_point: None,
        };
        let t = build_disc_target(&info, true, None).unwrap();
        assert_eq!(t.url, "dvd://menu");
        assert_eq!(t.device_option.unwrap().0, "dvd-device");
        assert!(t.use_disc_menu);

        let bd = DiscInfo {
            kind: DiscKind::BluRay,
            device: Some("/dev/sr0".into()),
            title: "Live Blu-ray".into(),
            artist: "Blu-ray".into(),
            tracks: vec![],
            mount_point: None,
        };
        let bt = build_disc_target(&bd, true, None).unwrap();
        assert_eq!(bt.url, "bd://menu");
        assert_eq!(bt.device_option.unwrap().0, "bluray-device");
    }

    #[test]
    fn sniff_iso_by_name() {
        let dir = std::env::temp_dir().join("spindeck_test_bluray.iso");
        fs::write(&dir, b"dummy").unwrap();
        assert_eq!(classify_local_disc_path(&dir), Some(DiscKind::BluRay));
        let _ = fs::remove_file(dir);
    }
}
