use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::UNIX_EPOCH;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Creates a child `Command` that resolves bundled companion executables next to
/// `spindeck.exe` first on Windows (e.g. `ffmpeg.exe`, `ffprobe.exe`) and suppresses
/// console window flashes.
fn tool_cmd(program: &str) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = if let Some(bundled) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(format!("{program}.exe"))))
            .filter(|p| p.is_file())
        {
            Command::new(bundled)
        } else {
            Command::new(program)
        };
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        if let Some(bundled) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(program)))
            .filter(|p| p.is_file())
        {
            Command::new(bundled)
        } else {
            Command::new(program)
        }
    }
}

const THUMB_WIDTH: u32 = 512;
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];
const SIDECAR_STEMS: &[&str] = &[
    "poster",
    "cover",
    "folder",
    "album",
    "front",
    "artwork",
    "thumb",
    "thumbnail",
    "fanart",
    "disc",
];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "m4v", "mpg", "mpeg", "wmv", "flv", "ts", "m2ts", "ogv",
    "vob",
];

#[derive(Debug, Clone)]
pub struct ThumbnailResult {
    pub source_path: PathBuf,
    pub thumb_path: Option<PathBuf>,
}

/// Manages asynchronous, disk-cached thumbnail extraction and keyframe capture.
pub struct ThumbnailManager {
    cache_dir: PathBuf,
    req_tx: Sender<PathBuf>,
    res_rx: Receiver<ThumbnailResult>,
    state: Arc<Mutex<ThumbCacheState>>,
}

struct ThumbCacheState {
    resolved: HashMap<PathBuf, Option<PathBuf>>,
    in_flight: HashSet<PathBuf>,
}

impl ThumbnailManager {
    pub fn new() -> Self {
        let cache_dir = default_cache_dir();
        let _ = fs::create_dir_all(&cache_dir);

        let (req_tx, req_rx) = mpsc::channel::<PathBuf>();
        let (res_tx, res_rx) = mpsc::channel::<ThumbnailResult>();
        let state = Arc::new(Mutex::new(ThumbCacheState {
            resolved: HashMap::new(),
            in_flight: HashSet::new(),
        }));

        let worker_cache = cache_dir.clone();
        let worker_state = state.clone();
        thread::spawn(move || {
            for path in req_rx {
                let thumb = resolve_or_generate(&path, &worker_cache);
                if let Ok(mut st) = worker_state.lock() {
                    st.in_flight.remove(&path);
                    st.resolved.insert(path.clone(), thumb.clone());
                }
                if res_tx
                    .send(ThumbnailResult {
                        source_path: path,
                        thumb_path: thumb,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        Self {
            cache_dir,
            req_tx,
            res_rx,
            state,
        }
    }

    /// Returns an already-cached thumbnail path immediately if available.
    /// Otherwise enqueues background generation and returns `None`.
    pub fn get_or_request(&self, source_path: &Path) -> Option<PathBuf> {
        if let Ok(st) = self.state.lock() {
            if let Some(cached) = st.resolved.get(source_path) {
                return cached.clone();
            }
            if st.in_flight.contains(source_path) {
                return None;
            }
        }

        // Fast-path: check if valid disk cache already exists without touching worker thread.
        let key = cache_key_for_path(source_path);
        let jpg_path = self.cache_dir.join(format!("{key}.jpg"));
        let miss_path = self.cache_dir.join(format!("{key}.miss"));
        if is_non_empty_file(&jpg_path) {
            if let Ok(mut st) = self.state.lock() {
                st.resolved
                    .insert(source_path.to_path_buf(), Some(jpg_path.clone()));
            }
            return Some(jpg_path);
        }
        if miss_path.exists() {
            if let Ok(mut st) = self.state.lock() {
                st.resolved.insert(source_path.to_path_buf(), None);
            }
            return None;
        }

        if let Ok(mut st) = self.state.lock() {
            if st.in_flight.insert(source_path.to_path_buf()) {
                let _ = self.req_tx.send(source_path.to_path_buf());
            }
        }
        None
    }

    /// Drains all completed background thumbnail results without blocking.
    pub fn poll_results(&self) -> Vec<ThumbnailResult> {
        let mut out = Vec::new();
        while let Ok(res) = self.res_rx.try_recv() {
            out.push(res);
        }
        out
    }
}

fn default_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("spindeck")
        .join("thumbnails")
}

/// FNV-1a 64-bit hash incorporating path, file size, and mtime so edited files refresh automatically.
pub fn cache_key_for_path(path: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };

    feed(&mut hash, b"v3:");
    feed(&mut hash, path.to_string_lossy().as_bytes());
    if let Ok(meta) = fs::metadata(path) {
        feed(&mut hash, b"|");
        feed(&mut hash, &meta.len().to_le_bytes());
        if let Ok(mtime) = meta.modified() {
            if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                feed(&mut hash, b"|");
                feed(&mut hash, &dur.as_secs().to_le_bytes());
            }
        }
    }
    format!("{hash:016x}")
}

fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 128)
        .unwrap_or(false)
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .map(|e| IMAGE_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_video_ext(path: &Path) -> bool {
    path.extension()
        .map(|e| VIDEO_EXTS.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn resolve_or_generate(path: &Path, cache_dir: &Path) -> Option<PathBuf> {
    if !path.exists() {
        return None;
    }

    let key = cache_key_for_path(path);
    let out_jpg = cache_dir.join(format!("{key}.jpg"));
    let miss_marker = cache_dir.join(format!("{key}.miss"));

    if is_non_empty_file(&out_jpg) {
        return Some(out_jpg);
    }
    if miss_marker.exists() {
        return None;
    }

    let ok = generate_thumbnail_to(path, &out_jpg, cache_dir);
    if ok && is_non_empty_file(&out_jpg) {
        let _ = fs::remove_file(&miss_marker);
        Some(out_jpg)
    } else {
        let _ = fs::remove_file(&out_jpg);
        let _ = fs::write(&miss_marker, b"");
        None
    }
}

fn generate_thumbnail_to(path: &Path, out_jpg: &Path, cache_dir: &Path) -> bool {
    if path.is_dir() {
        return generate_disc_dir_thumbnail(path, out_jpg);
    }

    // 1. Check sidecar artwork next to the file (movie-poster.jpg, cover.jpg, etc.).
    if let Some(img) = find_sidecar_image(path) {
        if transcode_image_to_jpg(&img, out_jpg) {
            return true;
        }
    }

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    // 2. ISO / IMG disc images: try extracting BDMV/META/DL artwork first, then keyframe from main title stream.
    if ext == "iso" || ext == "img" {
        if extract_iso_metadata_image(path, out_jpg, cache_dir) {
            return true;
        }
        return extract_iso_video_keyframe(path, out_jpg, cache_dir);
    }

    // 3. Embedded attached_pic / cover art (MP4/M4V/M4A/MOV, MP3, FLAC, OGG, OPUS, WMA, APE, etc.).
    if let Some(pic_stream) = find_attached_pic_stream(path) {
        if extract_stream_as_jpg(path, pic_stream, out_jpg) {
            return true;
        }
    }

    // 4. Container attachments (MKV cover.jpg / poster.png / small_cover.jpg, etc.).
    if let Some(att_stream) = find_image_attachment_stream(path) {
        let tmp_att = cache_dir.join(format!(
            "tmp_att_{}_{}.bin",
            std::process::id(),
            cache_key_for_path(path)
        ));
        let dumped = dump_attachment_stream(path, att_stream, &tmp_att);
        let converted = dumped && transcode_image_to_jpg(&tmp_att, out_jpg);
        let _ = fs::remove_file(&tmp_att);
        if converted {
            return true;
        }
    }

    // 5. FLAC extra fallback via metaflac if ffprobe didn't surface PICTURE.
    if ext == "flac" {
        let tmp_flac = cache_dir.join(format!(
            "tmp_flac_{}_{}.bin",
            std::process::id(),
            cache_key_for_path(path)
        ));
        let dumped = tool_cmd("metaflac")
            .args([
                "--export-picture-to",
                &tmp_flac.to_string_lossy(),
                &path.to_string_lossy(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success() && is_non_empty_file(&tmp_flac))
            .unwrap_or(false);
        let converted = dumped && transcode_image_to_jpg(&tmp_flac, out_jpg);
        let _ = fs::remove_file(&tmp_flac);
        if converted {
            return true;
        }
    }

    // 6. Video keyframe fallback when no embedded or sidecar image exists.
    if is_video_ext(path) {
        return extract_video_keyframe(path, out_jpg);
    }

    false
}

fn generate_disc_dir_thumbnail(dir: &Path, out_jpg: &Path) -> bool {
    // Blu-ray official metadata thumbnails: BDMV/META/DL/*.jpg|*.png
    let bdmv_dl = dir.join("BDMV").join("META").join("DL");
    if bdmv_dl.is_dir() {
        if let Some(best) = find_largest_image_in_dir(&bdmv_dl) {
            if transcode_image_to_jpg(&best, out_jpg) {
                return true;
            }
        }
    }

    // Sidecar artwork directly in the disc folder.
    if let Some(img) = find_folder_image(dir) {
        if transcode_image_to_jpg(&img, out_jpg) {
            return true;
        }
    }

    // Keyframe fallback from the largest Blu-ray stream (.m2ts) or DVD title (.VOB).
    let stream_dir = dir.join("BDMV").join("STREAM");
    if stream_dir.is_dir() {
        if let Some(main_stream) = find_largest_file_with_ext(&stream_dir, &["m2ts", "mts"]) {
            if extract_video_keyframe(&main_stream, out_jpg) {
                return true;
            }
        }
    }

    let video_ts = dir.join("VIDEO_TS");
    if video_ts.is_dir() {
        if let Some(main_vob) = find_largest_dvd_vob(&video_ts) {
            if extract_video_keyframe(&main_vob, out_jpg) {
                return true;
            }
        }
    }

    false
}

pub fn find_sidecar_image(media_path: &Path) -> Option<PathBuf> {
    let parent = media_path.parent()?;
    let stem = media_path.file_stem()?.to_string_lossy().to_ascii_lowercase();

    let entries: Vec<PathBuf> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image_path(p))
        .collect();

    if entries.is_empty() {
        return None;
    }

    // Exact stem or `<stem>-poster` / `<stem>-thumb` / `<stem>-cover` / `<stem>-fanart`
    let stem_variants = [
        stem.clone(),
        format!("{stem}-poster"),
        format!("{stem}-thumb"),
        format!("{stem}-cover"),
        format!("{stem}-fanart"),
        format!("{stem}_poster"),
        format!("{stem}_cover"),
    ];
    for target in &stem_variants {
        for p in &entries {
            if let Some(ps) = p.file_stem() {
                if ps.to_string_lossy().to_ascii_lowercase() == *target {
                    return Some(p.clone());
                }
            }
        }
    }

    // Common folder artwork (cover.jpg, folder.jpg, poster.jpg, etc.).
    find_folder_image_in_list(&entries)
}

fn find_folder_image(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image_path(p))
        .collect();
    find_folder_image_in_list(&entries)
}

fn find_folder_image_in_list(entries: &[PathBuf]) -> Option<PathBuf> {
    for stem in SIDECAR_STEMS {
        for p in entries {
            if let Some(ps) = p.file_stem() {
                if ps.to_string_lossy().to_ascii_lowercase() == *stem {
                    return Some(p.clone());
                }
            }
        }
    }
    None
}

fn find_largest_image_in_dir(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image_path(p))
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
}

fn find_largest_file_with_ext(dir: &Path, exts: &[&str]) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .map(|e| exts.contains(&e.to_string_lossy().to_ascii_lowercase().as_str()))
                    .unwrap_or(false)
        })
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
}

fn find_largest_dvd_vob(video_ts: &Path) -> Option<PathBuf> {
    // Prefer title VOBs (VTS_XX_1.VOB+) over menu VOBs (*_0.VOB).
    let vobs: Vec<PathBuf> = fs::read_dir(video_ts)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .map(|e| e.to_string_lossy().eq_ignore_ascii_case("vob"))
                    .unwrap_or(false)
        })
        .collect();

    let title_vob = vobs
        .iter()
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_uppercase())
                .unwrap_or_default();
            name.starts_with("VTS_") && !name.ends_with("_0.VOB")
        })
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .cloned();

    title_vob.or_else(|| {
        vobs.into_iter()
            .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ArchiveEntry {
    path: String,
    size: u64,
}

fn list_iso_entries(iso_path: &Path) -> Vec<ArchiveEntry> {
    if let Ok(output) = tool_cmd("bsdtar")
        .args(["-tvf", &iso_path.to_string_lossy()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let entries = parse_bsdtar_listing(&text);
            if !entries.is_empty() {
                return entries;
            }
        }
    }

    // Fallback for UDF 2.50 / Blu-ray ISOs that bsdtar can't parse.
    if let Ok(output) = tool_cmd("7z")
        .args(["l", "-slt", &iso_path.to_string_lossy()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            return parse_7z_slt_listing(&text);
        }
    }

    Vec::new()
}

fn parse_bsdtar_listing(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        // Typical format: -r--r--r--  1 0  0  1073709056 May 12  2018 VIDEO_TS/VTS_01_1.VOB
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('d') {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.len() < 9 {
            continue;
        }
        let size = tokens[4].parse::<u64>().unwrap_or(0);
        // Entry path starts after the 8th whitespace-separated field (date/time/year).
        let mut rem = trimmed;
        let mut ok = true;
        for _ in 0..8 {
            if let Some(pos) = rem.find(|c: char| c.is_whitespace()) {
                rem = rem[pos..].trim_start();
            } else {
                ok = false;
                break;
            }
        }
        if ok && !rem.is_empty() {
            out.push(ArchiveEntry {
                path: rem.to_string(),
                size,
            });
        }
    }
    out
}

fn parse_7z_slt_listing(text: &str) -> Vec<ArchiveEntry> {
    let mut out = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_size: u64 = 0;
    let mut is_dir = false;
    let flush = |out: &mut Vec<ArchiveEntry>, p: &mut Option<String>, s: &mut u64, d: &mut bool| {
        if let Some(path) = p.take() {
            if !*d && !path.is_empty() {
                out.push(ArchiveEntry { path, size: *s });
            }
        }
        *s = 0;
        *d = false;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(&mut out, &mut cur_path, &mut cur_size, &mut is_dir);
        } else if let Some(val) = trimmed.strip_prefix("Path = ") {
            cur_path = Some(val.to_string());
        } else if let Some(val) = trimmed.strip_prefix("Size = ") {
            cur_size = val.parse::<u64>().unwrap_or(0);
        } else if let Some(val) = trimmed.strip_prefix("Folder = ") {
            is_dir = val == "+";
        }
    }
    flush(&mut out, &mut cur_path, &mut cur_size, &mut is_dir);
    out
}

fn pick_best_iso_image_entry(entries: &[ArchiveEntry]) -> Option<&ArchiveEntry> {
    entries
        .iter()
        .filter(|e| {
            let lower = e.path.replace('\\', "/").to_ascii_lowercase();
            (lower.contains("bdmv/meta/dl/")
                || lower.ends_with("/cover.jpg")
                || lower.ends_with("/poster.jpg")
                || lower.ends_with("/cover.png")
                || lower.ends_with("/poster.png"))
                && IMAGE_EXTS.iter().any(|ext| lower.ends_with(&format!(".{ext}")))
        })
        .max_by_key(|e| e.size)
}

fn pick_best_iso_video_entry(entries: &[ArchiveEntry]) -> Option<&ArchiveEntry> {
    let norm = |p: &str| p.replace('\\', "/").to_ascii_uppercase();

    // 1. Blu-ray main stream (.m2ts / .mts)
    let bd = entries
        .iter()
        .filter(|e| {
            let u = norm(&e.path);
            u.contains("BDMV/STREAM/") && (u.ends_with(".M2TS") || u.ends_with(".MTS"))
        })
        .max_by_key(|e| e.size);
    if bd.is_some() {
        return bd;
    }

    // 2. DVD title VOB (VTS_XX_1.VOB+, skipping menu *_0.VOB and VIDEO_TS.VOB)
    let dvd_title = entries
        .iter()
        .filter(|e| {
            let u = norm(&e.path);
            let name = u.rsplit('/').next().unwrap_or(&u);
            name.starts_with("VTS_") && name.ends_with(".VOB") && !name.ends_with("_0.VOB")
        })
        .max_by_key(|e| e.size);
    if dvd_title.is_some() {
        return dvd_title;
    }

    // 3. Any largest video file inside the ISO
    entries
        .iter()
        .filter(|e| {
            let lower = e.path.to_ascii_lowercase();
            VIDEO_EXTS.iter().any(|ext| lower.ends_with(&format!(".{ext}")))
        })
        .max_by_key(|e| e.size)
}

fn read_iso_entry_prefix(
    iso_path: &Path,
    entry_path: &str,
    out_file: &Path,
    max_bytes: usize,
) -> bool {
    let try_cmd = |program: &str, args: &[&str]| -> bool {
        let Ok(mut child) = tool_cmd(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };

        let mut total = 0usize;
        if let (Some(mut stdout), Ok(mut file)) = (child.stdout.take(), fs::File::create(out_file)) {
            let mut buf = [0u8; 64 * 1024];
            while total < max_bytes {
                let to_read = buf.len().min(max_bytes - total);
                match stdout.read(&mut buf[..to_read]) {
                    Ok(0) => break,
                    Ok(n) => {
                        if file.write_all(&buf[..n]).is_err() {
                            break;
                        }
                        total += n;
                    }
                    Err(_) => break,
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        total > 1024
    };

    let iso_s = iso_path.to_string_lossy();
    if try_cmd("bsdtar", &["-xOf", &iso_s, entry_path]) {
        return true;
    }
    try_cmd("7z", &["e", "-so", &iso_s, entry_path])
}

fn extract_iso_metadata_image(iso_path: &Path, out_jpg: &Path, cache_dir: &Path) -> bool {
    let entries = list_iso_entries(iso_path);
    let Some(entry) = pick_best_iso_image_entry(&entries) else {
        return false;
    };

    let tmp_img = cache_dir.join(format!(
        "tmp_iso_img_{}_{}.bin",
        std::process::id(),
        cache_key_for_path(iso_path)
    ));
    let ok = read_iso_entry_prefix(iso_path, &entry.path, &tmp_img, 16 * 1024 * 1024)
        && transcode_image_to_jpg(&tmp_img, out_jpg);
    let _ = fs::remove_file(&tmp_img);
    ok
}

fn extract_iso_video_keyframe(iso_path: &Path, out_jpg: &Path, cache_dir: &Path) -> bool {
    let entries = list_iso_entries(iso_path);
    let Some(entry) = pick_best_iso_video_entry(&entries) else {
        return false;
    };

    let ext = Path::new(&entry.path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "vob".to_string());
    let tmp_vid = cache_dir.join(format!(
        "tmp_iso_vid_{}_{}.{}",
        std::process::id(),
        cache_key_for_path(iso_path),
        ext
    ));

    // Stream only the first 48 MiB of the title stream so even 8 GB ISOs finish quickly.
    let extracted = read_iso_entry_prefix(iso_path, &entry.path, &tmp_vid, 48 * 1024 * 1024);
    let ok = extracted && extract_video_keyframe(&tmp_vid, out_jpg);
    let _ = fs::remove_file(&tmp_vid);
    ok
}

fn find_attached_pic_stream(path: &Path) -> Option<usize> {
    let output = tool_cmd("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=index,codec_type:stream_disposition=attached_pic",
            "-of",
            "csv=p=0",
            &path.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_attached_pic_index(&text)
}

fn parse_attached_pic_index(csv: &str) -> Option<usize> {
    for line in csv.lines() {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() >= 3 && parts[1] == "video" && parts[2] == "1" {
            if let Ok(idx) = parts[0].parse::<usize>() {
                return Some(idx);
            }
        }
    }
    None
}

fn find_image_attachment_stream(path: &Path) -> Option<usize> {
    let output = tool_cmd("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=index,codec_type:stream_tags=filename,mimetype",
            "-of",
            "csv=p=0",
            &path.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_image_attachment_index(&text)
}

fn parse_image_attachment_index(csv: &str) -> Option<usize> {
    let mut fallback: Option<usize> = None;
    for line in csv.lines() {
        let lower = line.to_ascii_lowercase();
        let parts: Vec<&str> = lower.split(',').map(str::trim).collect();
        if parts.len() < 2 || parts[1] != "attachment" {
            continue;
        }
        let Ok(idx) = parts[0].parse::<usize>() else {
            continue;
        };
        let has_image_mime = lower.contains("image/jpeg")
            || lower.contains("image/jpg")
            || lower.contains("image/png")
            || lower.contains("image/webp");
        let has_image_ext = IMAGE_EXTS.iter().any(|e| lower.contains(&format!(".{e}")));
        if has_image_mime || has_image_ext {
            if lower.contains("cover") || lower.contains("poster") || lower.contains("folder") {
                return Some(idx);
            }
            if fallback.is_none() {
                fallback = Some(idx);
            }
        }
    }
    fallback
}

fn transcode_image_to_jpg(src: &Path, out_jpg: &Path) -> bool {
    let filter = format!("scale={THUMB_WIDTH}:-2:force_original_aspect_ratio=decrease");
    tool_cmd("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-i",
            &src.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-q:v",
            "3",
            &out_jpg.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success() && is_non_empty_file(out_jpg))
        .unwrap_or(false)
}

fn extract_stream_as_jpg(path: &Path, stream_index: usize, out_jpg: &Path) -> bool {
    let map_arg = format!("0:{stream_index}");
    let filter = format!("scale={THUMB_WIDTH}:-2:force_original_aspect_ratio=decrease");
    tool_cmd("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-i",
            &path.to_string_lossy(),
            "-map",
            &map_arg,
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-q:v",
            "3",
            &out_jpg.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success() && is_non_empty_file(out_jpg))
        .unwrap_or(false)
}

fn dump_attachment_stream(path: &Path, stream_index: usize, out_file: &Path) -> bool {
    let dump_arg = format!("-dump_attachment:{stream_index}");
    let _ = tool_cmd("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            &dump_arg,
            &out_file.to_string_lossy(),
            "-i",
            &path.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    is_non_empty_file(out_file)
}

fn probe_duration_secs(path: &Path) -> Option<f64> {
    let output = tool_cmd("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            &path.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d > 0.0)
}

fn pick_seek_seconds(duration: Option<f64>) -> f64 {
    match duration {
        Some(d) if d > 60.0 => (d * 0.10).clamp(10.0, 180.0),
        Some(d) if d > 4.0 => d * 0.25,
        _ => 0.0,
    }
}

fn extract_video_keyframe(path: &Path, out_jpg: &Path) -> bool {
    let seek = pick_seek_seconds(probe_duration_secs(path));
    let seek_str = format!("{seek:.2}");
    let rich_filter = format!("thumbnail=n=60,scale={THUMB_WIDTH}:-2:force_original_aspect_ratio=decrease");

    let ok = tool_cmd("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-ss",
            &seek_str,
            "-i",
            &path.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            &rich_filter,
            "-q:v",
            "3",
            &out_jpg.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success() && is_non_empty_file(out_jpg))
        .unwrap_or(false);

    if ok {
        return true;
    }

    // Fallback: simple single frame grab at start without thumbnail filter (for very short clips).
    let simple_filter = format!("scale={THUMB_WIDTH}:-2:force_original_aspect_ratio=decrease");
    tool_cmd("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-i",
            &path.to_string_lossy(),
            "-frames:v",
            "1",
            "-vf",
            &simple_filter,
            "-q:v",
            "3",
            &out_jpg.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success() && is_non_empty_file(out_jpg))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_attached_pic_stream() {
        let csv = "0,video,0\n1,audio,0\n2,video,1\n";
        assert_eq!(parse_attached_pic_index(csv), Some(2));
        assert_eq!(parse_attached_pic_index("0,video,0\n1,audio,0\n"), None);
    }

    #[test]
    fn parses_mkv_image_attachment() {
        let csv = "3,attachment,font.ttf,application/x-truetype-font\n\
                   4,attachment,small_thumb.png,image/png\n\
                   5,attachment,cover.jpg,image/jpeg\n";
        assert_eq!(parse_image_attachment_index(csv), Some(5));
    }

    #[test]
    fn chooses_good_seek_times() {
        assert_eq!(pick_seek_seconds(None), 0.0);
        assert_eq!(pick_seek_seconds(Some(2.0)), 0.0);
        assert_eq!(pick_seek_seconds(Some(20.0)), 5.0);
        assert_eq!(pick_seek_seconds(Some(600.0)), 60.0);
        assert_eq!(pick_seek_seconds(Some(7200.0)), 180.0);
    }

    #[test]
    fn finds_sidecar_artwork() {
        let dir = std::env::temp_dir().join("spindeck_sidecar_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let movie = dir.join("MyMovie.mkv");
        let poster = dir.join("MyMovie-poster.jpg");
        let folder = dir.join("cover.png");
        fs::write(&movie, b"video").unwrap();
        fs::write(&poster, b"jpg").unwrap();
        fs::write(&folder, b"png").unwrap();

        assert_eq!(find_sidecar_image(&movie), Some(poster));
        let other = dir.join("Track01.flac");
        fs::write(&other, b"audio").unwrap();
        assert_eq!(find_sidecar_image(&other), Some(folder));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_bsdtar_and_picks_dvd_title_vob() {
        let listing = "\
dr-xr-xr-x  2 0  0        2048 May 12  2018 VIDEO_TS
-r--r--r--  1 0  0    12288000 May 12  2018 VIDEO_TS/VIDEO_TS.VOB
-r--r--r--  1 0  0    45000000 May 12  2018 VIDEO_TS/VTS_01_0.VOB
-r--r--r--  1 0  0  1073709056 May 12  2018 VIDEO_TS/VTS_01_1.VOB
";
        let entries = parse_bsdtar_listing(listing);
        assert_eq!(entries.len(), 3);
        let best = pick_best_iso_video_entry(&entries).unwrap();
        assert_eq!(best.path, "VIDEO_TS/VTS_01_1.VOB");
        assert_eq!(best.size, 1073709056);
    }

    #[test]
    fn parses_7z_slt_and_prefers_bdmv_meta_image() {
        let slt = "\
Path = BDMV/META/DL/thumb_small.jpg
Size = 12345
Folder = -

Path = BDMV/META/DL/thumb_large.jpg
Size = 98765
Folder = -

Path = BDMV/STREAM
Size = 0
Folder = +

Path = BDMV/STREAM/00001.m2ts
Size = 500000000
Folder = -
";
        let entries = parse_7z_slt_listing(slt);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            pick_best_iso_image_entry(&entries).unwrap().path,
            "BDMV/META/DL/thumb_large.jpg"
        );
        assert_eq!(
            pick_best_iso_video_entry(&entries).unwrap().path,
            "BDMV/STREAM/00001.m2ts"
        );
    }
}
