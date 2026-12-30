use crate::config::AppConfig;
use crate::disc::PlaybackTarget;
use serde::Deserialize;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::{c_char, c_int};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlInitParams {
    get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_END_FILE_REASON_EOF: c_int = 0;

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
}

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
const MPV_RENDER_PARAM_X11_DISPLAY: c_int = 8;
const MPV_RENDER_PARAM_WL_DISPLAY: c_int = 9;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;

const MPV_RENDER_UPDATE_FRAME: u64 = 1;
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
#[cfg(unix)]
const LC_NUMERIC: c_int = 1;
#[cfg(windows)]
const LC_NUMERIC: c_int = 4;

#[cfg_attr(unix, link(name = "c"))]
extern "C" {
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
}

#[link(name = "mpv")]
extern "C" {
    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_command(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int;
    fn mpv_command_async(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        args: *const *const c_char,
    ) -> c_int;
    fn mpv_set_option_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_set_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_set_property_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_get_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_get_property_string(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char;
    fn mpv_free(data: *mut c_void);
    fn mpv_wait_event(ctx: *mut MpvHandle, timeout: f64) -> *mut MpvEvent;
    fn mpv_error_string(error: c_int) -> *const c_char;

    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_report_swap(ctx: *mut MpvRenderContext);
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

#[cfg(unix)]
#[link(name = "epoxy")]
extern "C" {
    static epoxy_glGetIntegerv: Option<unsafe extern "C" fn(u32, *mut c_int)>;
    static epoxy_eglGetCurrentContext: Option<unsafe extern "C" fn() -> *mut c_void>;
    static epoxy_eglGetProcAddress: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>;
    static epoxy_glXGetProcAddress: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>;
}

#[cfg(windows)]
#[link(name = "opengl32")]
extern "system" {
    fn wglGetProcAddress(name: *const c_char) -> *mut c_void;
    fn glGetIntegerv(pname: u32, data: *mut c_int);
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
}

static FRAME_DIRTY: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return ptr::null_mut();
    }
    if let Some(egl_cur) = epoxy_eglGetCurrentContext {
        if !egl_cur().is_null() {
            if let Some(egl_proc) = epoxy_eglGetProcAddress {
                let p = egl_proc(name);
                if !p.is_null() {
                    return p;
                }
            }
        }
    }
    if let Some(glx_proc) = epoxy_glXGetProcAddress {
        let p = glx_proc(name);
        if !p.is_null() {
            return p;
        }
    }
    if let Some(egl_proc) = epoxy_eglGetProcAddress {
        return egl_proc(name);
    }
    ptr::null_mut()
}

#[cfg(windows)]
unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return ptr::null_mut();
    }
    let p = wglGetProcAddress(name);
    if !p.is_null() && p as isize != 1 && p as isize != 2 && p as isize != 3 && p as isize != -1 {
        return p;
    }
    let gl32 = GetModuleHandleA(b"opengl32.dll\0".as_ptr() as *const c_char);
    if !gl32.is_null() {
        return GetProcAddress(gl32, name);
    }
    ptr::null_mut()
}

unsafe extern "C" fn render_update_cb(_ctx: *mut c_void) {
    FRAME_DIRTY.store(true, Ordering::Release);
}

pub fn take_frame_dirty() -> bool {
    FRAME_DIRTY.swap(false, Ordering::AcqRel)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscNavAction {
    Up,
    Down,
    Left,
    Right,
    Select,
    Menu,
    TitleMenu,
    Popup,
    AudioMenu,
    SubMenu,
    AngleMenu,
    UpMenu,
    Prev,
    Red,
    Green,
    Yellow,
    Blue,
}

impl DiscNavAction {
    pub fn as_mpv_arg(self) -> &'static str {
        match self {
            DiscNavAction::Up => "up",
            DiscNavAction::Down => "down",
            DiscNavAction::Left => "left",
            DiscNavAction::Right => "right",
            DiscNavAction::Select => "select",
            DiscNavAction::Menu => "menu",
            DiscNavAction::TitleMenu => "title-menu",
            DiscNavAction::Popup => "popup",
            DiscNavAction::AudioMenu => "audio-menu",
            DiscNavAction::SubMenu => "sub-menu",
            DiscNavAction::AngleMenu => "angle-menu",
            DiscNavAction::UpMenu => "up-menu",
            DiscNavAction::Prev => "prev",
            DiscNavAction::Red => "red",
            DiscNavAction::Green => "green",
            DiscNavAction::Yellow => "yellow",
            DiscNavAction::Blue => "blue",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrackInfo {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub selected: bool,
}

impl TrackInfo {
    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if let Some(ref title) = self.title {
            if !title.trim().is_empty() {
                parts.push(title.trim().to_string());
            }
        }
        if let Some(ref lang) = self.lang {
            if !lang.trim().is_empty() {
                parts.push(lang.trim().to_ascii_uppercase());
            }
        }
        if let Some(ref codec) = self.codec {
            if !codec.trim().is_empty() {
                parts.push(codec.trim().to_ascii_uppercase());
            }
        }
        if parts.is_empty() {
            format!("Track {}", self.id)
        } else {
            format!("{} · {}", self.id, parts.join(" · "))
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChapterInfo {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub time: f64,
}

#[derive(Debug, Clone, Default)]
pub struct PlayerSnapshot {
    pub media_title: String,
    pub paused: bool,
    pub idle: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: f64,
    pub muted: bool,
    pub disc_menu_active: bool,
    pub chapter: i64,
    pub chapters: i64,
    pub track_count: i64,
    pub chapter_list: Vec<ChapterInfo>,
    pub audio_tracks: Vec<TrackInfo>,
    pub sub_tracks: Vec<TrackInfo>,
    pub video_width: i64,
    pub video_height: i64,
    pub video_codec: String,
    pub video_fps: f64,
    pub video_gamma: String,
    pub audio_codec: String,
    pub audio_codec_desc: String,
    pub audio_channels: i64,
    pub audio_sample_rate: i64,
    pub audio_bitrate: f64,
    pub ended: bool,
}

impl PlayerSnapshot {
    pub fn video_stats_line(&self) -> String {
        let mut parts = Vec::new();
        if self.video_width > 0 && self.video_height > 0 {
            let tier = resolution_tier(self.video_width, self.video_height);
            if tier.is_empty() {
                parts.push(format!("{}×{}", self.video_width, self.video_height));
            } else {
                parts.push(format!("{}×{} ({tier})", self.video_width, self.video_height));
            }
        }
        if self.video_fps > 1.0 {
            parts.push(format!("{:.2} fps", self.video_fps));
        }
        if !self.video_codec.is_empty() {
            parts.push(format_video_codec(&self.video_codec));
        }
        match self.video_gamma.to_ascii_lowercase().as_str() {
            "pq" | "smpte2084" => parts.push("HDR10".to_string()),
            "hlg" | "arib-std-b67" => parts.push("HLG".to_string()),
            _ => {}
        }
        let a_badge = format_audio_badge(&self.audio_codec, &self.audio_codec_desc);
        if !a_badge.is_empty() {
            let ch = format_channels(self.audio_channels);
            if !ch.is_empty() {
                parts.push(format!("{a_badge} {ch}"));
            } else {
                parts.push(a_badge);
            }
        }
        parts.join(" · ")
    }

    pub fn audio_stats_line(&self) -> String {
        let mut parts = Vec::new();
        let a_badge = format_audio_badge(&self.audio_codec, &self.audio_codec_desc);
        if !a_badge.is_empty() {
            parts.push(a_badge);
        }
        if self.audio_bitrate > 1000.0 {
            parts.push(format!("{:.0} kbps", self.audio_bitrate / 1000.0));
        }
        if self.audio_sample_rate > 0 {
            parts.push(format!("{:.1} kHz", self.audio_sample_rate as f64 / 1000.0));
        }
        let ch = format_channels(self.audio_channels);
        if !ch.is_empty() {
            parts.push(ch.to_string());
        }
        parts.join(" · ")
    }
}

pub fn resolution_tier(width: i64, height: i64) -> &'static str {
    if width <= 0 || height <= 0 {
        return "";
    }
    let aspect = width as f64 / height as f64;
    let is_ultrawide = aspect >= 2.15;

    if width >= 7600 || height >= 4200 {
        if is_ultrawide { "8K UW" } else { "8K" }
    } else if width >= 5000 || height >= 2800 {
        if is_ultrawide { "5K UW" } else { "5K" }
    } else if width >= 3800 || height >= 2100 {
        if is_ultrawide { "4K UW" } else { "4K" }
    } else if height >= 1400 || (width >= 2500 && !is_ultrawide) {
        if is_ultrawide { "UWQHD" } else { "QHD" }
    } else if width >= 2500 && is_ultrawide {
        "UWFHD"
    } else if width >= 1900 || height >= 1040 {
        if is_ultrawide { "UWFHD" } else { "FHD" }
    } else if width >= 1260 || height >= 700 {
        "HD"
    } else if height >= 470 || width >= 640 {
        "SD"
    } else {
        ""
    }
}

pub fn format_video_codec(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("hevc") || lower.contains("h265") {
        "HEVC".to_string()
    } else if lower.contains("h264") || lower.contains("avc") {
        "H.264".to_string()
    } else if lower.contains("av1") {
        "AV1".to_string()
    } else if lower.contains("mpeg2") {
        "MPEG-2".to_string()
    } else if lower.contains("mpeg1") {
        "MPEG-1".to_string()
    } else if lower.contains("vc1") {
        "VC-1".to_string()
    } else if lower.contains("vp9") {
        "VP9".to_string()
    } else if lower.contains("vp8") {
        "VP8".to_string()
    } else if lower.contains("mpeg4") {
        "MPEG-4".to_string()
    } else {
        raw.trim().to_ascii_uppercase()
    }
}

pub fn format_audio_badge(codec_name: &str, codec_desc: &str) -> String {
    let name = codec_name.trim().to_ascii_lowercase();
    let desc = codec_desc.trim().to_ascii_lowercase();
    let combined = format!("{name} {desc}");

    if name.is_empty() && desc.is_empty() {
        return String::new();
    }
    if combined.contains("truehd") {
        if combined.contains("atmos") {
            "Dolby TrueHD Atmos".to_string()
        } else {
            "Dolby TrueHD".to_string()
        }
    } else if combined.contains("eac3") || combined.contains("e-ac-3") || combined.contains("dolby digital plus") {
        if combined.contains("atmos") {
            "Dolby Digital+ Atmos".to_string()
        } else {
            "Dolby Digital+".to_string()
        }
    } else if combined.contains("ac3") || combined.contains("dolby digital") {
        "Dolby Digital (AC3)".to_string()
    } else if combined.contains("dts-hd ma") || combined.contains("dts-hd master") {
        "DTS-HD MA".to_string()
    } else if combined.contains("dts-hd hra") || combined.contains("dts-hd high") {
        "DTS-HD HRA".to_string()
    } else if combined.contains("dts:x") || combined.contains("dtsx") {
        "DTS:X".to_string()
    } else if combined.contains("dts") || combined.contains("dca") {
        "DTS".to_string()
    } else if combined.contains("pcm") {
        "LPCM".to_string()
    } else if combined.contains("flac") {
        "FLAC".to_string()
    } else if combined.contains("alac") {
        "ALAC".to_string()
    } else if combined.contains("opus") {
        "Opus".to_string()
    } else if combined.contains("vorbis") {
        "Vorbis".to_string()
    } else if combined.contains("aac") {
        "AAC".to_string()
    } else if combined.contains("mp3") {
        "MP3".to_string()
    } else {
        codec_name.trim().to_ascii_uppercase()
    }
}

pub fn format_channels(count: i64) -> &'static str {
    match count {
        1 => "Mono",
        2 => "Stereo",
        3 => "2.1",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => "",
    }
}

pub struct MpvPlayer {
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    native_wid: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum NativeDisplay {
    Wayland(*mut c_void),
    X11(*mut c_void),
}

impl MpvPlayer {
    pub fn new(config: &AppConfig) -> Result<Self, String> {
        Self::new_internal(config, None)
    }

    #[cfg(windows)]
    pub fn new_with_wid(config: &AppConfig, wid: i64) -> Result<Self, String> {
        Self::new_internal(config, Some(wid))
    }

    fn new_internal(config: &AppConfig, wid: Option<i64>) -> Result<Self, String> {
        unsafe {
            let c_locale = CString::new("C").unwrap();
            setlocale(LC_NUMERIC, c_locale.as_ptr());
            #[cfg(windows)]
            {
                // Ensure UCRT's setlocale is also set to "C" in case Rust links MSVCRT
                // (x86_64-pc-windows-gnu) while MSYS2 UCRT64 libmpv-2.dll links ucrtbase.dll.
                type SetLocaleFn = unsafe extern "C" fn(c_int, *const c_char) -> *mut c_char;
                for dll_name in [b"ucrtbase.dll\0".as_slice(), b"msvcrt.dll\0".as_slice()] {
                    let hmod = GetModuleHandleA(dll_name.as_ptr() as *const c_char);
                    if !hmod.is_null() {
                        let proc = GetProcAddress(hmod, b"setlocale\0".as_ptr() as *const c_char);
                        if !proc.is_null() {
                            let f: SetLocaleFn = std::mem::transmute(proc);
                            f(LC_NUMERIC, c_locale.as_ptr());
                        }
                    }
                }
            }

            let handle = mpv_create();
            if handle.is_null() {
                return Err("mpv_create() returned null".to_string());
            }

            let player = Self {
                handle,
                render_ctx: ptr::null_mut(),
                native_wid: wid.is_some(),
            };

            if let Some(hwnd) = wid {
                // Native Windows D3D11 --wid embedding: bypasses Mesa OpenGL-on-D3D12
                // and GtkGLArea->Vulkan FBO readback for zero-copy d3d11va presentation.
                player.set_option_str("wid", &hwnd.to_string());
                player.set_option_str("vo", "gpu");
                player.set_option_str("gpu-api", "d3d11");
                player.set_option_str("d3d11-flip", "yes");
                player.set_option_str("keepaspect", "yes");
                player.set_option_str("input-cursor", "no");
                player.set_option_str("cursor-autohide", "no");
            } else {
                player.set_option_str("vo", "libmpv");
                player.set_option_str("video-timing-offset", "0");
                #[cfg(windows)]
                {
                    player.set_option_str("profile", "fast");
                    player.set_option_str("vd-lavc-threads", "0");
                }
            }
            player.set_option_str("keep-open", "yes");
            player.set_option_str("idle", "yes");
            player.set_option_str("terminal", "no");
            player.set_option_str("msg-level", "all=warn");
            player.set_option_str("osc", "no");
            player.set_option_str("osd-level", "1");
            player.set_option_str("osd-font-size", "34");
            player.set_option_str("input-default-bindings", "no");
            player.set_option_str("input-vo-keyboard", "no");
            player.set_option_str("cdda-cdtext", "yes");
            player.set_option_str("bluray-uo-restriction", "disabled");
            player.set_option_str("sub-auto", "fuzzy");
            player.set_option_str("audio-display", "no");
            player.set_option_str("framedrop", "vo");
            player.set_option_str("video-sync", "audio");
            player.set_option_str("cache", "yes");
            player.set_option_str("demuxer-max-bytes", "150MiB");
            player.set_option_str("hwdec-codecs", "all");
            player.apply_config(config);

            let err = mpv_initialize(handle);
            if err < 0 {
                let msg = CStr::from_ptr(mpv_error_string(err))
                    .to_string_lossy()
                    .to_string();
                mpv_terminate_destroy(handle);
                return Err(format!("mpv_initialize failed: {msg}"));
            }

            Ok(player)
        }
    }

    pub fn apply_config(&self, config: &AppConfig) {
        #[cfg(windows)]
        let hwdec = match config.hwdec.as_str() {
            "auto-safe" => {
                if self.native_wid {
                    "d3d11va,d3d11va-copy"
                } else {
                    "d3d11va-copy"
                }
            }
            "auto-copy" => "d3d11va-copy",
            other => other,
        };
        #[cfg(not(windows))]
        let hwdec = config.hwdec.as_str();
        self.set_property_str("hwdec", hwdec);
        self.set_property_str("dvd-region", &config.dvd_region);
        self.set_property_str("bluray-region", &config.bluray_region);
        self.set_property_str(
            "disc-menu",
            if config.boot_to_menu { "yes" } else { "no" },
        );
        self.set_volume(config.volume);
    }

    pub fn is_native_wid(&self) -> bool {
        self.native_wid
    }

    pub fn has_render_context(&self) -> bool {
        self.native_wid || !self.render_ctx.is_null()
    }

    pub fn init_render_context(&mut self, native_display: Option<NativeDisplay>) -> Result<(), String> {
        if self.native_wid || !self.render_ctx.is_null() {
            return Ok(());
        }
        unsafe {
            let api_type = CString::new("opengl").unwrap();
            let mut gl_init = MpvOpenGlInitParams {
                get_proc_address: Some(get_proc_address),
                get_proc_address_ctx: ptr::null_mut(),
            };
            let mut params = vec![
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: (&mut gl_init as *mut MpvOpenGlInitParams).cast(),
                },
            ];
            // Provide the native Wayland/X11 display pointer so libmpv can enable
            // zero-copy VA-API EGL interop instead of falling back to vaapi-copy/SW.
            match native_display {
                Some(NativeDisplay::Wayland(ptr)) if !ptr.is_null() => {
                    params.push(MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_WL_DISPLAY,
                        data: ptr,
                    });
                }
                Some(NativeDisplay::X11(ptr)) if !ptr.is_null() => {
                    params.push(MpvRenderParam {
                        param_type: MPV_RENDER_PARAM_X11_DISPLAY,
                        data: ptr,
                    });
                }
                _ => {}
            }
            params.push(MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            });
            let mut ctx: *mut MpvRenderContext = ptr::null_mut();
            let err = mpv_render_context_create(&mut ctx, self.handle, params.as_mut_ptr());
            if err < 0 {
                let msg = CStr::from_ptr(mpv_error_string(err))
                    .to_string_lossy()
                    .to_string();
                return Err(format!("mpv_render_context_create failed: {msg}"));
            }
            mpv_render_context_set_update_callback(ctx, Some(render_update_cb), ptr::null_mut());
            self.render_ctx = ctx;
        }
        Ok(())
    }

    pub fn render_gl(&self, width: i32, height: i32) {
        if self.render_ctx.is_null() || width <= 0 || height <= 0 {
            return;
        }
        unsafe {
            let has_new_frame =
                (mpv_render_context_update(self.render_ctx) & MPV_RENDER_UPDATE_FRAME) != 0;
            let mut fbo_id: c_int = 0;
            #[cfg(unix)]
            if let Some(get_int) = epoxy_glGetIntegerv {
                get_int(GL_FRAMEBUFFER_BINDING, &mut fbo_id);
            }
            #[cfg(windows)]
            glGetIntegerv(GL_FRAMEBUFFER_BINDING, &mut fbo_id);
            let mut fbo = MpvOpenGlFbo {
                fbo: fbo_id,
                w: width,
                h: height,
                internal_format: 0,
            };
            let mut flip_y: c_int = 1;
            // Never sleep/block GTK4's UI main thread waiting for target PTS; GTK's
            // frame clock already paces presentation to display vsync.
            let mut block_for_target_time: c_int = 0;
            let mut params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: (&mut fbo as *mut MpvOpenGlFbo).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_FLIP_Y,
                    data: (&mut flip_y as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                    data: (&mut block_for_target_time as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];
            let err = mpv_render_context_render(self.render_ctx, params.as_mut_ptr());
            if err < 0 {
                let msg = CStr::from_ptr(mpv_error_string(err))
                    .to_string_lossy()
                    .to_string();
                eprintln!("SpinDeck mpv_render_context_render error: {msg}");
            } else if has_new_frame {
                // Only report a swap when mpv actually produced a new video frame,
                // so OSD/resize repaints don't distort mpv's frame timing estimate.
                mpv_render_context_report_swap(self.render_ctx);
            }
        }
    }

    #[cfg(not(windows))]
    pub fn debug_video_stats(&self) -> String {
        let hwdec = self.get_property_string("hwdec-current").unwrap_or_default();
        let drops = self.get_property_i64("frame-drop-count").unwrap_or(0);
        let mistimed = self.get_property_i64("mistimed-frame-count").unwrap_or(0);
        let delayed = self.get_property_i64("vo-delayed-frame-count").unwrap_or(0);
        let fps = self.get_property_double("estimated-vf-fps").unwrap_or(0.0);
        let disp_fps = self.get_property_double("display-fps").unwrap_or(0.0);
        format!(
            "hwdec={hwdec} vf_fps={fps:.2} disp_fps={disp_fps:.2} drops={drops} mistimed={mistimed} delayed={delayed}"
        )
    }

    pub fn destroy_render_context(&mut self) {
        if !self.render_ctx.is_null() {
            unsafe {
                mpv_render_context_set_update_callback(self.render_ctx, None, ptr::null_mut());
                mpv_render_context_free(self.render_ctx);
            }
            self.render_ctx = ptr::null_mut();
        }
    }

    pub fn set_option_str(&self, name: &str, value: &str) {
        if let (Ok(c_name), Ok(c_val)) = (CString::new(name), CString::new(value)) {
            unsafe {
                let _ = mpv_set_option_string(self.handle, c_name.as_ptr(), c_val.as_ptr());
            }
        }
    }

    pub fn set_property_str(&self, name: &str, value: &str) {
        if let (Ok(c_name), Ok(c_val)) = (CString::new(name), CString::new(value)) {
            unsafe {
                let _ = mpv_set_property_string(self.handle, c_name.as_ptr(), c_val.as_ptr());
            }
        }
    }

    fn set_property_flag(&self, name: &str, val: bool) {
        if let Ok(c_name) = CString::new(name) {
            let mut flag: c_int = if val { 1 } else { 0 };
            unsafe {
                let _ = mpv_set_property(
                    self.handle,
                    c_name.as_ptr(),
                    MPV_FORMAT_FLAG,
                    (&mut flag as *mut c_int).cast(),
                );
            }
        }
    }

    fn set_property_double(&self, name: &str, val: f64) {
        if let Ok(c_name) = CString::new(name) {
            let mut d = val;
            unsafe {
                let _ = mpv_set_property(
                    self.handle,
                    c_name.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    (&mut d as *mut f64).cast(),
                );
            }
        }
    }

    fn get_property_flag(&self, name: &str) -> Option<bool> {
        let c_name = CString::new(name).ok()?;
        let mut flag: c_int = 0;
        let rc = unsafe {
            mpv_get_property(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast(),
            )
        };
        if rc >= 0 {
            Some(flag != 0)
        } else {
            None
        }
    }

    fn get_property_i64(&self, name: &str) -> Option<i64> {
        let c_name = CString::new(name).ok()?;
        let mut val: i64 = 0;
        let rc = unsafe {
            mpv_get_property(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut val as *mut i64).cast(),
            )
        };
        if rc >= 0 {
            Some(val)
        } else {
            None
        }
    }

    fn get_property_double(&self, name: &str) -> Option<f64> {
        let c_name = CString::new(name).ok()?;
        let mut val: f64 = 0.0;
        let rc = unsafe {
            mpv_get_property(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut f64).cast(),
            )
        };
        if rc >= 0 && val.is_finite() {
            Some(val)
        } else {
            None
        }
    }

    fn get_property_string(&self, name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        let ptr = unsafe { mpv_get_property_string(self.handle, c_name.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        let out = unsafe { CStr::from_ptr(ptr).to_string_lossy().to_string() };
        unsafe { mpv_free(ptr.cast()) };
        Some(out)
    }

    fn command(&self, args: &[&str]) {
        let c_args: Vec<CString> = match args.iter().map(|s| CString::new(*s)).collect() {
            Ok(v) => v,
            Err(_) => return,
        };
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        unsafe {
            let _ = mpv_command(self.handle, ptrs.as_ptr());
        }
    }

    fn command_async(&self, args: &[&str]) {
        let c_args: Vec<CString> = match args.iter().map(|s| CString::new(*s)).collect() {
            Ok(v) => v,
            Err(_) => return,
        };
        let mut ptrs: Vec<*const c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        unsafe {
            let _ = mpv_command_async(self.handle, 0, ptrs.as_ptr());
        }
    }

    pub fn load_target(&self, target: &PlaybackTarget, config: &AppConfig) {
        // Reset disc device properties cleanly before switching sources
        self.set_property_str("dvd-device", "");
        self.set_property_str("bluray-device", "");
        self.set_property_str("dvda-device", "");
        self.set_property_str("cdda-device", "");
        self.set_property_str("dvd-region", &config.dvd_region);
        self.set_property_str("bluray-region", &config.bluray_region);
        if !config.preferred_audio_lang.trim().is_empty() {
            self.set_property_str("alang", config.preferred_audio_lang.trim());
        }
        if !config.preferred_sub_lang.trim().is_empty() {
            self.set_property_str("slang", config.preferred_sub_lang.trim());
        }
        self.set_property_double("sub-scale", config.sub_scale.clamp(0.5, 2.5));
        self.set_property_str(
            "disc-menu",
            if target.use_disc_menu { "yes" } else { "no" },
        );

        if let Some((opt, ref val)) = target.device_option {
            self.set_property_str(opt, val);
        }

        // Disable video output for pure audio CDs, local audio files, and audio-only playlists
        if target.is_audio_only {
            self.set_property_str("vid", "no");
        } else {
            self.set_property_str("vid", "auto");
        }

        // Apply saved resume position for non-menu video targets
        if !target.is_audio_only && !target.use_disc_menu {
            if let Some(pos) = config.resume_for(&target.url) {
                self.set_property_double("start", pos);
            } else {
                self.set_property_str("start", "none");
            }
        } else {
            self.set_property_str("start", "none");
        }

        self.set_property_str("loop-file", "no");
        self.set_property_flag("pause", false);
        self.command(&["loadfile", &target.url, "replace"]);
    }

    pub fn set_paused(&self, paused: bool) {
        self.set_property_flag("pause", paused);
    }

    pub fn stop(&self) {
        self.command(&["stop"]);
    }

    pub fn toggle_pause(&self) {
        self.command(&["cycle", "pause"]);
    }

    pub fn seek_relative(&self, secs: f64) {
        let s = format!("{secs:.2}");
        self.command_async(&["seek", &s, "relative"]);
    }

    pub fn seek_absolute(&self, secs: f64) {
        let s = format!("{secs:.2}");
        self.command_async(&["seek", &s, "absolute", "exact"]);
    }

    pub fn set_volume(&self, volume: f64) {
        self.set_property_double("volume", volume.clamp(0.0, 150.0));
    }

    pub fn toggle_mute(&self) {
        self.command(&["cycle", "mute"]);
    }

    pub fn next_chapter(&self) {
        self.command(&["add", "chapter", "1"]);
    }

    pub fn prev_chapter(&self) {
        self.command(&["add", "chapter", "-1"]);
    }

    pub fn set_chapter(&self, index: i64) {
        self.set_property_str("chapter", &index.max(0).to_string());
    }

    pub fn cycle_audio(&self) {
        self.command(&["cycle", "audio"]);
    }

    pub fn cycle_sub(&self) {
        self.command(&["cycle", "sub"]);
    }

    pub fn set_audio_track(&self, id: i64) {
        self.set_property_str("aid", &id.to_string());
    }

    pub fn set_sub_track(&self, id: Option<i64>) {
        match id {
            Some(i) => self.set_property_str("sid", &i.to_string()),
            None => self.set_property_str("sid", "no"),
        }
    }

    pub fn discnav(&self, action: DiscNavAction) {
        self.command_async(&["discnav", action.as_mpv_arg()]);
    }

    pub fn discnav_mouse(&self, click: bool, norm_x: f64, norm_y: f64) {
        let action = if click { "mouse-click" } else { "mouse-move" };
        let sx = format!("{:.5}", norm_x.clamp(0.0, 1.0));
        let sy = format!("{:.5}", norm_y.clamp(0.0, 1.0));
        self.command_async(&["discnav", action, &sx, &sy]);
    }

    pub fn poll_snapshot(&self) -> PlayerSnapshot {
        self.poll_snapshot_opts(true)
    }

    /// Lightweight poll that skips expensive JSON serialization/parsing of `track-list`
    /// and `chapter-list` unless `fetch_lists` is true.
    pub fn poll_snapshot_opts(&self, fetch_lists: bool) -> PlayerSnapshot {
        let mut ended = false;
        unsafe {
            loop {
                let ev = mpv_wait_event(self.handle, 0.0);
                if ev.is_null() {
                    break;
                }
                let id = (*ev).event_id;
                if id == MPV_EVENT_NONE || id == MPV_EVENT_SHUTDOWN {
                    break;
                }
                if id == MPV_EVENT_END_FILE && !(*ev).data.is_null() {
                    let end_ev = &*((*ev).data as *const MpvEventEndFile);
                    if end_ev.reason == MPV_END_FILE_REASON_EOF {
                        ended = true;
                    }
                }
            }
        }

        let (audio_tracks, sub_tracks, chapter_list) = if fetch_lists {
            let track_json = self.get_property_string("track-list").unwrap_or_default();
            let (a, s) = parse_track_list(&track_json);
            let chapter_json = self.get_property_string("chapter-list").unwrap_or_default();
            let c = parse_chapter_list(&chapter_json);
            (a, s, c)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };

        let eof = self.get_property_flag("eof-reached").unwrap_or(false);

        PlayerSnapshot {
            media_title: self.get_property_string("media-title").unwrap_or_default(),
            paused: self.get_property_flag("pause").unwrap_or(false),
            idle: self.get_property_flag("idle-active").unwrap_or(true),
            position: self.get_property_double("time-pos").unwrap_or(0.0),
            duration: self.get_property_double("duration").unwrap_or(0.0),
            volume: self.get_property_double("volume").unwrap_or(85.0),
            muted: self.get_property_flag("mute").unwrap_or(false),
            disc_menu_active: self.get_property_flag("disc-menu-active").unwrap_or(false),
            chapter: self.get_property_i64("chapter").unwrap_or(0),
            chapters: self.get_property_i64("chapters").unwrap_or(0),
            track_count: self.get_property_i64("track-list/count").unwrap_or(0),
            chapter_list,
            audio_tracks,
            sub_tracks,
            video_width: self.get_property_i64("video-params/dw").unwrap_or(0),
            video_height: self.get_property_i64("video-params/dh").unwrap_or(0),
            video_codec: self.get_property_string("video-codec").unwrap_or_default(),
            video_fps: self.get_property_double("container-fps").unwrap_or(0.0),
            video_gamma: self
                .get_property_string("video-params/gamma")
                .unwrap_or_default(),
            audio_codec: self
                .get_property_string("audio-codec-name")
                .unwrap_or_default(),
            audio_codec_desc: self.get_property_string("audio-codec").unwrap_or_default(),
            audio_channels: self
                .get_property_i64("audio-params/channel-count")
                .unwrap_or(0),
            audio_sample_rate: self
                .get_property_i64("audio-params/samplerate")
                .unwrap_or(0),
            audio_bitrate: self.get_property_double("audio-bitrate").unwrap_or(0.0),
            ended: ended || eof,
        }
    }

    pub fn fetch_lists(&self) -> (Vec<TrackInfo>, Vec<TrackInfo>, Vec<ChapterInfo>) {
        let track_json = self.get_property_string("track-list").unwrap_or_default();
        let (audio, sub) = parse_track_list(&track_json);
        let chapter_json = self.get_property_string("chapter-list").unwrap_or_default();
        let chapters = parse_chapter_list(&chapter_json);
        (audio, sub, chapters)
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.destroy_render_context();
        if !self.handle.is_null() {
            unsafe {
                mpv_terminate_destroy(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

pub fn parse_track_list(json: &str) -> (Vec<TrackInfo>, Vec<TrackInfo>) {
    let all: Vec<TrackInfo> = serde_json::from_str(json).unwrap_or_default();
    let audio = all.iter().filter(|t| t.kind == "audio").cloned().collect();
    let sub = all.iter().filter(|t| t.kind == "sub").cloned().collect();
    (audio, sub)
}

pub fn parse_chapter_list(json: &str) -> Vec<ChapterInfo> {
    serde_json::from_str(json).unwrap_or_default()
}

/// Maps widget cursor coordinates (wx, wy) in a (ww x wh) viewport into normalized 0..1
/// coordinates on the letterboxed/pillarboxed video rectangle for mpv's `discnav mouse-*`.
pub fn map_widget_to_video_norm(
    wx: f64,
    wy: f64,
    ww: f64,
    wh: f64,
    video_w: f64,
    video_h: f64,
) -> Option<(f64, f64)> {
    if ww <= 0.0 || wh <= 0.0 {
        return None;
    }
    if video_w <= 0.0 || video_h <= 0.0 {
        return Some(((wx / ww).clamp(0.0, 1.0), (wy / wh).clamp(0.0, 1.0)));
    }
    let widget_aspect = ww / wh;
    let video_aspect = video_w / video_h;

    let (draw_w, draw_h, off_x, off_y) = if video_aspect > widget_aspect {
        // Letterboxed (black bars top/bottom)
        let dw = ww;
        let dh = ww / video_aspect;
        (dw, dh, 0.0, (wh - dh) * 0.5)
    } else {
        // Pillarboxed (black bars left/right)
        let dh = wh;
        let dw = wh * video_aspect;
        (dw, dh, (ww - dw) * 0.5, 0.0)
    };

    if wx < off_x || wx > off_x + draw_w || wy < off_y || wy > off_y + draw_h {
        return None;
    }
    Some((
        ((wx - off_x) / draw_w).clamp(0.0, 1.0),
        ((wy - off_y) / draw_h).clamp(0.0, 1.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_resolution_tiers() {
        assert_eq!(resolution_tier(7680, 4320), "8K");
        assert_eq!(resolution_tier(5120, 2880), "5K");
        assert_eq!(resolution_tier(3840, 2160), "4K");
        assert_eq!(resolution_tier(5120, 2160), "5K UW");
        assert_eq!(resolution_tier(3440, 1440), "UWQHD");
        assert_eq!(resolution_tier(2560, 1440), "QHD");
        assert_eq!(resolution_tier(2560, 1080), "UWFHD");
        assert_eq!(resolution_tier(1920, 1080), "FHD");
        assert_eq!(resolution_tier(1920, 800), "UWFHD");
        assert_eq!(resolution_tier(1280, 720), "HD");
        assert_eq!(resolution_tier(720, 480), "SD");
    }

    #[test]
    fn formats_codec_and_proprietary_audio_badges() {
        assert_eq!(format_video_codec("hevc"), "HEVC");
        assert_eq!(format_video_codec("h264"), "H.264");
        assert_eq!(format_video_codec("mpeg2video"), "MPEG-2");
        assert_eq!(format_audio_badge("truehd", "Dolby TrueHD Atmos"), "Dolby TrueHD Atmos");
        assert_eq!(format_audio_badge("eac3", "ATSC A/52B"), "Dolby Digital+");
        assert_eq!(format_audio_badge("ac3", ""), "Dolby Digital (AC3)");
        assert_eq!(format_audio_badge("dts", "DTS-HD MA"), "DTS-HD MA");
        assert_eq!(format_audio_badge("dts", "DTS"), "DTS");
        assert_eq!(format_audio_badge("flac", ""), "FLAC");
        assert_eq!(format_channels(6), "5.1");
        assert_eq!(format_channels(8), "7.1");
    }

    #[test]
    fn letterbox_mouse_mapping() {
        // 16:9 widget (1600x900) with 4:3 DVD menu (720x540) -> pillarboxed
        // draw_h=900, draw_w=1200, off_x=200
        assert!(map_widget_to_video_norm(100.0, 450.0, 1600.0, 900.0, 720.0, 540.0).is_none());
        let center = map_widget_to_video_norm(800.0, 450.0, 1600.0, 900.0, 720.0, 540.0).unwrap();
        assert!((center.0 - 0.5).abs() < 1e-6);
        assert!((center.1 - 0.5).abs() < 1e-6);
        let left_edge =
            map_widget_to_video_norm(200.0, 0.0, 1600.0, 900.0, 720.0, 540.0).unwrap();
        assert!((left_edge.0 - 0.0).abs() < 1e-6);
        assert!((left_edge.1 - 0.0).abs() < 1e-6);
    }

    #[test]
    fn parse_tracks_json() {
        let raw = r#"[
            {"id":1,"type":"video","codec":"mpeg2video","selected":true},
            {"id":1,"type":"audio","lang":"eng","codec":"ac3","selected":true},
            {"id":2,"type":"audio","title":"Commentary","lang":"eng","codec":"ac3","selected":false},
            {"id":1,"type":"sub","lang":"eng","codec":"dvd_subtitle","selected":false}
        ]"#;
        let (a, s) = parse_track_list(raw);
        assert_eq!(a.len(), 2);
        assert_eq!(s.len(), 1);
        assert!(a[1].display_label().contains("Commentary"));
    }
}
