pub mod disc_art;
pub mod file_browser;
pub mod osk;

use crate::config::{AppConfig, RecentItem, RecentKind};
use crate::disc::{
    build_disc_target, build_path_target, find_optical_devices, has_java_runtime, is_tray_open,
    probe_optical_disc, toggle_disc_tray, DiscInfo, DiscKind, PlaybackTarget,
};
use crate::gamepad::{start_gamepad_monitor, Direction as PadDir, GamepadEvent, GamepadHandle};
use crate::library::{format_time, scan_folders, scan_single_file, MediaFilter, MediaItem, MediaKind};
use crate::mpv::{map_widget_to_video_norm, DiscNavAction, MpvPlayer};
#[cfg(not(windows))]
use crate::mpv::take_frame_dirty;
use crate::thumbnails::ThumbnailManager;
use crate::ui::disc_art::{make_card_artwork, DiscVisualTheme, SpinningDisc};
use crate::ui::file_browser::{BrowserMode, FileBrowser};
use crate::ui::osk::OnScreenKeyboard;
use crate::visualizer::AudioVisualizer;
use gtk4::gdk::{Display, Key};
use gtk4::glib;
use gtk4::prelude::*;
#[cfg(not(windows))]
use gtk4::GLArea;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, ContentFit, CssProvider,
    DropDown, Entry, EventControllerKey, EventControllerMotion, FileDialog, FileFilter, FlowBox,
    GestureClick, Label, Orientation, Overlay, Picture, PolicyType, Revealer,
    EventControllerScroll, EventControllerScrollFlags,
    RevealerTransitionType, Scale, ScrolledWindow, SearchEntry, Stack, StackTransitionType,
    StringList, Switch,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STYLE_CSS: &str = include_str!("style.css");
const BRAND_LOGO_PNG: &[u8] = include_bytes!("../../assets/spindeck-darkmode.png");

#[derive(Debug, Clone)]
struct QueueEntry {
    title: String,
    subtitle: String,
    duration_secs: f64,
    target: PlaybackTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveScreen {
    Home,
    Library,
    Video,
    Audio,
    Settings,
    FileBrowser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    fn next(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            RepeatMode::Off => "↻  Off",
            RepeatMode::All => "↻  All",
            RepeatMode::One => "↻  1",
        }
    }

    fn toast(self) -> &'static str {
        match self {
            RepeatMode::Off => "Repeat: Off",
            RepeatMode::All => "Repeat: All tracks",
            RepeatMode::One => "Repeat: Single track",
        }
    }
}

fn pick_shuffle_index(len: usize, current: usize, seed: u64) -> usize {
    if len <= 1 {
        return 0;
    }
    let offset = (seed as usize % (len - 1)) + 1;
    (current + offset) % len
}

struct AppState {
    config: AppConfig,
    disc_info: DiscInfo,
    media_items: Vec<MediaItem>,
    filter: MediaFilter,
    search: String,
    screen: ActiveScreen,
    prev_screen: ActiveScreen,
    current_target: Option<PlaybackTarget>,
    pending_video_target: Option<(PlaybackTarget, AppConfig)>,
    audio_queue: Vec<QueueEntry>,
    audio_index: usize,
    audio_repeat: RepeatMode,
    audio_shuffle: bool,
    audio_eof_handled: bool,
    video_queue: Vec<QueueEntry>,
    video_index: usize,
    video_repeat: RepeatMode,
    video_shuffle: bool,
    video_eof_handled: bool,
    disc_menu_active: bool,
    video_width: i64,
    video_height: i64,
    last_osd_activity: Instant,
    osd_hide_after: Duration,
    last_pointer_pos: Option<(f64, f64)>,
    osd_pinned: bool,
    last_chapter_count: i64,
    last_track_count: i64,
    last_audio_count: usize,
    last_sub_count: usize,
    last_resume_save: Instant,
    has_java: bool,
}

impl AppState {
    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn touch_osd(&mut self) {
        self.last_osd_activity = Instant::now();
        self.osd_hide_after = Duration::from_secs(self.config.osd_timeout_secs.max(1));
    }

    fn touch_osd_for(&mut self, duration: Duration) {
        self.last_osd_activity = Instant::now();
        self.osd_hide_after = duration;
    }
}

#[derive(Clone)]
struct UiRefs {
    window: ApplicationWindow,
    stack: Stack,
    topbar: GtkBox,
    hint_bar: GtkBox,
    back_btn: Button,
    nav_home_btn: Button,
    nav_discs_btn: Button,
    nav_videos_btn: Button,
    nav_music_btn: Button,
    nav_settings_btn: Button,
    pad_icon: Label,
    clock_label: Label,
    toast_revealer: Revealer,
    osk: OnScreenKeyboard,
    file_browser: FileBrowser,
    toast_label: Label,
    // Home
    home_disc: Rc<SpinningDisc>,
    home_eyebrow: Label,
    home_title: Label,
    home_badge: Label,
    home_subtitle: Label,
    home_play_btn: Button,
    home_main_title_btn: Button,
    home_eject_btn: Button,
    home_shelf_box: GtkBox,
    home_shelf_heading: Label,
    // Library
    lib_flow: FlowBox,
    lib_heading_label: Label,
    lib_empty_label: Label,
    lib_search: SearchEntry,
    // Video stage
    #[cfg(not(windows))]
    gl_area: GLArea,
    #[cfg(windows)]
    video_viewport: GtkBox,
    #[cfg(windows)]
    osd_window: gtk4::Window,
    #[cfg(windows)]
    osd_hit_box: GtkBox,
    #[cfg(windows)]
    video_toast_revealer: Revealer,
    #[cfg(windows)]
    video_toast_label: Label,
    #[cfg(windows)]
    win_video_host: Rc<RefCell<Option<crate::win_video::WinVideoHost>>>,
    video_top_rev: Revealer,
    video_bot_rev: Revealer,
    video_title: Label,
    video_sub: Label,
    video_stats_label: Label,
    video_audio_stage: GtkBox,
    video_audio_disc: Rc<SpinningDisc>,
    video_audio_title: Label,
    video_audio_sub: Label,
    video_menu_pill: Label,
    video_seek: Scale,
    video_pos_label: Label,
    video_dur_label: Label,
    video_play_btn: Button,
    video_repeat_btn: Button,
    video_shuffle_btn: Button,
    video_vol_label: Label,
    video_mute_btn: Button,
    video_chapter_label: Label,
    remote_rev: Revealer,
    remote_bd_row: GtkBox,
    remote_java_hint: Label,
    tracks_rev: Revealer,
    tracks_root_btn: Button,
    tracks_chapters_box: GtkBox,
    tracks_audio_box: GtkBox,
    tracks_sub_box: GtkBox,
    // Audio stage
    audio_disc: Rc<SpinningDisc>,
    audio_eyebrow: Label,
    audio_title: Label,
    audio_artist: Label,
    audio_stats_label: Label,
    audio_seek: Scale,
    audio_pos_label: Label,
    audio_dur_label: Label,
    audio_play_btn: Button,
    audio_shuffle_btn: Button,
    audio_repeat_btn: Button,
    audio_mute_btn: Button,
    audio_eject_btn: Button,
    audio_vol_label: Label,
    audio_tracks_box: GtkBox,
    // Settings
    settings_folders_box: GtkBox,
    settings_status_label: Label,
    // Backend
    state: Rc<RefCell<AppState>>,
    player: Rc<RefCell<Option<MpvPlayer>>>,
    gamepad: Rc<GamepadHandle>,
    visualizer: Rc<AudioVisualizer>,
    toast_gen: Rc<Cell<u64>>,
    last_input_gamepad: Rc<Cell<bool>>,
    syncing_seek: Rc<Cell<bool>>,
    ui_scale: Rc<Cell<f64>>,
    thumbnails: Rc<ThumbnailManager>,
    thumb_slots: Rc<RefCell<HashMap<PathBuf, Vec<(Overlay, i32)>>>>,
}

const BASE_WIDTH: f64 = 1280.0;
// Slightly taller than 720 so the full vertical Home stack (topbar + hero +
// disc + shelf + hint bar) never clips under a maximized taskbar/titlebar.
const BASE_HEIGHT: f64 = 780.0;

#[inline]
fn spx(base: i32, scale: f64) -> i32 {
    ((base as f64) * scale).round() as i32
}

fn compute_ui_scale(width: i32, height: i32) -> f64 {
    if width <= 0 || height <= 0 {
        return 1.0;
    }
    let raw = (width as f64 / BASE_WIDTH).min(height as f64 / BASE_HEIGHT);
    let clamped = raw.clamp(0.75, 3.0);
    // Floor to 0.05 steps so vertical layouts never round slightly *above* available height.
    (clamped * 20.0).floor() / 20.0
}

/// Scales CSS `px` lengths proportionally to the viewport scale factor while
/// keeping `0px`, pill radii (`999px`), and crisp 1-2px borders sensible.
fn scale_css(template: &str, scale: f64) -> String {
    if (scale - 1.0).abs() < 0.001 {
        return template.to_string();
    }
    let bytes = template.as_bytes();
    let mut out = String::with_capacity(template.len() + 64);
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        let is_num_start = ch.is_ascii_digit()
            || (ch == '-'
                && i + 1 < bytes.len()
                && (bytes[i + 1] as char).is_ascii_digit()
                && (i == 0 || matches!(bytes[i - 1], b' ' | b':' | b',' | b'(' | b'\t')));
        if is_num_start {
            let start = i;
            if bytes[i] == b'-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if i + 2 <= bytes.len() && &bytes[i..i + 2] == b"px" {
                let after = if i + 2 < bytes.len() {
                    bytes[i + 2]
                } else {
                    b' '
                };
                if !after.is_ascii_alphanumeric() && after != b'_' && after != b'-' {
                    let num_str = &template[start..i];
                    if let Ok(val) = num_str.parse::<f64>() {
                        let abs_v = val.abs();
                        if abs_v == 0.0 || abs_v >= 900.0 {
                            out.push_str(num_str);
                        } else if abs_v <= 2.0 && scale < 1.8 {
                            out.push_str(num_str);
                        } else {
                            let scaled = (val * scale).round() as i32;
                            out.push_str(&scaled.to_string());
                        }
                        out.push_str("px");
                        i += 2;
                        continue;
                    }
                }
            }
            out.push_str(&template[start..i]);
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct SnapshotRequest {
    pub page: String,
    pub out_path: PathBuf,
}

pub fn build_app(
    app: &Application,
    initial_path: Option<PathBuf>,
    snapshot: Option<SnapshotRequest>,
) {
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
    let initial_scale = initial_monitor_scale();
    let css_provider = Rc::new(RefCell::new(load_css(initial_scale)));

    let mut config = AppConfig::load();
    if config.prune_missing_recents() {
        config.save();
    }
    let media_items = scan_folders(&config.folders);
    let disc_info = probe_optical_disc(&config.optical_device);
    let has_java = has_java_runtime();

    #[cfg(not(windows))]
    let mpv = match MpvPlayer::new(&config) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("SpinDeck libmpv init error: {e}");
            None
        }
    };
    // On Windows, MpvPlayer is initialized with our embedded native D3D11 child HWND
    // inside window.connect_realize (zero-copy d3d11va, no OpenGL-on-D3D12).
    #[cfg(windows)]
    let mpv: Option<MpvPlayer> = None;

    let osd_timeout = Duration::from_secs(config.osd_timeout_secs.max(1));
    let state = Rc::new(RefCell::new(AppState {
        config,
        disc_info,
        media_items,
        filter: MediaFilter::All,
        search: String::new(),
        screen: ActiveScreen::Home,
        prev_screen: ActiveScreen::Home,
        current_target: None,
        pending_video_target: None,
        audio_queue: Vec::new(),
        audio_index: 0,
        audio_repeat: RepeatMode::Off,
        audio_shuffle: false,
        audio_eof_handled: false,
        video_queue: Vec::new(),
        video_index: 0,
        video_repeat: RepeatMode::Off,
        video_shuffle: false,
        video_eof_handled: false,
        disc_menu_active: false,
        video_width: 0,
        video_height: 0,
        last_osd_activity: Instant::now(),
        osd_hide_after: osd_timeout,
        last_pointer_pos: None,
        osd_pinned: false,
        last_chapter_count: -1,
        last_track_count: -1,
        last_audio_count: usize::MAX,
        last_sub_count: usize::MAX,
        last_resume_save: Instant::now(),
        has_java,
    }));

    let player = Rc::new(RefCell::new(mpv));
    let gamepad = Rc::new(start_gamepad_monitor());
    let visualizer = Rc::new(AudioVisualizer::start());
    let toast_gen = Rc::new(Cell::new(0u64));
    let last_input_gamepad = Rc::new(Cell::new(false));
    let syncing_seek = Rc::new(Cell::new(false));
    let ui_scale = Rc::new(Cell::new(initial_scale));
    let thumbnails = Rc::new(ThumbnailManager::new());
    let thumb_slots = Rc::new(RefCell::new(HashMap::new()));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("SpinDeck")
        .icon_name("dev.spindeck.Player")
        .default_width(1280)
        .default_height(720)
        .build();
    window.add_css_class("spindeck-window");

    // Root layout: Overlay (for toast) wrapping VBox(topbar, stack, hint_bar)
    let root_overlay = Overlay::new();
    let root_vbox = GtkBox::new(Orientation::Vertical, 0);
    root_overlay.set_child(Some(&root_vbox));

    // Top bar — Midnight Console OS floating pill dock
    let topbar = GtkBox::new(Orientation::Horizontal, 18);
    topbar.add_css_class("topbar");
    topbar.set_valign(Align::Center);

    let back_btn = Button::with_label("←");
    back_btn.add_css_class("nav-pill");
    back_btn.set_visible(false);
    topbar.append(&back_btn);

    let brand_logo = Picture::new();
    if let Ok(tex) = gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_static(BRAND_LOGO_PNG)) {
        brand_logo.set_paintable(Some(&tex));
    }
    brand_logo.set_content_fit(ContentFit::Contain);
    brand_logo.set_valign(Align::Center);
    let logo_sz = spx(34, initial_scale);
    brand_logo.set_size_request(logo_sz, logo_sz);
    topbar.append(&brand_logo);

    let brand = Label::new(Some("SPINDECK"));
    brand.add_css_class("brand-title");
    topbar.append(&brand);

    let nav_spacer_l = GtkBox::new(Orientation::Horizontal, 0);
    nav_spacer_l.set_hexpand(true);
    topbar.append(&nav_spacer_l);

    let nav_dock = GtkBox::new(Orientation::Horizontal, 4);
    nav_dock.add_css_class("nav-dock");
    nav_dock.set_valign(Align::Center);

    let nav_home_btn = make_nav_pill("◎  Home", true);
    let nav_discs_btn = make_nav_pill("▣  Discs", false);
    let nav_videos_btn = make_nav_pill("▶  Videos", false);
    let nav_music_btn = make_nav_pill("♪  Music", false);
    let nav_open_btn = make_nav_pill("⊞  Open", false);
    let nav_settings_btn = make_nav_pill("⚙  Settings", false);

    nav_dock.append(&nav_home_btn);
    nav_dock.append(&nav_discs_btn);
    nav_dock.append(&nav_videos_btn);
    nav_dock.append(&nav_music_btn);
    nav_dock.append(&nav_open_btn);
    nav_dock.append(&nav_settings_btn);
    topbar.append(&nav_dock);

    let nav_spacer_r = GtkBox::new(Orientation::Horizontal, 0);
    nav_spacer_r.set_hexpand(true);
    topbar.append(&nav_spacer_r);

    let pad_icon = Label::new(Some("🎮"));
    pad_icon.add_css_class("controller-indicator");
    pad_icon.set_tooltip_text(Some("Steam Controller / Gamepad status"));
    topbar.append(&pad_icon);

    let clock_label = Label::new(Some(&current_clock_string()));
    clock_label.add_css_class("clock-label");
    topbar.append(&clock_label);

    root_vbox.append(&topbar);

    // Main stack
    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(200);
    stack.set_vexpand(true);
    stack.set_hexpand(true);
    root_vbox.append(&stack);

    // Hint bar
    let hint_bar = GtkBox::new(Orientation::Horizontal, 24);
    hint_bar.add_css_class("hint-bar");
    let hint_text = Label::new(Some(
        "Arrows: Navigate   ·   Enter: Select / OK   ·   M: Disc Menu Remote   ·   T: Tracks & Chapters   ·   F11: Fullscreen   ·   E: Eject   ·   Esc: Back / Quit",
    ));
    hint_bar.append(&hint_text);
    root_vbox.append(&hint_bar);

    // Toast overlay
    let toast_revealer = Revealer::new();
    toast_revealer.set_transition_type(RevealerTransitionType::SlideDown);
    toast_revealer.set_halign(Align::Center);
    toast_revealer.set_valign(Align::Start);
    toast_revealer.set_margin_top(26);
    let toast_label = Label::new(Some(""));
    toast_label.add_css_class("status-toast");
    toast_revealer.set_child(Some(&toast_label));
    root_overlay.add_overlay(&toast_revealer);

    // 10-foot Steam Deck / Big Picture style on-screen keyboard overlay
    let osk = OnScreenKeyboard::new();
    root_overlay.add_overlay(&osk.root);

    // Full-screen Nautilus-style controller file browser (added to stack below)
    let file_browser = FileBrowser::new();

    window.set_child(Some(&root_overlay));

    // ---- Build Home Screen (Midnight Console OS) ----
    let home_disc = Rc::new(SpinningDisc::new(300));
    let home_box = GtkBox::new(Orientation::Vertical, 18);
    home_box.set_vexpand(true);
    home_box.set_margin_bottom(18);

    // Unboxed full-bleed Hero Stage: text left, luminous spinning disc right
    let hero = GtkBox::new(Orientation::Horizontal, 32);
    hero.add_css_class("hero-stage");
    hero.set_vexpand(true);
    hero.set_valign(Align::Center);

    let hero_meta = GtkBox::new(Orientation::Vertical, 12);
    hero_meta.set_hexpand(true);
    hero_meta.set_valign(Align::Center);

    let home_eyebrow = Label::new(Some("SPINDECK"));
    home_eyebrow.add_css_class("hero-eyebrow");
    home_eyebrow.set_halign(Align::Start);
    hero_meta.append(&home_eyebrow);

    let title_row = GtkBox::new(Orientation::Horizontal, 16);
    title_row.set_valign(Align::Center);
    let home_title = Label::new(Some("No Disc Inserted"));
    home_title.add_css_class("hero-title");
    home_title.set_halign(Align::Start);
    home_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let home_badge = Label::new(Some("READY"));
    home_badge.add_css_class("hero-badge");
    home_badge.set_valign(Align::Center);
    title_row.append(&home_title);
    title_row.append(&home_badge);
    hero_meta.append(&title_row);

    let home_subtitle = Label::new(Some(
        "Insert an Audio CD, DVD, or Blu-ray — or pick a disc, ISO, movie, or album below",
    ));
    home_subtitle.add_css_class("hero-subtitle");
    home_subtitle.set_halign(Align::Start);
    home_subtitle.set_wrap(true);
    home_subtitle.set_max_width_chars(56);
    hero_meta.append(&home_subtitle);

    let hero_btns = GtkBox::new(Orientation::Horizontal, 12);
    hero_btns.set_margin_top(18);
    let home_play_btn = Button::with_label("↻  Scan Drive");
    home_play_btn.add_css_class("tv-btn");
    home_play_btn.add_css_class("tv-btn-primary");
    hero_btns.append(&home_play_btn);

    let home_main_title_btn = Button::with_label("▶  Play Feature");
    home_main_title_btn.add_css_class("tv-btn");
    home_main_title_btn.set_visible(false);
    hero_btns.append(&home_main_title_btn);

    let home_open_iso_btn = Button::with_label("⊞  Open ISO / Disc");
    home_open_iso_btn.add_css_class("tv-btn");
    hero_btns.append(&home_open_iso_btn);

    let home_eject_btn = Button::with_label("⏏  Eject");
    home_eject_btn.add_css_class("tv-btn");
    hero_btns.append(&home_eject_btn);

    hero_meta.append(&hero_btns);
    hero.append(&hero_meta);
    hero.append(&home_disc.area);
    home_box.append(&hero);

    // Lower Third — Tall Rounded Console Carousel
    let shelf_wrap = GtkBox::new(Orientation::Vertical, 12);
    shelf_wrap.set_margin_start(46);
    shelf_wrap.set_margin_end(46);
    shelf_wrap.set_margin_bottom(6);

    let home_shelf_heading = Label::new(Some("RECENT & LIBRARY"));
    home_shelf_heading.add_css_class("section-heading");
    home_shelf_heading.set_halign(Align::Start);
    shelf_wrap.append(&home_shelf_heading);

    let home_shelf_box = GtkBox::new(Orientation::Horizontal, 16);
    home_shelf_box.set_margin_top(10);
    home_shelf_box.set_margin_bottom(14);
    home_shelf_box.set_margin_start(10);
    home_shelf_box.set_margin_end(10);
    let shelf_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .build();
    shelf_scroll.set_child(Some(&home_shelf_box));
    {
        let adj = shelf_scroll.hadjustment();
        let sc = ui_scale.clone();
        let scroll_ctrl = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        scroll_ctrl.connect_scroll(move |_, _dx, dy| {
            if dy.abs() > 0.001 {
                let step = dy * 120.0 * sc.get();
                let max = (adj.upper() - adj.page_size()).max(adj.lower());
                let next = (adj.value() + step).clamp(adj.lower(), max);
                adj.set_value(next);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        shelf_scroll.add_controller(scroll_ctrl);
    }
    shelf_wrap.append(&shelf_scroll);
    home_box.append(&shelf_wrap);

    stack.add_named(&home_box, Some("home"));

    // ---- Build Library Screen ----
    let lib_box = GtkBox::new(Orientation::Vertical, 18);
    lib_box.set_margin_start(44);
    lib_box.set_margin_end(44);
    lib_box.set_margin_top(8);
    lib_box.set_margin_bottom(24);

    let lib_toolbar = GtkBox::new(Orientation::Horizontal, 12);
    let lib_heading_label = Label::new(Some("LIBRARY"));
    lib_heading_label.add_css_class("hero-eyebrow");
    lib_heading_label.set_valign(Align::Center);
    lib_toolbar.append(&lib_heading_label);

    let lib_spacer = GtkBox::new(Orientation::Horizontal, 0);
    lib_spacer.set_hexpand(true);
    lib_toolbar.append(&lib_spacer);

    let lib_search = SearchEntry::new();
    lib_search.set_placeholder_text(Some("Search library…"));
    lib_search.add_css_class("tv-entry");
    lib_search.set_width_chars(22);
    lib_toolbar.append(&lib_search);

    let lib_osk_btn = Button::with_label("⌨");
    lib_osk_btn.add_css_class("tv-btn");
    lib_osk_btn.set_tooltip_text(Some("Open on-screen keyboard"));
    lib_toolbar.append(&lib_osk_btn);

    let lib_add_folder_btn = Button::with_label("+ Add Folder");
    lib_add_folder_btn.add_css_class("tv-btn");
    lib_toolbar.append(&lib_add_folder_btn);

    let lib_add_playlist_btn = Button::with_label("+ Playlist");
    lib_add_playlist_btn.add_css_class("tv-btn");
    lib_toolbar.append(&lib_add_playlist_btn);

    lib_box.append(&lib_toolbar);

    let lib_empty_label = Label::new(Some(
        "No matching media found. Add a folder containing movies, music, ISOs, VIDEO_TS, or BDMV folders.",
    ));
    lib_empty_label.add_css_class("hero-subtitle");
    lib_empty_label.set_halign(Align::Center);
    lib_empty_label.set_margin_top(60);
    lib_empty_label.set_visible(false);
    lib_box.append(&lib_empty_label);

    let lib_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let lib_flow = FlowBox::new();
    lib_flow.set_selection_mode(gtk4::SelectionMode::None);
    lib_flow.set_homogeneous(true);
    lib_flow.set_column_spacing(16);
    lib_flow.set_row_spacing(16);
    lib_flow.set_max_children_per_line(5);
    lib_flow.set_min_children_per_line(2);
    lib_flow.set_margin_top(10);
    lib_flow.set_margin_bottom(16);
    lib_flow.set_margin_start(10);
    lib_flow.set_margin_end(10);
    lib_flow.set_valign(Align::Start);
    lib_scroll.set_child(Some(&lib_flow));
    lib_box.append(&lib_scroll);

    stack.add_named(&lib_box, Some("library"));

    // ---- Build Video / Disc Menu Screen ----
    let video_overlay = Overlay::new();
    #[cfg(not(windows))]
    let gl_area = {
        let area = GLArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_auto_render(false);
        video_overlay.set_child(Some(&area));
        area
    };
    #[cfg(windows)]
    let video_viewport = {
        let box_v = GtkBox::new(Orientation::Vertical, 0);
        box_v.add_css_class("video-backdrop");
        box_v.set_hexpand(true);
        box_v.set_vexpand(true);
        video_overlay.set_child(Some(&box_v));
        box_v
    };
    #[cfg(windows)]
    let (osd_window, osd_overlay, osd_hit_box, video_toast_revealer, video_toast_label) = {
        let ow = gtk4::Window::builder()
            .transient_for(&window)
            .decorated(false)
            .resizable(true)
            .title("SpinDeck OSD")
            .build();
        ow.add_css_class("osd-overlay-window");
        let ov = Overlay::new();
        let hit = GtkBox::new(Orientation::Vertical, 0);
        hit.set_hexpand(true);
        hit.set_vexpand(true);
        ov.set_child(Some(&hit));
        let v_toast_rev = Revealer::new();
        v_toast_rev.set_transition_type(RevealerTransitionType::SlideDown);
        v_toast_rev.set_halign(Align::Center);
        v_toast_rev.set_valign(Align::Start);
        v_toast_rev.set_margin_top(26);
        let v_toast_lbl = Label::new(Some(""));
        v_toast_lbl.add_css_class("status-toast");
        v_toast_rev.set_child(Some(&v_toast_lbl));
        ov.add_overlay(&v_toast_rev);
        ow.set_child(Some(&ov));
        (ow, ov, hit, v_toast_rev, v_toast_lbl)
    };
    #[cfg(windows)]
    let osd_host_overlay = &osd_overlay;
    #[cfg(not(windows))]
    let osd_host_overlay = &video_overlay;

    // Intentional audio-track stage overlay for MP3/FLAC items inside mixed video playlists
    let video_audio_stage = GtkBox::new(Orientation::Vertical, 16);
    video_audio_stage.add_css_class("video-audio-stage");
    video_audio_stage.set_halign(Align::Fill);
    video_audio_stage.set_valign(Align::Fill);
    video_audio_stage.set_hexpand(true);
    video_audio_stage.set_vexpand(true);
    video_audio_stage.set_visible(false);

    let video_audio_inner = GtkBox::new(Orientation::Vertical, 14);
    video_audio_inner.set_valign(Align::Center);
    video_audio_inner.set_halign(Align::Center);
    video_audio_inner.set_vexpand(true);

    let video_audio_disc = Rc::new(SpinningDisc::new(spx(260, initial_scale)));
    video_audio_disc.set_visualizer(visualizer.clone());
    video_audio_disc.set_theme(DiscVisualTheme::LocalAudio);
    video_audio_inner.append(&video_audio_disc.area);

    let va_eyebrow = Label::new(Some("NOW PLAYING · AUDIO"));
    va_eyebrow.add_css_class("hero-eyebrow");
    va_eyebrow.set_halign(Align::Center);
    video_audio_inner.append(&va_eyebrow);

    let video_audio_title = Label::new(Some(""));
    video_audio_title.add_css_class("audio-title");
    video_audio_title.set_halign(Align::Center);
    video_audio_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    video_audio_inner.append(&video_audio_title);

    let video_audio_sub = Label::new(Some(""));
    video_audio_sub.add_css_class("hero-subtitle");
    video_audio_sub.set_halign(Align::Center);
    video_audio_inner.append(&video_audio_sub);

    video_audio_stage.append(&video_audio_inner);
    video_overlay.add_overlay(&video_audio_stage);

    // Top OSD
    let video_top_rev = Revealer::new();
    video_top_rev.set_transition_type(RevealerTransitionType::SlideDown);
    video_top_rev.set_valign(Align::Start);
    let video_top_bar = GtkBox::new(Orientation::Horizontal, 16);
    video_top_bar.add_css_class("video-top-osd");

    let video_title_box = GtkBox::new(Orientation::Vertical, 2);
    video_title_box.set_hexpand(true);
    let video_title = Label::new(Some("Playing"));
    video_title.add_css_class("video-title-osd");
    video_title.set_halign(Align::Start);
    video_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let video_sub = Label::new(Some(""));
    video_sub.add_css_class("video-sub-osd");
    video_sub.set_halign(Align::Start);
    video_title_box.append(&video_title);
    video_title_box.append(&video_sub);
    video_top_bar.append(&video_title_box);

    let video_stats_label = Label::new(Some(""));
    video_stats_label.add_css_class("media-stats-pill");
    video_stats_label.set_halign(Align::End);
    video_stats_label.set_valign(Align::Center);
    video_stats_label.set_visible(false);

    let video_menu_pill = Label::new(Some("●  DISC MENU ACTIVE"));
    video_menu_pill.add_css_class("disc-menu-pill");
    video_menu_pill.set_valign(Align::Center);
    video_menu_pill.set_visible(false);
    video_top_bar.append(&video_menu_pill);

    let video_chapter_label = Label::new(Some(""));
    video_chapter_label.add_css_class("time-label");
    video_chapter_label.set_valign(Align::Center);
    video_top_bar.append(&video_chapter_label);
    video_top_bar.append(&video_stats_label);

    video_top_rev.set_child(Some(&video_top_bar));
    osd_host_overlay.add_overlay(&video_top_rev);

    // Bottom OSD
    let video_bot_rev = Revealer::new();
    video_bot_rev.set_transition_type(RevealerTransitionType::SlideUp);
    video_bot_rev.set_valign(Align::End);
    let video_bot_bar = GtkBox::new(Orientation::Vertical, 12);
    video_bot_bar.add_css_class("video-bottom-osd");

    let seek_row = GtkBox::new(Orientation::Horizontal, 14);
    let video_pos_label = Label::new(Some("0:00"));
    video_pos_label.add_css_class("time-label");
    let video_seek = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 0.5);
    video_seek.set_draw_value(false);
    video_seek.set_hexpand(true);
    video_seek.add_css_class("tv-seek");
    let video_dur_label = Label::new(Some("0:00"));
    video_dur_label.add_css_class("time-label");
    seek_row.append(&video_pos_label);
    seek_row.append(&video_seek);
    seek_row.append(&video_dur_label);
    video_bot_bar.append(&seek_row);

    let ctrl_row = GtkBox::new(Orientation::Horizontal, 10);
    let video_prev_btn = Button::with_label("⏮");
    video_prev_btn.add_css_class("osd-btn");
    let video_rew_btn = Button::with_label("−10s");
    video_rew_btn.add_css_class("osd-btn");
    let video_play_btn = Button::with_label("⏸  Pause");
    video_play_btn.add_css_class("osd-btn");
    video_play_btn.add_css_class("osd-btn-accent");
    let video_fwd_btn = Button::with_label("+10s");
    video_fwd_btn.add_css_class("osd-btn");
    let video_next_btn = Button::with_label("⏭");
    video_next_btn.add_css_class("osd-btn");

    ctrl_row.append(&video_prev_btn);
    ctrl_row.append(&video_rew_btn);
    ctrl_row.append(&video_play_btn);
    ctrl_row.append(&video_fwd_btn);
    ctrl_row.append(&video_next_btn);

    let ctrl_spacer = GtkBox::new(Orientation::Horizontal, 0);
    ctrl_spacer.set_hexpand(true);
    ctrl_row.append(&ctrl_spacer);

    let video_shuffle_btn = Button::with_label("⇄");
    video_shuffle_btn.add_css_class("osd-btn");
    video_shuffle_btn.set_tooltip_text(Some("Shuffle playlist"));
    video_shuffle_btn.set_visible(false);
    let video_repeat_btn = Button::with_label(RepeatMode::Off.label());
    video_repeat_btn.add_css_class("osd-btn");
    video_repeat_btn.set_tooltip_text(Some("Repeat mode (R)"));
    let video_menu_btn = Button::with_label("☰  Menu");
    video_menu_btn.add_css_class("osd-btn");
    video_menu_btn.add_css_class("osd-btn-accent");
    let video_mute_btn = Button::with_label("🔊");
    video_mute_btn.add_css_class("osd-btn");
    let video_vol_label = Label::new(Some("85%"));
    video_vol_label.add_css_class("time-label");

    ctrl_row.append(&video_shuffle_btn);
    ctrl_row.append(&video_repeat_btn);
    ctrl_row.append(&video_menu_btn);
    ctrl_row.append(&video_mute_btn);
    ctrl_row.append(&video_vol_label);
    video_bot_bar.append(&ctrl_row);

    video_bot_rev.set_child(Some(&video_bot_bar));
    osd_host_overlay.add_overlay(&video_bot_rev);

    // Slide-out Disc Menu Remote Drawer (right side)
    let remote_rev = Revealer::new();
    remote_rev.set_transition_type(RevealerTransitionType::SlideLeft);
    remote_rev.set_halign(Align::End);
    remote_rev.set_valign(Align::Center);
    remote_rev.set_margin_end(26);

    let remote_box = GtkBox::new(Orientation::Vertical, 12);
    remote_box.add_css_class("remote-drawer");
    let remote_hdr = GtkBox::new(Orientation::Horizontal, 10);
    let remote_title = Label::new(Some("DISC MENU REMOTE"));
    remote_title.add_css_class("drawer-title");
    remote_title.set_hexpand(true);
    remote_title.set_halign(Align::Start);
    let remote_close = Button::with_label("✕");
    remote_close.add_css_class("osd-btn");
    remote_hdr.append(&remote_title);
    remote_hdr.append(&remote_close);
    remote_box.append(&remote_hdr);

    // D-pad grid
    let dpad_row1 = GtkBox::new(Orientation::Horizontal, 8);
    dpad_row1.set_halign(Align::Center);
    let btn_nav_up = make_dpad_btn("▲", false);
    dpad_row1.append(&btn_nav_up);
    let dpad_row2 = GtkBox::new(Orientation::Horizontal, 8);
    dpad_row2.set_halign(Align::Center);
    let btn_nav_left = make_dpad_btn("◀", false);
    let btn_nav_ok = make_dpad_btn("OK", true);
    let btn_nav_right = make_dpad_btn("▶", false);
    dpad_row2.append(&btn_nav_left);
    dpad_row2.append(&btn_nav_ok);
    dpad_row2.append(&btn_nav_right);
    let dpad_row3 = GtkBox::new(Orientation::Horizontal, 8);
    dpad_row3.set_halign(Align::Center);
    let btn_nav_down = make_dpad_btn("▼", false);
    dpad_row3.append(&btn_nav_down);
    remote_box.append(&dpad_row1);
    remote_box.append(&dpad_row2);
    remote_box.append(&dpad_row3);

    let menu_btns_1 = GtkBox::new(Orientation::Horizontal, 8);
    menu_btns_1.set_homogeneous(true);
    let btn_menu_root = make_osd_btn("Root Menu", true);
    let btn_menu_title = make_osd_btn("Title Menu", false);
    menu_btns_1.append(&btn_menu_root);
    menu_btns_1.append(&btn_menu_title);
    remote_box.append(&menu_btns_1);

    let menu_btns_2 = GtkBox::new(Orientation::Horizontal, 8);
    menu_btns_2.set_homogeneous(true);
    let btn_menu_popup = make_osd_btn("Popup / Ch", false);
    let btn_menu_prev = make_osd_btn("↩ Return", false);
    menu_btns_2.append(&btn_menu_popup);
    menu_btns_2.append(&btn_menu_prev);
    remote_box.append(&menu_btns_2);

    let menu_btns_3 = GtkBox::new(Orientation::Horizontal, 8);
    menu_btns_3.set_homogeneous(true);
    let btn_menu_audio = make_osd_btn("Audio", false);
    let btn_menu_sub = make_osd_btn("Subs", false);
    let btn_menu_angle = make_osd_btn("Angle", false);
    menu_btns_3.append(&btn_menu_audio);
    menu_btns_3.append(&btn_menu_sub);
    menu_btns_3.append(&btn_menu_angle);
    remote_box.append(&menu_btns_3);

    let btn_menu_up = make_osd_btn("↑ Go Up Menu", false);
    remote_box.append(&btn_menu_up);

    // Blu-ray color keys
    let remote_bd_row = GtkBox::new(Orientation::Horizontal, 6);
    remote_bd_row.set_homogeneous(true);
    let bd_red = Button::with_label("RED");
    bd_red.add_css_class("bd-red");
    let bd_green = Button::with_label("GRN");
    bd_green.add_css_class("bd-green");
    let bd_yellow = Button::with_label("YLW");
    bd_yellow.add_css_class("bd-yellow");
    let bd_blue = Button::with_label("BLU");
    bd_blue.add_css_class("bd-blue");
    remote_bd_row.append(&bd_red);
    remote_bd_row.append(&bd_green);
    remote_bd_row.append(&bd_yellow);
    remote_bd_row.append(&bd_blue);
    remote_box.append(&remote_bd_row);

    let remote_java_hint = Label::new(Some(""));
    remote_java_hint.add_css_class("media-sub");
    remote_java_hint.set_wrap(true);
    remote_java_hint.set_max_width_chars(28);
    remote_java_hint.set_visible(false);
    remote_box.append(&remote_java_hint);

    remote_rev.set_child(Some(&remote_box));
    osd_host_overlay.add_overlay(&remote_rev);

    // Slide-out Tracks / Chapters Drawer (left side)
    let tracks_rev = Revealer::new();
    tracks_rev.set_transition_type(RevealerTransitionType::SlideRight);
    tracks_rev.set_halign(Align::Start);
    tracks_rev.set_valign(Align::Center);
    tracks_rev.set_margin_start(26);

    let tracks_outer = GtkBox::new(Orientation::Vertical, 10);
    tracks_outer.add_css_class("remote-drawer");
    tracks_outer.set_size_request(330, 440);
    let tracks_hdr = GtkBox::new(Orientation::Horizontal, 8);
    let tracks_title = Label::new(Some("MENU & TRACKS"));
    tracks_title.add_css_class("drawer-title");
    tracks_title.set_hexpand(true);
    tracks_title.set_halign(Align::Start);
    let tracks_close = Button::with_label("✕");
    tracks_close.add_css_class("osd-btn");
    tracks_hdr.append(&tracks_title);
    tracks_hdr.append(&tracks_close);
    tracks_outer.append(&tracks_hdr);

    // Quick disc menu buttons (Root Menu & Title Menu) above the tracks lists
    let tracks_disc_row = GtkBox::new(Orientation::Horizontal, 10);
    tracks_disc_row.set_homogeneous(true);
    let tracks_root_btn = Button::with_label("Root Menu");
    tracks_root_btn.add_css_class("osd-btn");
    tracks_root_btn.add_css_class("osd-btn-accent");
    let tracks_title_menu_btn = Button::with_label("Title Menu");
    tracks_title_menu_btn.add_css_class("osd-btn");
    tracks_disc_row.append(&tracks_root_btn);
    tracks_disc_row.append(&tracks_title_menu_btn);
    tracks_outer.append(&tracks_disc_row);

    let tracks_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let tracks_inner = GtkBox::new(Orientation::Vertical, 12);
    let ch_heading = Label::new(Some("CHAPTERS"));
    ch_heading.add_css_class("section-heading");
    ch_heading.set_halign(Align::Start);
    let tracks_chapters_box = GtkBox::new(Orientation::Vertical, 4);
    let au_heading = Label::new(Some("AUDIO TRACKS"));
    au_heading.add_css_class("section-heading");
    au_heading.set_halign(Align::Start);
    let tracks_audio_box = GtkBox::new(Orientation::Vertical, 4);
    let su_heading = Label::new(Some("SUBTITLES"));
    su_heading.add_css_class("section-heading");
    su_heading.set_halign(Align::Start);
    let tracks_sub_box = GtkBox::new(Orientation::Vertical, 4);

    tracks_inner.append(&ch_heading);
    tracks_inner.append(&tracks_chapters_box);
    tracks_inner.append(&au_heading);
    tracks_inner.append(&tracks_audio_box);
    tracks_inner.append(&su_heading);
    tracks_inner.append(&tracks_sub_box);
    tracks_scroll.set_child(Some(&tracks_inner));
    tracks_outer.append(&tracks_scroll);
    tracks_rev.set_child(Some(&tracks_outer));
    osd_host_overlay.add_overlay(&tracks_rev);

    stack.add_named(&video_overlay, Some("video"));

    // ---- Build Audio CD / Music Stage ----
    let audio_disc = Rc::new(SpinningDisc::new(spx(250, initial_scale)));
    audio_disc.set_visualizer(visualizer.clone());
    let audio_page = GtkBox::new(Orientation::Horizontal, spx(34, initial_scale));
    audio_page.set_margin_start(spx(44, initial_scale));
    audio_page.set_margin_end(spx(44, initial_scale));
    audio_page.set_margin_top(spx(8, initial_scale));
    audio_page.set_margin_bottom(spx(14, initial_scale));

    let audio_left = GtkBox::new(Orientation::Vertical, spx(10, initial_scale));
    audio_left.set_hexpand(true);
    audio_left.set_valign(Align::Center);
    audio_left.append(&audio_disc.area);

    let audio_eyebrow = Label::new(Some("NOW PLAYING"));
    audio_eyebrow.add_css_class("hero-eyebrow");
    audio_eyebrow.set_halign(Align::Center);
    audio_left.append(&audio_eyebrow);

    let audio_title = Label::new(Some("Audio Track"));
    audio_title.add_css_class("audio-title");
    audio_title.set_halign(Align::Center);
    audio_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    audio_left.append(&audio_title);

    let audio_artist = Label::new(Some(""));
    audio_artist.add_css_class("hero-subtitle");
    audio_artist.set_halign(Align::Center);
    audio_left.append(&audio_artist);

    let audio_stats_label = Label::new(Some(""));
    audio_stats_label.add_css_class("media-stats-pill");
    audio_stats_label.set_halign(Align::Center);
    audio_stats_label.set_visible(false);
    audio_left.append(&audio_stats_label);

    let a_seek_row = GtkBox::new(Orientation::Horizontal, 14);
    a_seek_row.set_margin_top(4);
    let audio_pos_label = Label::new(Some("0:00"));
    audio_pos_label.add_css_class("time-label");
    let audio_seek = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 0.5);
    audio_seek.set_draw_value(false);
    audio_seek.set_hexpand(true);
    audio_seek.add_css_class("tv-seek");
    let audio_dur_label = Label::new(Some("0:00"));
    audio_dur_label.add_css_class("time-label");
    a_seek_row.append(&audio_pos_label);
    a_seek_row.append(&audio_seek);
    a_seek_row.append(&audio_dur_label);
    audio_left.append(&a_seek_row);

    let a_ctrl_row = GtkBox::new(Orientation::Horizontal, 10);
    a_ctrl_row.set_halign(Align::Center);
    a_ctrl_row.set_margin_top(4);
    let audio_shuffle_btn = Button::with_label("⇄");
    audio_shuffle_btn.add_css_class("tv-btn");
    audio_shuffle_btn.set_tooltip_text(Some("Shuffle"));
    let audio_prev_btn = Button::with_label("⏮  Prev");
    audio_prev_btn.add_css_class("tv-btn");
    let audio_play_btn = Button::with_label("⏸  Pause");
    audio_play_btn.add_css_class("tv-btn");
    audio_play_btn.add_css_class("tv-btn-primary");
    let audio_next_btn = Button::with_label("Next  ⏭");
    audio_next_btn.add_css_class("tv-btn");
    let audio_repeat_btn = Button::with_label(RepeatMode::Off.label());
    audio_repeat_btn.add_css_class("tv-btn");
    audio_repeat_btn.set_tooltip_text(Some("Repeat mode"));
    let audio_mute_btn = Button::with_label("🔊");
    audio_mute_btn.add_css_class("tv-btn");
    let audio_vol_label = Label::new(Some("85%"));
    audio_vol_label.add_css_class("time-label");
    let audio_eject_btn = Button::with_label("⏏");
    audio_eject_btn.add_css_class("tv-btn");
    audio_eject_btn.set_tooltip_text(Some("Eject / Close disc tray"));
    audio_eject_btn.set_visible(false);
    a_ctrl_row.append(&audio_shuffle_btn);
    a_ctrl_row.append(&audio_prev_btn);
    a_ctrl_row.append(&audio_play_btn);
    a_ctrl_row.append(&audio_next_btn);
    a_ctrl_row.append(&audio_repeat_btn);
    a_ctrl_row.append(&audio_mute_btn);
    a_ctrl_row.append(&audio_vol_label);
    a_ctrl_row.append(&audio_eject_btn);
    audio_left.append(&a_ctrl_row);

    audio_page.append(&audio_left);

    let audio_right = GtkBox::new(Orientation::Vertical, 12);
    audio_right.add_css_class("audio-panel");
    audio_right.set_size_request(420, -1);
    let q_heading = Label::new(Some("TRACK LIST"));
    q_heading.add_css_class("section-heading");
    q_heading.set_halign(Align::Start);
    audio_right.append(&q_heading);
    let audio_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let audio_tracks_box = GtkBox::new(Orientation::Vertical, 6);
    audio_scroll.set_child(Some(&audio_tracks_box));
    audio_right.append(&audio_scroll);
    audio_page.append(&audio_right);

    stack.add_named(&audio_page, Some("audio"));

    // ---- Build Settings Screen ----
    let settings_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .vexpand(true)
        .build();
    let settings_box = GtkBox::new(Orientation::Vertical, spx(12, initial_scale));
    settings_box.set_margin_start(spx(44, initial_scale));
    settings_box.set_margin_end(spx(44, initial_scale));
    settings_box.set_margin_top(spx(10, initial_scale));
    settings_box.set_margin_bottom(spx(30, initial_scale));

    let s_heading = Label::new(Some("DISC & TV SETTINGS"));
    s_heading.add_css_class("section-heading");
    s_heading.set_halign(Align::Start);
    settings_box.append(&s_heading);

    // Boot to disc menu
    let boot_switch = Switch::new();
    boot_switch.add_css_class("tv-switch");
    boot_switch.set_active(state.borrow().config.boot_to_menu);
    boot_switch.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Boot DVDs & Blu-rays into Disc Menu",
        "Opens optical discs and ISOs directly at their interactive title/root menu when available.",
        &boot_switch,
    ));

    // Fullscreen on play
    let fs_switch = Switch::new();
    fs_switch.add_css_class("tv-switch");
    fs_switch.set_active(state.borrow().config.fullscreen_on_play);
    fs_switch.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Fullscreen on Video Playback",
        "Automatically switch the window into full-screen TV mode when starting a disc or video.",
        &fs_switch,
    ));

    // DVD Region
    let dvd_regions = StringList::new(&[
        "Region-Free (Auto)",
        "Region 1 (US / Canada)",
        "Region 2 (EU / Japan / UK)",
        "Region 3 (SE Asia)",
        "Region 4 (AU / LATAM)",
        "Region 5 (India / Africa)",
        "Region 6 (China)",
        "Region 7 (Reserved)",
        "Region 8 (International)",
    ]);
    let dvd_dd = DropDown::new(Some(dvd_regions), None::<gtk4::Expression>);
    style_tv_dropdown(&dvd_dd, spx(260, initial_scale), &ui_scale);
    let cur_dvd_idx = match state.borrow().config.dvd_region.as_str() {
        "1" => 1,
        "2" => 2,
        "3" => 3,
        "4" => 4,
        "5" => 5,
        "6" => 6,
        "7" => 7,
        "8" => 8,
        _ => 0,
    };
    dvd_dd.set_selected(cur_dvd_idx);
    settings_box.append(&make_settings_row(
        "DVD Region Code",
        "Region used by libdvdnav when playing region-coded DVDs and ISOs.",
        &dvd_dd,
    ));

    // Blu-ray Region
    let bd_regions = StringList::new(&[
        "Region-Free (Auto)",
        "Region A (Americas / JP)",
        "Region B (Europe / AU)",
        "Region C (Asia / RU)",
    ]);
    let bd_dd = DropDown::new(Some(bd_regions), None::<gtk4::Expression>);
    style_tv_dropdown(&bd_dd, spx(260, initial_scale), &ui_scale);
    let cur_bd_idx = match state.borrow().config.bluray_region.as_str() {
        "a" => 1,
        "b" => 2,
        "c" => 3,
        _ => 0,
    };
    bd_dd.set_selected(cur_bd_idx);
    settings_box.append(&make_settings_row(
        "Blu-ray Region Code",
        "Region used by libbluray for Blu-ray discs and BDMV folders.",
        &bd_dd,
    ));

    // Hardware decoding
    #[cfg(windows)]
    let hw_labels = [
        "D3D11VA (GPU Zero-Copy)",
        "D3D11VA (Copy Fallback)",
        "Software (CPU Decode)",
    ];
    #[cfg(not(windows))]
    let hw_labels = [
        "Hardware (Safe Auto)",
        "Hardware (VA-API / Copy)",
        "Software (CPU Decode)",
    ];
    let hw_opts = StringList::new(&hw_labels);
    let hw_dd = DropDown::new(Some(hw_opts), None::<gtk4::Expression>);
    style_tv_dropdown(&hw_dd, spx(260, initial_scale), &ui_scale);
    hw_dd.set_selected(match state.borrow().config.hwdec.as_str() {
        "auto-copy" => 1,
        "no" => 2,
        _ => 0,
    });
    #[cfg(windows)]
    let hw_desc = "D3D11VA GPU zero-copy is fastest; use Copy Fallback or Software CPU if a video glitches.";
    #[cfg(not(windows))]
    let hw_desc = "Use GPU hardware decoding for smooth playback, or Software CPU if a codec has issues.";
    settings_box.append(&make_settings_row(
        "Hardware Video Decoding",
        hw_desc,
        &hw_dd,
    ));

    // Optical device override
    let dev_entry = Entry::new();
    #[cfg(windows)]
    let (dev_placeholder, dev_desc) = (
        "Auto (D:, E:, …)",
        "Leave empty to auto-detect optical drives (e.g. D:, E:).",
    );
    #[cfg(not(windows))]
    let (dev_placeholder, dev_desc) = (
        "Auto (/dev/sr0)",
        "Leave empty to auto-detect /dev/sr0, /dev/dvd, or /dev/cdrom.",
    );
    dev_entry.set_placeholder_text(Some(dev_placeholder));
    dev_entry.set_text(&state.borrow().config.optical_device);
    dev_entry.add_css_class("tv-entry");
    dev_entry.set_size_request(spx(260, initial_scale), -1);
    dev_entry.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Optical Drive Device Path",
        dev_desc,
        &dev_entry,
    ));

    // Real FFT Audio Visualizer toggle
    let viz_switch = Switch::new();
    viz_switch.add_css_class("tv-switch");
    viz_switch.set_active(state.borrow().config.visualizer_enabled);
    viz_switch.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Real FFT Audio Visualizer",
        "Reacts to live system audio (PipeWire/PulseAudio on Linux · WASAPI loopback on Windows).",
        &viz_switch,
    ));

    // Preferred audio language
    let alang_entry = Entry::new();
    alang_entry.set_placeholder_text(Some("eng"));
    alang_entry.set_text(&state.borrow().config.preferred_audio_lang);
    alang_entry.add_css_class("tv-entry");
    alang_entry.set_size_request(spx(140, initial_scale), -1);
    alang_entry.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Preferred Audio Language",
        "ISO 639-2 code passed to mpv (e.g. eng, jpn, spa, fra).",
        &alang_entry,
    ));

    // Preferred subtitle language
    let slang_entry = Entry::new();
    slang_entry.set_placeholder_text(Some("eng (blank = auto)"));
    slang_entry.set_text(&state.borrow().config.preferred_sub_lang);
    slang_entry.add_css_class("tv-entry");
    slang_entry.set_size_request(spx(180, initial_scale), -1);
    slang_entry.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        "Preferred Subtitle Language",
        "ISO 639-2 code passed to mpv (leave blank for default).",
        &slang_entry,
    ));

    // Accent theme
    let accent_opts = StringList::new(&["Cyan Midnight", "Warm Amber", "Retro Emerald"]);
    let accent_dd = DropDown::new(Some(accent_opts), None::<gtk4::Expression>);
    style_tv_dropdown(&accent_dd, spx(260, initial_scale), &ui_scale);
    accent_dd.set_selected(match state.borrow().config.accent_theme.as_str() {
        "amber" => 1,
        "emerald" => 2,
        _ => 0,
    });
    settings_box.append(&make_settings_row(
        "Accent Theme",
        "Select SpinDeck's glow palette (Cyan Midnight, Warm Amber, Retro Emerald).",
        &accent_dd,
    ));

    // Folders section
    let f_hdr = GtkBox::new(Orientation::Horizontal, 12);
    f_hdr.set_margin_top(12);
    let f_lbl = Label::new(Some("LIBRARY FOLDERS"));
    f_lbl.add_css_class("section-heading");
    f_lbl.set_hexpand(true);
    f_lbl.set_halign(Align::Start);
    let settings_add_folder = Button::with_label("+ Add Folder");
    settings_add_folder.add_css_class("settings-btn");
    settings_add_folder.set_valign(Align::Center);
    f_hdr.append(&f_lbl);
    f_hdr.append(&settings_add_folder);
    settings_box.append(&f_hdr);

    let settings_folders_box = GtkBox::new(Orientation::Vertical, spx(12, initial_scale));
    settings_box.append(&settings_folders_box);

    // GitHub Updates row
    let update_btn = Button::with_label("Check for Updates");
    update_btn.add_css_class("settings-btn");
    update_btn.set_valign(Align::Center);
    settings_box.append(&make_settings_row(
        &format!("SpinDeck v{}", crate::updater::CURRENT_VERSION),
        "Check github.com/Not-Montana/SpinDeck for newer releases.",
        &update_btn,
    ));

    let sys_heading = Label::new(Some("SYSTEM CAPABILITIES"));
    sys_heading.add_css_class("section-heading");
    sys_heading.set_halign(Align::Start);
    sys_heading.set_margin_top(12);
    settings_box.append(&sys_heading);

    let settings_status_label = Label::new(Some(""));
    settings_status_label.add_css_class("settings-desc");
    settings_status_label.set_halign(Align::Start);
    settings_status_label.set_wrap(true);
    let status_card = GtkBox::new(Orientation::Vertical, 6);
    status_card.add_css_class("settings-row");
    status_card.append(&settings_status_label);
    settings_box.append(&status_card);

    settings_scroll.set_child(Some(&settings_box));
    stack.add_named(&settings_scroll, Some("settings"));
    stack.add_named(&file_browser.root, Some("filebrowser"));

    let ui = UiRefs {
        window: window.clone(),
        stack: stack.clone(),
        topbar,
        hint_bar,
        back_btn: back_btn.clone(),
        nav_home_btn: nav_home_btn.clone(),
        nav_discs_btn: nav_discs_btn.clone(),
        nav_videos_btn: nav_videos_btn.clone(),
        nav_music_btn: nav_music_btn.clone(),
        nav_settings_btn: nav_settings_btn.clone(),
        pad_icon,
        clock_label,
        toast_revealer,
        osk,
        file_browser,
        toast_label,
        home_disc,
        home_eyebrow,
        home_title,
        home_badge,
        home_subtitle,
        home_play_btn: home_play_btn.clone(),
        home_main_title_btn: home_main_title_btn.clone(),
        home_eject_btn: home_eject_btn.clone(),
        home_shelf_box,
        home_shelf_heading,
        lib_flow,
        lib_heading_label,
        lib_empty_label,
        lib_search: lib_search.clone(),
        #[cfg(not(windows))]
        gl_area: gl_area.clone(),
        #[cfg(windows)]
        video_viewport: video_viewport.clone(),
        #[cfg(windows)]
        osd_window: osd_window.clone(),
        #[cfg(windows)]
        osd_hit_box: osd_hit_box.clone(),
        #[cfg(windows)]
        video_toast_revealer: video_toast_revealer.clone(),
        #[cfg(windows)]
        video_toast_label: video_toast_label.clone(),
        #[cfg(windows)]
        win_video_host: Rc::new(RefCell::new(None)),
        video_top_rev: video_top_rev.clone(),
        video_bot_rev: video_bot_rev.clone(),
        video_title,
        video_sub,
        video_stats_label,
        video_audio_stage,
        video_audio_disc,
        video_audio_title,
        video_audio_sub,
        video_menu_pill,
        video_seek: video_seek.clone(),
        video_pos_label,
        video_dur_label,
        video_play_btn: video_play_btn.clone(),
        video_repeat_btn: video_repeat_btn.clone(),
        video_shuffle_btn: video_shuffle_btn.clone(),
        video_vol_label,
        video_mute_btn: video_mute_btn.clone(),
        video_chapter_label,
        remote_rev: remote_rev.clone(),
        remote_bd_row,
        remote_java_hint,
        tracks_rev: tracks_rev.clone(),
        tracks_root_btn: tracks_root_btn.clone(),
        tracks_chapters_box,
        tracks_audio_box,
        tracks_sub_box,
        audio_disc,
        audio_eyebrow,
        audio_title,
        audio_artist,
        audio_stats_label,
        audio_seek: audio_seek.clone(),
        audio_pos_label,
        audio_dur_label,
        audio_play_btn: audio_play_btn.clone(),
        audio_shuffle_btn: audio_shuffle_btn.clone(),
        audio_repeat_btn: audio_repeat_btn.clone(),
        audio_mute_btn: audio_mute_btn.clone(),
        audio_eject_btn: audio_eject_btn.clone(),
        audio_vol_label,
        audio_tracks_box,
        settings_folders_box,
        settings_status_label,
        state,
        player,
        gamepad,
        visualizer,
        toast_gen,
        last_input_gamepad,
        syncing_seek,
        ui_scale: ui_scale.clone(),
        thumbnails,
        thumb_slots,
    };

    // Initial render of dynamic views
    refresh_home(&ui);
    refresh_library(&ui);
    refresh_settings(&ui);

    // ---- Dynamic Viewport Scaling (fullscreen / resize / 1080p / 1440p / 4K) ----
    {
        let u = ui.clone();
        let css_provider = css_provider.clone();
        let home_box = home_box.clone();
        let hero = hero.clone();
        let hero_btns = hero_btns.clone();
        let shelf_wrap = shelf_wrap.clone();
        let lib_box = lib_box.clone();
        let audio_page = audio_page.clone();
        let audio_left = audio_left.clone();
        let audio_right = audio_right.clone();
        let settings_box = settings_box.clone();
        let dvd_dd = dvd_dd.clone();
        let bd_dd = bd_dd.clone();
        let hw_dd = hw_dd.clone();
        let dev_entry = dev_entry.clone();
        let accent_dd = accent_dd.clone();
        let remote_rev = remote_rev.clone();
        let tracks_rev = tracks_rev.clone();
        let tracks_outer = tracks_outer.clone();

        window.add_tick_callback(move |win, _| {
            sync_win_video_layers(&u);
            let new_scale = compute_ui_scale(win.width(), win.height());
            if (new_scale - u.ui_scale.get()).abs() < 0.001 {
                return glib::ControlFlow::Continue;
            }
            u.ui_scale.set(new_scale);
            // Replace the Display CssProvider AND force every widget in the Stack
            // (including unmapped/hidden tabs) to re-resolve its CSS classes so no
            // page stays stuck at an older scale factor.
            let next_provider = CssProvider::new();
            next_provider.load_from_string(&scale_css(STYLE_CSS, new_scale));
            if let Some(display) = Display::default() {
                let prev = css_provider.replace(next_provider.clone());
                gtk4::style_context_remove_provider_for_display(&display, &prev);
                gtk4::style_context_add_provider_for_display(
                    &display,
                    &next_provider,
                    gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            restyle_subtree(u.stack.upcast_ref::<gtk4::Widget>());
            #[cfg(windows)]
            restyle_subtree(u.osd_window.upcast_ref::<gtk4::Widget>());

            u.topbar.set_spacing(spx(18, new_scale));
            let logo_sz = spx(34, new_scale);
            brand_logo.set_size_request(logo_sz, logo_sz);
            u.hint_bar.set_spacing(spx(24, new_scale));
            u.toast_revealer.set_margin_top(spx(26, new_scale));
            #[cfg(windows)]
            u.video_toast_revealer.set_margin_top(spx(26, new_scale));

            home_box.set_spacing(spx(18, new_scale));
            home_box.set_margin_bottom(spx(18, new_scale));
            hero.set_spacing(spx(32, new_scale));
            hero_btns.set_spacing(spx(12, new_scale));
            hero_btns.set_margin_top(spx(18, new_scale));
            shelf_wrap.set_spacing(spx(12, new_scale));
            shelf_wrap.set_margin_start(spx(46, new_scale));
            shelf_wrap.set_margin_end(spx(46, new_scale));
            shelf_wrap.set_margin_bottom(spx(6, new_scale));
            u.home_shelf_box.set_spacing(spx(16, new_scale));
            u.home_shelf_box.set_margin_top(spx(10, new_scale));
            u.home_shelf_box.set_margin_bottom(spx(14, new_scale));
            u.home_shelf_box.set_margin_start(spx(10, new_scale));
            u.home_shelf_box.set_margin_end(spx(10, new_scale));
            u.home_disc.set_size(spx(300, new_scale));

            lib_box.set_spacing(spx(18, new_scale));
            lib_box.set_margin_start(spx(44, new_scale));
            lib_box.set_margin_end(spx(44, new_scale));
            lib_box.set_margin_top(spx(8, new_scale));
            lib_box.set_margin_bottom(spx(24, new_scale));
            u.lib_flow.set_column_spacing(spx(16, new_scale) as u32);
            u.lib_flow.set_row_spacing(spx(16, new_scale) as u32);
            u.lib_flow.set_margin_top(spx(10, new_scale));
            u.lib_flow.set_margin_bottom(spx(16, new_scale));
            u.lib_flow.set_margin_start(spx(10, new_scale));
            u.lib_flow.set_margin_end(spx(10, new_scale));

            audio_page.set_spacing(spx(34, new_scale));
            audio_page.set_margin_start(spx(44, new_scale));
            audio_page.set_margin_end(spx(44, new_scale));
            audio_page.set_margin_top(spx(8, new_scale));
            audio_page.set_margin_bottom(spx(14, new_scale));
            audio_left.set_spacing(spx(10, new_scale));
            audio_right.set_size_request(spx(420, new_scale), -1);
            u.audio_disc.set_size(spx(250, new_scale));
            u.video_audio_disc.set_size(spx(260, new_scale));

            settings_box.set_spacing(spx(12, new_scale));
            settings_box.set_margin_start(spx(44, new_scale));
            settings_box.set_margin_end(spx(44, new_scale));
            settings_box.set_margin_top(spx(10, new_scale));
            settings_box.set_margin_bottom(spx(30, new_scale));
            u.settings_folders_box.set_spacing(spx(12, new_scale));
            let ctrl_w = spx(260, new_scale);
            dvd_dd.set_size_request(ctrl_w, -1);
            bd_dd.set_size_request(ctrl_w, -1);
            hw_dd.set_size_request(ctrl_w, -1);
            dev_entry.set_size_request(ctrl_w, -1);
            accent_dd.set_size_request(ctrl_w, -1);

            remote_rev.set_margin_end(spx(26, new_scale));
            tracks_rev.set_margin_start(spx(26, new_scale));
            tracks_outer.set_size_request(spx(330, new_scale), spx(440, new_scale));

            refresh_home(&u);
            refresh_library(&u);
            refresh_settings(&u);
            glib::ControlFlow::Continue
        });
    }

    // ---- Video Render Backend Hooks ----
    #[cfg(not(windows))]
    {
        let u = ui.clone();
        gl_area.connect_realize(move |area| {
            area.make_current();
            if let Some(err) = area.error() {
                eprintln!("SpinDeck GLArea realize error: {err}");
                show_toast(&u, "OpenGL context unavailable for video");
                return;
            }
            let native_disp = extract_native_display(&area.display());
            let init_err = {
                let mut p = u.player.borrow_mut();
                if let Some(ref mut mpv) = *p {
                    mpv.init_render_context(native_disp).err()
                } else {
                    None
                }
            };
            if let Some(e) = init_err {
                eprintln!("SpinDeck render context error: {e}");
                show_toast(&u, &format!("Video renderer error: {e}"));
                return;
            }
            // Start any video queued before the GLArea realized (required by libmpv render API)
            let pending = u.state.borrow_mut().pending_video_target.take();
            if let Some((target, cfg)) = pending {
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.load_target(&target, &cfg);
                }
                area.queue_render();
            }
        });
    }
    #[cfg(not(windows))]
    {
        let u = ui.clone();
        let debug_video = std::env::var_os("SPINDECK_DEBUG_VIDEO").is_some();
        let last_render = Cell::new(Instant::now());
        let last_log = Cell::new(Instant::now());
        let max_dt_ms = Cell::new(0.0f64);
        let frames = Cell::new(0u32);
        gl_area.connect_render(move |area, _ctx| {
            area.attach_buffers();
            let scale = area.scale_factor().max(1);
            let w = area.width() * scale;
            let h = area.height() * scale;
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.render_gl(w, h);
                if debug_video {
                    let now = Instant::now();
                    let dt = now.duration_since(last_render.get()).as_secs_f64() * 1000.0;
                    last_render.set(now);
                    if dt < 1000.0 && dt > max_dt_ms.get() {
                        max_dt_ms.set(dt);
                    }
                    frames.set(frames.get() + 1);
                    if now.duration_since(last_log.get()) >= Duration::from_secs(1) {
                        eprintln!(
                            "SpinDeck video: rendered_fps={} max_dt={:.1}ms {}",
                            frames.get(),
                            max_dt_ms.get(),
                            mpv.debug_video_stats()
                        );
                        frames.set(0);
                        max_dt_ms.set(0.0);
                        last_log.set(now);
                    }
                }
            }
            glib::Propagation::Stop
        });
    }
    #[cfg(not(windows))]
    {
        let u = ui.clone();
        gl_area.connect_unrealize(move |area| {
            area.make_current();
            if let Some(ref mut mpv) = *u.player.borrow_mut() {
                mpv.destroy_render_context();
            }
        });
    }
    #[cfg(not(windows))]
    {
        let u = ui.clone();
        gl_area.add_tick_callback(move |area, _| {
            if u.state.borrow().screen == ActiveScreen::Video
                && area.width() > 0
                && area.height() > 0
                && take_frame_dirty()
            {
                area.queue_render();
            }
            glib::ControlFlow::Continue
        });
    }

    #[cfg(windows)]
    {
        let u = ui.clone();
        window.connect_realize(move |win| {
            if u.player.borrow().is_some() {
                return;
            }
            let cfg = u.state.borrow().config.clone();
            let host = crate::win_video::hwnd_from_native(win)
                .and_then(crate::win_video::WinVideoHost::create);
            let mpv_res = if let Some(h) = host {
                let wid = h.video_hwnd as i64;
                *u.win_video_host.borrow_mut() = Some(h);
                MpvPlayer::new_with_wid(&cfg, wid)
            } else {
                MpvPlayer::new(&cfg)
            };
            match mpv_res {
                Ok(p) => {
                    *u.player.borrow_mut() = Some(p);
                }
                Err(e) => {
                    eprintln!("SpinDeck libmpv D3D11 init error: {e}");
                    show_toast(&u, &format!("Video engine error: {e}"));
                    return;
                }
            }
            let pending = u.state.borrow_mut().pending_video_target.take();
            if let Some((target, pcfg)) = pending {
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.load_target(&target, &pcfg);
                }
                sync_win_video_layers(&u);
            }
        });
    }
    #[cfg(windows)]
    {
        let u = ui.clone();
        window.connect_destroy(move |_| {
            u.osd_window.close();
            // Always destroy MpvPlayer before destroying the Win32 child HWND
            u.player.borrow_mut().take();
            u.win_video_host.borrow_mut().take();
        });
    }
    #[cfg(windows)]
    {
        let u = ui.clone();
        osd_window.connect_realize(move |_| {
            sync_win_video_layers(&u);
        });
        let u_tick = ui.clone();
        osd_window.add_tick_callback(move |_, _| {
            sync_win_video_layers(&u_tick);
            glib::ControlFlow::Continue
        });
    }
    #[cfg(windows)]
    {
        let u = ui.clone();
        let osd_keys = EventControllerKey::new();
        osd_keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        osd_keys.connect_key_pressed(move |_, key, _, mods| handle_key_press(&u, key, mods));
        osd_window.add_controller(osd_keys);
    }

    // ---- Direct Mouse Navigation for DVD & Blu-ray Disc Menus ----
    #[cfg(not(windows))]
    attach_video_pointer_controllers(gl_area.upcast_ref::<gtk4::Widget>(), &ui);
    #[cfg(windows)]
    {
        attach_video_pointer_controllers(video_viewport.upcast_ref::<gtk4::Widget>(), &ui);
        attach_video_pointer_controllers(osd_hit_box.upcast_ref::<gtk4::Widget>(), &ui);
    }

    // ---- Wire Home & Navigation Buttons ----
    connect_back(&back_btn, &ui);

    {
        let u = ui.clone();
        home_play_btn.connect_clicked(move |_| {
            let disc = u.state.borrow().disc_info.clone();
            if disc.has_disc() {
                let boot_menu = u.state.borrow().config.boot_to_menu;
                play_disc(&u, disc, boot_menu, None);
            } else {
                rescan_disc(&u, true);
            }
        });
    }
    {
        let u = ui.clone();
        home_main_title_btn.connect_clicked(move |_| {
            let disc = u.state.borrow().disc_info.clone();
            if disc.has_disc() {
                play_disc(&u, disc, false, None);
            }
        });
    }
    {
        let u = ui.clone();
        home_open_iso_btn.connect_clicked(move |_| open_file_dialog(&u));
    }
    {
        let u = ui.clone();
        home_eject_btn.connect_clicked(move |_| do_eject(&u));
    }
    {
        let u = ui.clone();
        audio_eject_btn.connect_clicked(move |_| do_eject(&u));
    }
    {
        let u = ui.clone();
        audio_shuffle_btn.connect_clicked(move |_| toggle_audio_shuffle(&u));
    }
    {
        let u = ui.clone();
        audio_repeat_btn.connect_clicked(move |_| cycle_audio_repeat(&u));
    }
    {
        let u = ui.clone();
        audio_mute_btn.connect_clicked(move |_| {
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.toggle_mute();
            }
        });
    }
    {
        let u = ui.clone();
        nav_home_btn.connect_clicked(move |_| {
            refresh_home(&u);
            navigate_to(&u, ActiveScreen::Home);
        });
    }
    {
        let u = ui.clone();
        nav_discs_btn.connect_clicked(move |_| open_library_with_filter(&u, MediaFilter::Discs));
    }
    {
        let u = ui.clone();
        nav_videos_btn.connect_clicked(move |_| open_library_with_filter(&u, MediaFilter::Videos));
    }
    {
        let u = ui.clone();
        nav_music_btn.connect_clicked(move |_| open_library_with_filter(&u, MediaFilter::Music));
    }
    {
        let u = ui.clone();
        nav_open_btn.connect_clicked(move |_| open_file_dialog(&u));
    }
    {
        let u = ui.clone();
        nav_settings_btn.connect_clicked(move |_| {
            refresh_settings(&u);
            navigate_to(&u, ActiveScreen::Settings);
        });
    }

    // ---- Library Controls ----
    {
        let u = ui.clone();
        lib_search.connect_search_changed(move |entry| {
            u.state.borrow_mut().search = entry.text().to_string();
            refresh_library(&u);
        });
    }
    {
        let u = ui.clone();
        lib_osk_btn.connect_clicked(move |_| {
            let return_btn = u.lib_search.clone();
            u.osk.open_for(
                u.lib_search.clone().upcast::<gtk4::Editable>(),
                "Search library…",
                move || {
                    return_btn.grab_focus();
                },
            );
        });
    }
    {
        let u = ui.clone();
        lib_add_folder_btn.connect_clicked(move |_| open_add_folder_dialog(&u));
    }
    {
        let u = ui.clone();
        lib_add_playlist_btn.connect_clicked(move |_| add_playlist_dialog(&u));
    }
    {
        let u = ui.clone();
        settings_add_folder.connect_clicked(move |_| open_add_folder_dialog(&u));
    }

    // ---- Video Controls ----
    {
        let u = ui.clone();
        video_play_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.toggle_pause();
            }
        });
    }
    {
        let u = ui.clone();
        video_rew_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.seek_relative(-10.0);
            }
        });
    }
    {
        let u = ui.clone();
        video_fwd_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.seek_relative(10.0);
            }
        });
    }
    {
        let u = ui.clone();
        video_prev_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            let has_playlist = u.state.borrow().video_queue.len() > 1;
            if has_playlist {
                play_video_delta(&u, -1);
            } else if let Some(ref mpv) = *u.player.borrow() {
                mpv.prev_chapter();
            }
        });
    }
    {
        let u = ui.clone();
        video_next_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            let has_playlist = u.state.borrow().video_queue.len() > 1;
            if has_playlist {
                play_video_delta(&u, 1);
            } else if let Some(ref mpv) = *u.player.borrow() {
                mpv.next_chapter();
            }
        });
    }
    {
        let u = ui.clone();
        video_repeat_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            cycle_video_repeat(&u);
        });
    }
    {
        let u = ui.clone();
        video_shuffle_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            toggle_video_shuffle(&u);
        });
    }
    {
        let u = ui.clone();
        video_mute_btn.connect_clicked(move |_| {
            u.state.borrow_mut().touch_osd();
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.toggle_mute();
            }
        });
    }
    {
        let u = ui.clone();
        video_menu_btn.connect_clicked(move |_| toggle_tracks_drawer(&u));
    }
    {
        let u = ui.clone();
        tracks_root_btn.connect_clicked(move |_| {
            send_discnav(&u, DiscNavAction::Menu);
            u.tracks_rev.set_reveal_child(false);
            show_toast(&u, "Opening Root Menu");
        });
    }
    {
        let u = ui.clone();
        tracks_title_menu_btn.connect_clicked(move |_| {
            send_discnav(&u, DiscNavAction::TitleMenu);
            u.tracks_rev.set_reveal_child(false);
            show_toast(&u, "Opening Title Menu");
        });
    }
    {
        let u = ui.clone();
        remote_close.connect_clicked(move |_| {
            u.remote_rev.set_reveal_child(false);
            sync_win_video_layers(&u);
        });
    }
    {
        let u = ui.clone();
        tracks_close.connect_clicked(move |_| {
            u.tracks_rev.set_reveal_child(false);
            sync_win_video_layers(&u);
        });
    }

    // Wire Disc Menu Remote Buttons
    bind_discnav(&btn_nav_up, &ui, DiscNavAction::Up);
    bind_discnav(&btn_nav_down, &ui, DiscNavAction::Down);
    bind_discnav(&btn_nav_left, &ui, DiscNavAction::Left);
    bind_discnav(&btn_nav_right, &ui, DiscNavAction::Right);
    bind_discnav(&btn_nav_ok, &ui, DiscNavAction::Select);
    bind_discnav(&btn_menu_root, &ui, DiscNavAction::Menu);
    bind_discnav(&btn_menu_title, &ui, DiscNavAction::TitleMenu);
    bind_discnav(&btn_menu_popup, &ui, DiscNavAction::Popup);
    bind_discnav(&btn_menu_prev, &ui, DiscNavAction::Prev);
    bind_discnav(&btn_menu_audio, &ui, DiscNavAction::AudioMenu);
    bind_discnav(&btn_menu_sub, &ui, DiscNavAction::SubMenu);
    bind_discnav(&btn_menu_angle, &ui, DiscNavAction::AngleMenu);
    bind_discnav(&btn_menu_up, &ui, DiscNavAction::UpMenu);
    bind_discnav(&bd_red, &ui, DiscNavAction::Red);
    bind_discnav(&bd_green, &ui, DiscNavAction::Green);
    bind_discnav(&bd_yellow, &ui, DiscNavAction::Yellow);
    bind_discnav(&bd_blue, &ui, DiscNavAction::Blue);

    // Seek bar changes
    {
        let u = ui.clone();
        video_seek.connect_change_value(move |_, _, value| {
            if !u.syncing_seek.get() {
                u.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.seek_absolute(value);
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let u = ui.clone();
        audio_seek.connect_change_value(move |_, _, value| {
            if !u.syncing_seek.get() {
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.seek_absolute(value);
                }
            }
            glib::Propagation::Proceed
        });
    }

    // Audio controls
    {
        let u = ui.clone();
        audio_play_btn.connect_clicked(move |_| {
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.toggle_pause();
            }
        });
    }
    {
        let u = ui.clone();
        audio_prev_btn.connect_clicked(move |_| play_audio_delta(&u, -1));
    }
    {
        let u = ui.clone();
        audio_next_btn.connect_clicked(move |_| play_audio_delta(&u, 1));
    }

    // ---- Settings Signals ----
    {
        let u = ui.clone();
        boot_switch.connect_state_set(move |_, active| {
            u.state.borrow_mut().config.boot_to_menu = active;
            let cfg = u.state.borrow().config.clone();
            cfg.save();
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.apply_config(&cfg);
            }
            refresh_home(&u);
            glib::Propagation::Proceed
        });
    }
    {
        let u = ui.clone();
        fs_switch.connect_state_set(move |_, active| {
            u.state.borrow_mut().config.fullscreen_on_play = active;
            u.state.borrow().config.save();
            glib::Propagation::Proceed
        });
    }
    {
        let u = ui.clone();
        dvd_dd.connect_selected_notify(move |dd| {
            let val = match dd.selected() {
                1 => "1",
                2 => "2",
                3 => "3",
                4 => "4",
                5 => "5",
                6 => "6",
                7 => "7",
                8 => "8",
                _ => "auto",
            };
            let cfg = {
                let mut st = u.state.borrow_mut();
                st.config.dvd_region = val.to_string();
                st.config.save();
                st.config.clone()
            };
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.apply_config(&cfg);
            }
        });
    }
    {
        let u = ui.clone();
        bd_dd.connect_selected_notify(move |dd| {
            let val = match dd.selected() {
                1 => "a",
                2 => "b",
                3 => "c",
                _ => "auto",
            };
            let cfg = {
                let mut st = u.state.borrow_mut();
                st.config.bluray_region = val.to_string();
                st.config.save();
                st.config.clone()
            };
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.apply_config(&cfg);
            }
        });
    }
    {
        let u = ui.clone();
        hw_dd.connect_selected_notify(move |dd| {
            let val = match dd.selected() {
                1 => "auto-copy",
                2 => "no",
                _ => "auto-safe",
            };
            let cfg = {
                let mut st = u.state.borrow_mut();
                st.config.hwdec = val.to_string();
                st.config.save();
                st.config.clone()
            };
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.apply_config(&cfg);
            }
        });
    }
    {
        let u = ui.clone();
        dev_entry.connect_changed(move |entry| {
            u.state.borrow_mut().config.optical_device = entry.text().trim().to_string();
            u.state.borrow().config.save();
        });
    }
    {
        let u = ui.clone();
        viz_switch.connect_state_set(move |_, active| {
            u.state.borrow_mut().config.visualizer_enabled = active;
            u.state.borrow().config.save();
            if !active {
                u.visualizer.set_active(false);
                u.audio_disc.set_spectrum(Default::default());
            }
            glib::Propagation::Proceed
        });
    }
    {
        let u = ui.clone();
        alang_entry.connect_changed(move |entry| {
            u.state.borrow_mut().config.preferred_audio_lang = entry.text().trim().to_string();
            u.state.borrow().config.save();
        });
    }
    {
        let u = ui.clone();
        slang_entry.connect_changed(move |entry| {
            u.state.borrow_mut().config.preferred_sub_lang = entry.text().trim().to_string();
            u.state.borrow().config.save();
        });
    }
    {
        let u = ui.clone();
        accent_dd.connect_selected_notify(move |dd| {
            let theme = match dd.selected() {
                1 => "amber",
                2 => "emerald",
                _ => "cyan",
            };
            u.state.borrow_mut().config.accent_theme = theme.to_string();
            u.state.borrow().config.save();
            apply_accent_theme(&u, theme);
        });
    }
    apply_accent_theme(&ui, &ui.state.borrow().config.accent_theme);
    {
        let u = ui.clone();
        update_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            btn.set_label("Checking…");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::updater::check_for_updates());
            });
            let u_cb = u.clone();
            let b_cb = btn.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || match rx.try_recv() {
                Ok(crate::updater::UpdateCheck::UpToDate { current }) => {
                    b_cb.set_label("Up to Date");
                    b_cb.set_sensitive(true);
                    show_toast(&u_cb, &format!("SpinDeck v{current} is up to date"));
                    glib::ControlFlow::Break
                }
                Ok(crate::updater::UpdateCheck::Available {
                    latest,
                    page_url,
                    asset_url,
                    asset_name,
                }) => {
                    b_cb.set_label(&format!("Update to {latest}"));
                    b_cb.set_sensitive(true);
                    show_update_prompt(&u_cb, latest, asset_url, asset_name, page_url);
                    glib::ControlFlow::Break
                }
                Ok(crate::updater::UpdateCheck::Error(err)) => {
                    b_cb.set_label("Check for Updates");
                    b_cb.set_sensitive(true);
                    show_toast(&u_cb, &err);
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    b_cb.set_label("Check for Updates");
                    b_cb.set_sensitive(true);
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // ---- 10-Foot Remote / Keyboard Controller ----
    {
        let u = ui.clone();
        let keys = EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| handle_key_press(&u, key, mods));
        window.add_controller(keys);
    }

    // Restore mouse cursor whenever the mouse moves noticeably in the window.
    {
        let u = ui.clone();
        let win_motion = EventControllerMotion::new();
        win_motion.connect_motion(move |_, x, y| {
            let moved = {
                let mut st = u.state.borrow_mut();
                match st.last_pointer_pos {
                    Some((lx, ly)) if (x - lx).abs() < 3.0 && (y - ly).abs() < 3.0 => false,
                    _ => {
                        st.last_pointer_pos = Some((x, y));
                        true
                    }
                }
            };
            if moved {
                show_cursor(&u);
            }
        });
        root_overlay.add_controller(win_motion);
    }

    // ---- Steam Controller / Gamepad Poll (25ms, zero Steam dependency) ----
    {
        let u = ui.clone();
        glib::timeout_add_local(Duration::from_millis(25), move || {
            poll_gamepad(&u);
            glib::ControlFlow::Continue
        });
    }

    // ---- Periodic Playback Poll (120ms) ----
    {
        let u = ui.clone();
        glib::timeout_add_local(Duration::from_millis(120), move || {
            poll_player(&u);
            glib::ControlFlow::Continue
        });
    }

    // ---- Periodic Clock & Optical Disc Watcher (3s) ----
    {
        let u = ui.clone();
        glib::timeout_add_local(Duration::from_secs(3), move || {
            u.clock_label.set_text(&current_clock_string());
            if u.state.borrow().screen == ActiveScreen::Home {
                rescan_disc(&u, false);
                let pruned = {
                    let mut st = u.state.borrow_mut();
                    let changed = st.config.prune_missing_recents();
                    if changed {
                        st.config.save();
                    }
                    changed
                };
                if pruned {
                    refresh_home(&u);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    if snapshot.as_ref().map(|r| r.page.ends_with("-fs")).unwrap_or(false) {
        window.fullscreen();
    } else if snapshot.is_some() {
        window.set_default_size(1920, 1080);
    } else {
        window.fullscreen();
    }
    window.present();

    // Auto-check GitHub Releases silently 1.5s after launch (skipped for --snapshot)
    if snapshot.is_none() {
        let u_upd = ui.clone();
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::updater::check_for_updates());
            });
            let u_cb = u_upd.clone();
            glib::timeout_add_local(Duration::from_millis(150), move || match rx.try_recv() {
                Ok(crate::updater::UpdateCheck::Available {
                    latest,
                    page_url,
                    asset_url,
                    asset_name,
                }) => {
                    show_update_prompt(&u_cb, latest, asset_url, asset_name, page_url);
                    glib::ControlFlow::Break
                }
                Ok(_) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            });
        });
    }
    if let Some(req) = snapshot {
        let page = req.page.strip_suffix("-fs").unwrap_or(&req.page);
        match page.to_ascii_lowercase().as_str() {
            "settings-after-home" => {
                // Simulate a real user: start on Home, let fullscreen settle, THEN click Settings.
                let u_nav = ui.clone();
                glib::timeout_add_local_once(Duration::from_millis(250), move || {
                    refresh_settings(&u_nav);
                    navigate_to(&u_nav, ActiveScreen::Settings);
                });
            }
            "settings" | "settings-bottom" => {
                refresh_settings(&ui);
                navigate_to(&ui, ActiveScreen::Settings);
                if page.eq_ignore_ascii_case("settings-bottom") {
                    let s = settings_scroll.clone();
                    glib::timeout_add_local_once(Duration::from_millis(200), move || {
                        let adj = s.vadjustment();
                        adj.set_value((adj.upper() - adj.page_size()).max(0.0));
                    });
                }
            }
            "discs" => {
                ui.state.borrow_mut().filter = MediaFilter::Discs;
                refresh_library(&ui);
                navigate_to(&ui, ActiveScreen::Library);
            }
            "videos" => {
                ui.state.borrow_mut().filter = MediaFilter::Videos;
                refresh_library(&ui);
                navigate_to(&ui, ActiveScreen::Library);
            }
            "music" => {
                ui.state.borrow_mut().filter = MediaFilter::Music;
                refresh_library(&ui);
                navigate_to(&ui, ActiveScreen::Library);
            }
            "library" => {
                ui.state.borrow_mut().filter = MediaFilter::All;
                refresh_library(&ui);
                navigate_to(&ui, ActiveScreen::Library);
            }
            "audio" => {
                navigate_to(&ui, ActiveScreen::Audio);
            }
            _ => {
                refresh_home(&ui);
                navigate_to(&ui, ActiveScreen::Home);
            }
        }
        let u = ui.clone();
        glib::timeout_add_local_once(Duration::from_millis(500), move || {
            let win = &u.window;
            let w = win.width().max(1);
            let h = win.height().max(1);
            let paintable = gtk4::WidgetPaintable::new(Some(win));
            let snap = gtk4::Snapshot::new();
            paintable.snapshot(&snap, w as f64, h as f64);
            if let Some(node) = snap.to_node() {
                if let Some(renderer) = win.renderer() {
                    let bounds = gtk4::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
                    let tex = renderer.render_texture(&node, Some(&bounds));
                    match tex.save_to_png(&req.out_path) {
                        Ok(()) => println!("Saved snapshot to {}", req.out_path.display()),
                        Err(e) => eprintln!("Snapshot save error: {e}"),
                    }
                } else {
                    eprintln!("Snapshot error: window has no GSK renderer");
                }
            } else {
                eprintln!("Snapshot error: empty render node");
            }
            win.close();
        });
        return;
    }
    if let Some(path) = initial_path {
        if path.exists() {
            let boot_menu = ui.state.borrow().config.boot_to_menu;
            let target = build_path_target(&path, None, boot_menu);
            if target.is_audio_only {
                start_audio_queue(
                    &ui,
                    vec![QueueEntry {
                        title: target.title.clone(),
                        subtitle: target.subtitle.clone(),
                        duration_secs: 0.0,
                        target,
                    }],
                    0,
                    DiscVisualTheme::LocalAudio,
                );
            } else {
                start_video_target(&ui, target);
            }
        } else {
            show_toast(&ui, &format!("Path not found: {}", path.display()));
            home_play_btn.grab_focus();
        }
    } else {
        home_play_btn.grab_focus();
    }
}

fn handle_key_press(ui: &UiRefs, key: Key, mods: gtk4::gdk::ModifierType) -> glib::Propagation {
    let ctrl = mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK);
    let shift = mods.contains(gtk4::gdk::ModifierType::SHIFT_MASK);

    if ctrl && (key == Key::q || key == Key::Q) {
        ui.window.close();
        return glib::Propagation::Stop;
    }

    let focused_is_entry = gtk4::prelude::GtkWindowExt::focus(&ui.window)
        .map(|w| w.is::<Entry>() || w.is::<SearchEntry>())
        .unwrap_or(false);

    if key == Key::F11 && !focused_is_entry {
        toggle_fullscreen(&ui.window);
        return glib::Propagation::Stop;
    }

    if ui.state.borrow().screen == ActiveScreen::FileBrowser {
        if key == Key::Escape {
            ui.file_browser.cancel();
            return glib::Propagation::Stop;
        }
        if key == Key::BackSpace {
            ui.file_browser.go_back();
            return glib::Propagation::Stop;
        }
        return glib::Propagation::Proceed;
    }

    if ui.osk.is_open() {
        let _ = ui.osk.handle_key(key);
        return glib::Propagation::Stop;
    }

    if focused_is_entry && key != Key::Escape && key != Key::Up {
        return glib::Propagation::Proceed;
    }

    let (screen, menu_active) = {
        let st = ui.state.borrow();
        (st.screen, st.disc_menu_active)
    };

    if screen == ActiveScreen::Video {
        let remote_open = ui.remote_rev.reveals_child();
        let tracks_open = ui.tracks_rev.reveals_child();
        let osd_open = ui.video_top_rev.reveals_child() || ui.video_bot_rev.reveals_child();
        if (osd_open || remote_open || tracks_open) && !matches!(key, Key::o | Key::O | Key::Escape) {
            ui.state.borrow_mut().touch_osd();
        }

        match key {
            Key::m | Key::M => {
                if shift {
                    send_discnav(ui, DiscNavAction::Menu);
                    show_toast(ui, "Opening Disc Root Menu");
                } else {
                    toggle_remote_drawer(ui);
                }
                return glib::Propagation::Stop;
            }
            Key::t | Key::T => {
                toggle_tracks_drawer(ui);
                return glib::Propagation::Stop;
            }
            Key::o | Key::O => {
                let any_visible = ui.video_top_rev.reveals_child()
                    || ui.video_bot_rev.reveals_child()
                    || ui.tracks_rev.reveals_child()
                    || ui.remote_rev.reveals_child();
                let next = !any_visible;
                ui.state.borrow_mut().osd_pinned = next;
                if next {
                    show_video_osd(ui, true);
                } else {
                    ui.state.borrow_mut().touch_osd();
                    ui.video_top_rev.set_reveal_child(false);
                    ui.video_bot_rev.set_reveal_child(false);
                    ui.tracks_rev.set_reveal_child(false);
                    ui.remote_rev.set_reveal_child(false);
                    gtk4::prelude::GtkWindowExt::set_focus(&ui.window, None::<&gtk4::Widget>);
                    sync_win_video_layers(ui);
                    hide_cursor(ui);
                }
                return glib::Propagation::Stop;
            }
            Key::a | Key::A => {
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.cycle_audio();
                    show_toast(ui, "Switched audio track");
                }
                return glib::Propagation::Stop;
            }
            Key::s | Key::S => {
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.cycle_sub();
                    show_toast(ui, "Switched subtitle track");
                }
                return glib::Propagation::Stop;
            }
            Key::r | Key::R => {
                cycle_video_repeat(ui);
                return glib::Propagation::Stop;
            }
            Key::slash if screen == ActiveScreen::Library => {
            ui.lib_search.grab_focus();
            return glib::Propagation::Stop;
        }
        Key::e | Key::E => {
                do_eject(ui);
                return glib::Propagation::Stop;
            }
            Key::Escape => {
                if tracks_open {
                    ui.tracks_rev.set_reveal_child(false);
                    sync_win_video_layers(ui);
                    return glib::Propagation::Stop;
                }
                if remote_open {
                    ui.remote_rev.set_reveal_child(false);
                    sync_win_video_layers(ui);
                    return glib::Propagation::Stop;
                }
                if menu_active {
                    send_discnav(ui, DiscNavAction::Prev);
                    show_toast(ui, "Return (press Back button to exit disc)");
                    return glib::Propagation::Stop;
                }
                go_back(ui);
                return glib::Propagation::Stop;
            }
            _ => {}
        }

        // If a drawer is open, let GTK arrow navigation work inside the drawer
        if tracks_open || remote_open {
            return glib::Propagation::Proceed;
        }

        // TRUE INTERACTIVE DISC MENU KEY ROUTING:
        // When mpv reports disc-menu-active=true, D-pad arrows & Enter navigate the actual DVD/Blu-ray menu!
        if menu_active {
            match key {
                Key::Up => {
                    send_discnav(ui, DiscNavAction::Up);
                    return glib::Propagation::Stop;
                }
                Key::Down => {
                    send_discnav(ui, DiscNavAction::Down);
                    return glib::Propagation::Stop;
                }
                Key::Left => {
                    send_discnav(ui, DiscNavAction::Left);
                    return glib::Propagation::Stop;
                }
                Key::Right => {
                    send_discnav(ui, DiscNavAction::Right);
                    return glib::Propagation::Stop;
                }
                Key::Return | Key::KP_Enter | Key::space => {
                    send_discnav(ui, DiscNavAction::Select);
                    return glib::Propagation::Stop;
                }
                Key::BackSpace => {
                    send_discnav(ui, DiscNavAction::Prev);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        } else {
            // Normal video playback shortcuts
            match key {
                Key::space => {
                    let was_visible = ui.video_bot_rev.reveals_child();
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.toggle_pause();
                    }
                    show_video_osd(ui, !was_visible);
                    return glib::Propagation::Stop;
                }
                Key::Left => {
                    ui.state.borrow_mut().touch_osd();
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.seek_relative(-10.0);
                    }
                    return glib::Propagation::Stop;
                }
                Key::Right => {
                    ui.state.borrow_mut().touch_osd();
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.seek_relative(10.0);
                    }
                    return glib::Propagation::Stop;
                }
                Key::Up | Key::plus | Key::equal => {
                    adjust_volume(ui, 5.0);
                    return glib::Propagation::Stop;
                }
                Key::Down | Key::minus => {
                    adjust_volume(ui, -5.0);
                    return glib::Propagation::Stop;
                }
                Key::n | Key::N | Key::Page_Down => {
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.next_chapter();
                    }
                    return glib::Propagation::Stop;
                }
                Key::p | Key::P | Key::Page_Up => {
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.prev_chapter();
                    }
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        return glib::Propagation::Proceed;
    }

    // Non-video screens
    match key {
        Key::Up => {
            move_ui_focus(ui, PadDir::Up);
            return glib::Propagation::Stop;
        }
        Key::Return | Key::KP_Enter => {
            activate_focused_widget(ui);
            return glib::Propagation::Stop;
        }
        Key::Escape => {
            if screen != ActiveScreen::Home {
                go_back(ui);
            } else {
                show_exit_prompt(ui);
            }
            return glib::Propagation::Stop;
        }
        Key::slash if screen == ActiveScreen::Library => {
            ui.lib_search.grab_focus();
            return glib::Propagation::Stop;
        }
        Key::e | Key::E => {
            do_eject(ui);
            return glib::Propagation::Stop;
        }
        Key::Delete if screen == ActiveScreen::Library => {
            remove_focused_library_item(ui);
            return glib::Propagation::Stop;
        }
        Key::space if screen == ActiveScreen::Audio => {
            if let Some(ref mpv) = *ui.player.borrow() {
                mpv.toggle_pause();
                return glib::Propagation::Stop;
            }
        }
        Key::n | Key::N if screen == ActiveScreen::Audio => {
            play_audio_delta(ui, 1);
            return glib::Propagation::Stop;
        }
        Key::p | Key::P if screen == ActiveScreen::Audio => {
            play_audio_delta(ui, -1);
            return glib::Propagation::Stop;
        }
        Key::r | Key::R if screen == ActiveScreen::Audio => {
            cycle_audio_repeat(ui);
            return glib::Propagation::Stop;
        }
        Key::s | Key::S if screen == ActiveScreen::Audio => {
            toggle_audio_shuffle(ui);
            return glib::Propagation::Stop;
        }
        Key::plus | Key::equal => {
            adjust_volume(ui, 5.0);
            return glib::Propagation::Stop;
        }
        Key::minus => {
            adjust_volume(ui, -5.0);
            return glib::Propagation::Stop;
        }
        _ => {}
    }

    glib::Propagation::Proceed
}

fn bind_discnav(btn: &Button, ui: &UiRefs, action: DiscNavAction) {
    let u = ui.clone();
    btn.connect_clicked(move |_| {
        send_discnav(&u, action);
    });
}

fn send_discnav(ui: &UiRefs, action: DiscNavAction) {
    ui.state.borrow_mut().touch_osd();
    if let Some(ref mpv) = *ui.player.borrow() {
        mpv.discnav(action);
    }
}

fn focus_audio_play_btn(ui: &UiRefs) {
    ui.audio_play_btn.grab_focus();
    let btn = ui.audio_play_btn.clone();
    let state = ui.state.clone();
    glib::idle_add_local_once(move || {
        if state.borrow().screen == ActiveScreen::Audio {
            btn.grab_focus();
        }
    });
}

fn focus_video_play_btn(ui: &UiRefs) {
    ui.video_play_btn.grab_focus();
    let btn = ui.video_play_btn.clone();
    let top_rev = ui.video_top_rev.clone();
    let bot_rev = ui.video_bot_rev.clone();
    glib::idle_add_local_once(move || {
        if top_rev.reveals_child() || bot_rev.reveals_child() {
            btn.grab_focus();
        }
    });
}

fn show_video_osd(ui: &UiRefs, focus_play: bool) {
    ui.state.borrow_mut().touch_osd();
    ui.video_top_rev.set_reveal_child(true);
    ui.video_bot_rev.set_reveal_child(true);
    sync_win_video_layers(ui);
    if focus_play {
        focus_video_play_btn(ui);
    }
}

fn toggle_video_osd(ui: &UiRefs) {
    let any_visible = ui.video_top_rev.reveals_child()
        || ui.video_bot_rev.reveals_child()
        || ui.tracks_rev.reveals_child()
        || ui.remote_rev.reveals_child();
    let next = !any_visible;
    ui.state.borrow_mut().osd_pinned = false;
    if next {
        show_video_osd(ui, true);
    } else {
        ui.state.borrow_mut().touch_osd();
        ui.video_top_rev.set_reveal_child(false);
        ui.video_bot_rev.set_reveal_child(false);
        ui.tracks_rev.set_reveal_child(false);
        ui.remote_rev.set_reveal_child(false);
        gtk4::prelude::GtkWindowExt::set_focus(&ui.window, None::<&gtk4::Widget>);
        sync_win_video_layers(ui);
        hide_cursor(ui);
    }
}

fn toggle_remote_drawer(ui: &UiRefs) {
    toggle_tracks_drawer(ui);
}

fn toggle_tracks_drawer(ui: &UiRefs) {
    let show = !ui.tracks_rev.reveals_child();
    if show {
        ui.remote_rev.set_reveal_child(false);
        ui.video_top_rev.set_reveal_child(true);
        ui.video_bot_rev.set_reveal_child(true);
    }
    ui.tracks_rev.set_reveal_child(show);
    ui.state.borrow_mut().touch_osd();
    sync_win_video_layers(ui);
    if show {
        ui.tracks_root_btn.grab_focus();
    }
}

fn adjust_volume(ui: &UiRefs, delta: f64) {
    let new_vol = {
        let mut st = ui.state.borrow_mut();
        st.config.volume = (st.config.volume + delta).clamp(0.0, 150.0);
        st.config.save();
        st.config.volume
    };
    if let Some(ref mpv) = *ui.player.borrow() {
        mpv.set_volume(new_vol);
    }
    let label = format!("{new_vol:.0}%");
    ui.video_vol_label.set_text(&label);
    ui.audio_vol_label.set_text(&label);
    show_toast(ui, &format!("Volume {label}"));
}

fn toggle_fullscreen(window: &ApplicationWindow) {
    if window.is_fullscreen() {
        window.unfullscreen();
    } else {
        window.fullscreen();
    }
}

fn connect_back(btn: &Button, ui: &UiRefs) {
    let u = ui.clone();
    btn.connect_clicked(move |_| go_back(&u));
}

fn navigate_to(ui: &UiRefs, screen: ActiveScreen) {
    {
        let mut st = ui.state.borrow_mut();
        if st.screen != screen && matches!(st.screen, ActiveScreen::Home | ActiveScreen::Library) {
            st.prev_screen = st.screen;
        }
        st.screen = screen;
        st.touch_osd();
    }

    let is_video = screen == ActiveScreen::Video;
    let is_full = is_video || screen == ActiveScreen::FileBrowser;
    ui.topbar.set_visible(!is_full);
    ui.hint_bar.set_visible(!is_full);
    ui.back_btn.set_visible(!matches!(
        screen,
        ActiveScreen::Home | ActiveScreen::Video | ActiveScreen::Audio | ActiveScreen::FileBrowser
    ));

    // Highlight active Midnight Console OS top nav pill
    let cur_filter = ui.state.borrow().filter;
    for btn in [
        &ui.nav_home_btn,
        &ui.nav_discs_btn,
        &ui.nav_videos_btn,
        &ui.nav_music_btn,
        &ui.nav_settings_btn,
    ] {
        btn.remove_css_class("nav-pill-active");
    }
    match screen {
        ActiveScreen::Home => ui.nav_home_btn.add_css_class("nav-pill-active"),
        ActiveScreen::Settings => ui.nav_settings_btn.add_css_class("nav-pill-active"),
        ActiveScreen::Library => match cur_filter {
            MediaFilter::Videos => ui.nav_videos_btn.add_css_class("nav-pill-active"),
            MediaFilter::Music => ui.nav_music_btn.add_css_class("nav-pill-active"),
            _ => ui.nav_discs_btn.add_css_class("nav-pill-active"),
        },
        ActiveScreen::Audio => ui.nav_music_btn.add_css_class("nav-pill-active"),
        ActiveScreen::Video | ActiveScreen::FileBrowser => {}
    }

    if is_video {
        ui.video_top_rev.set_reveal_child(true);
        ui.video_bot_rev.set_reveal_child(true);
        ui.remote_rev.set_reveal_child(false);
        ui.tracks_rev.set_reveal_child(false);
    }

    let name = match screen {
        ActiveScreen::Home => "home",
        ActiveScreen::Library => "library",
        ActiveScreen::Video => "video",
        ActiveScreen::Audio => "audio",
        ActiveScreen::Settings => "settings",
        ActiveScreen::FileBrowser => "filebrowser",
    };
    ui.stack.set_visible_child_name(name);
    sync_win_video_layers(ui);
    if is_video {
        focus_video_play_btn(ui);
    } else if screen == ActiveScreen::Audio {
        focus_audio_play_btn(ui);
    } else if screen == ActiveScreen::FileBrowser {
        ui.file_browser.focus_first();
    } else if matches!(
        screen,
        ActiveScreen::Home | ActiveScreen::Library | ActiveScreen::Settings
    ) {
        focus_tab_content(ui);
    }
}

fn go_back(ui: &UiRefs) {
    let (screen, prev) = {
        let st = ui.state.borrow();
        (st.screen, st.prev_screen)
    };
    if matches!(screen, ActiveScreen::Video | ActiveScreen::Audio) {
        if screen == ActiveScreen::Video {
            if let Some(ref mpv) = *ui.player.borrow() {
                let snap = mpv.poll_snapshot();
                let mut st = ui.state.borrow_mut();
                if let Some(ref target) = st.current_target.clone() {
                    if !target.is_audio_only && !target.use_disc_menu && snap.duration > 60.0 {
                        st.config.set_resume(&target.url, snap.position, snap.duration);
                        st.config.save();
                    }
                }
            }
        }
        ui.visualizer.set_active(false);
        if let Some(ref mpv) = *ui.player.borrow() {
            mpv.stop();
        }
        ui.audio_disc.set_spinning(false);
        ui.state.borrow_mut().disc_menu_active = false;
        ui.state.borrow_mut().osd_pinned = false;
        ui.state.borrow_mut().pending_video_target = None;
        ui.state.borrow_mut().video_queue.clear();
        ui.state.borrow_mut().video_index = 0;
        ui.state.borrow_mut().video_eof_handled = false;
        ui.video_shuffle_btn.set_visible(false);
        let target = if prev == ActiveScreen::Library {
            ActiveScreen::Library
        } else {
            ActiveScreen::Home
        };
        navigate_to(ui, target);
        refresh_home(ui);
    } else {
        navigate_to(ui, ActiveScreen::Home);
        refresh_home(ui);
    }
}

fn open_library_with_filter(ui: &UiRefs, filter: MediaFilter) {
    {
        let mut st = ui.state.borrow_mut();
        st.filter = filter;
        st.media_items = scan_folders(&st.config.folders);
    }
    refresh_library(ui);
    navigate_to(ui, ActiveScreen::Library);
}

fn play_disc(ui: &UiRefs, disc: DiscInfo, boot_to_menu: bool, track: Option<u8>) {
    let Some(target) = build_disc_target(&disc, boot_to_menu, track) else {
        show_toast(ui, "No playable optical disc found in drive");
        return;
    };

    if disc.kind == DiscKind::AudioCd {
        let queue: Vec<QueueEntry> = if disc.tracks.is_empty() {
            vec![QueueEntry {
                title: disc.title.clone(),
                subtitle: disc.artist.clone(),
                duration_secs: 0.0,
                target: target.clone(),
            }]
        } else {
            disc.tracks
                .iter()
                .map(|t| QueueEntry {
                    title: format!("{:02}. {}", t.number, t.title),
                    subtitle: t.performer.clone(),
                    duration_secs: t.duration_secs,
                    target: build_disc_target(&disc, false, Some(t.number))
                        .unwrap_or_else(|| target.clone()),
                })
                .collect()
        };
        let start_idx = track
            .and_then(|num| disc.tracks.iter().position(|t| t.number == num))
            .unwrap_or(0);
        start_audio_queue(ui, queue, start_idx, DiscVisualTheme::AudioCd);
    } else {
        start_video_target(ui, target);
    }
}

fn play_local_item(ui: &UiRefs, item: &MediaItem) {
    let boot_menu = ui.state.borrow().config.boot_to_menu;
    let target = build_path_target(&item.path, Some(&item.title), boot_menu);

    {
        let mut st = ui.state.borrow_mut();
        st.config.add_recent(RecentItem {
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
            path: item.path.to_string_lossy().to_string(),
            kind: item.kind.to_recent_kind(),
            timestamp: AppState::now_secs(),
        });
        st.config.save();
    }

    if item.kind == MediaKind::Audio {
        // Queue sibling audio tracks in the same view for seamless album playback
        let audio_items: Vec<MediaItem> = {
            let st = ui.state.borrow();
            st.media_items
                .iter()
                .filter(|m| m.kind == MediaKind::Audio)
                .cloned()
                .collect()
        };
        let queue: Vec<QueueEntry> = audio_items
            .iter()
            .map(|m| QueueEntry {
                title: m.title.clone(),
                subtitle: m.subtitle.clone(),
                duration_secs: 0.0,
                target: build_path_target(&m.path, Some(&m.title), false),
            })
            .collect();
        let idx = audio_items
            .iter()
            .position(|m| m.path == item.path)
            .unwrap_or(0);
        start_audio_queue(ui, queue, idx, DiscVisualTheme::LocalAudio);
    } else {
        start_video_target(ui, target);
    }
}

fn start_video_target(ui: &UiRefs, target: PlaybackTarget) {
    let (cfg, has_java) = {
        let mut st = ui.state.borrow_mut();
        st.current_target = Some(target.clone());
        st.last_chapter_count = -1;
        st.last_track_count = -1;
        st.last_audio_count = usize::MAX;
        st.last_sub_count = usize::MAX;
        st.disc_menu_active = false;
        st.video_eof_handled = false;
        st.touch_osd();
        (st.config.clone(), st.has_java)
    };

    ui.video_title.set_text(&target.title);
    ui.video_sub.set_text(&target.subtitle);
    ui.video_menu_pill.set_visible(false);

    let is_playlist = ui.state.borrow().video_queue.len() > 1;
    ui.video_shuffle_btn.set_visible(is_playlist);

    if target.is_audio_only {
        ui.video_audio_title.set_text(&target.title);
        ui.video_audio_sub.set_text(&target.subtitle);
        let theme = if target.disc_kind == Some(DiscKind::AudioCd) {
            DiscVisualTheme::AudioCd
        } else {
            DiscVisualTheme::LocalAudio
        };
        ui.video_audio_disc.set_theme(theme);
        ui.video_audio_disc.set_spinning(true);
        ui.video_audio_stage.set_visible(true);
    } else {
        ui.video_audio_disc.set_spinning(false);
        ui.video_audio_stage.set_visible(false);
    }

    let is_bd = target.disc_kind == Some(DiscKind::BluRay);
    ui.remote_bd_row.set_visible(is_bd);
    if is_bd && !has_java {
        ui.remote_java_hint.set_text("HDMV menus ready. Install a Java JRE for BD-J disc menus.");
        ui.remote_java_hint.set_visible(true);
    } else {
        ui.remote_java_hint.set_visible(false);
    }

    #[cfg(not(windows))]
    if ui.player.borrow().is_none() {
        show_toast(ui, "libmpv is unavailable");
        return;
    }

    // Navigate to Video FIRST so GTK4 realizes the viewport/window and initializes libmpv
    // before loadfile starts.
    navigate_to(ui, ActiveScreen::Video);
    // Hide the OSD 1 second after video playback starts
    ui.state.borrow_mut().touch_osd_for(Duration::from_secs(1));
    if cfg.fullscreen_on_play && !ui.window.is_fullscreen() {
        ui.window.fullscreen();
    }

    let has_ctx = ui
        .player
        .borrow()
        .as_ref()
        .map(|m| m.has_render_context())
        .unwrap_or(false);

    if has_ctx {
        if let Some(ref mpv) = *ui.player.borrow() {
            mpv.load_target(&target, &cfg);
        }
        #[cfg(not(windows))]
        ui.gl_area.queue_render();
        sync_win_video_layers(ui);
    } else {
        ui.state.borrow_mut().pending_video_target = Some((target.clone(), cfg.clone()));
        #[cfg(not(windows))]
        ui.gl_area.realize();
    }

    if target.use_disc_menu {
        show_toast(ui, "Loading disc menu · Press M for remote");
    } else if !target.is_audio_only {
        if let Some(pos) = cfg.resume_for(&target.url) {
            show_toast(ui, &format!("Resuming from {}", format_time(pos)));
        }
    }
}

fn start_audio_queue(ui: &UiRefs, queue: Vec<QueueEntry>, index: usize, theme: DiscVisualTheme) {
    if queue.is_empty() {
        return;
    }
    let idx = index.min(queue.len() - 1);
    let entry = queue[idx].clone();
    let cfg = {
        let mut st = ui.state.borrow_mut();
        st.audio_queue = queue;
        st.audio_index = idx;
        st.audio_eof_handled = false;
        st.current_target = Some(entry.target.clone());
        st.config.clone()
    };

    ui.audio_disc.set_theme(theme);
    ui.audio_disc.set_spinning(true);
    let is_disc = entry.target.disc_kind == Some(DiscKind::AudioCd);
    ui.audio_eyebrow.set_text(if is_disc {
        "AUDIO CD · CD-DA"
    } else {
        "NOW PLAYING · AUDIO"
    });
    ui.audio_eject_btn.set_visible(is_disc);
    if is_disc {
        let pref = ui.state.borrow().config.optical_device.clone();
        update_tray_buttons(ui, is_tray_open(&pref).unwrap_or(false));
    }
    ui.audio_title.set_text(&entry.title);
    ui.audio_artist.set_text(&entry.subtitle);

    if let Some(ref mpv) = *ui.player.borrow() {
        mpv.load_target(&entry.target, &cfg);
    } else {
        ui.state.borrow_mut().pending_video_target = Some((entry.target.clone(), cfg.clone()));
    }
    let already_in_audio = ui.state.borrow().screen == ActiveScreen::Audio;
    refresh_audio_track_list(ui);
    if !already_in_audio {
        navigate_to(ui, ActiveScreen::Audio);
    }
}

fn toggle_audio_shuffle(ui: &UiRefs) {
    let enabled = {
        let mut st = ui.state.borrow_mut();
        st.audio_shuffle = !st.audio_shuffle;
        st.audio_shuffle
    };
    if enabled {
        ui.audio_shuffle_btn.add_css_class("tv-btn-primary");
        show_toast(ui, "Shuffle: On");
    } else {
        ui.audio_shuffle_btn.remove_css_class("tv-btn-primary");
        show_toast(ui, "Shuffle: Off");
    }
}

fn toggle_video_shuffle(ui: &UiRefs) {
    let enabled = {
        let mut st = ui.state.borrow_mut();
        st.video_shuffle = !st.video_shuffle;
        st.video_shuffle
    };
    if enabled {
        ui.video_shuffle_btn.add_css_class("osd-btn-accent");
        show_toast(ui, "Shuffle: On");
    } else {
        ui.video_shuffle_btn.remove_css_class("osd-btn-accent");
        show_toast(ui, "Shuffle: Off");
    }
}

fn cycle_video_repeat(ui: &UiRefs) {
    let mode = {
        let mut st = ui.state.borrow_mut();
        st.video_repeat = st.video_repeat.next();
        st.video_repeat
    };
    ui.video_repeat_btn.set_label(mode.label());
    if mode == RepeatMode::Off {
        ui.video_repeat_btn.remove_css_class("osd-btn-accent");
    } else {
        ui.video_repeat_btn.add_css_class("osd-btn-accent");
    }
    show_toast(ui, mode.toast());
}

fn start_video_playlist(ui: &UiRefs, queue: Vec<QueueEntry>, index: usize) {
    if queue.is_empty() {
        return;
    }
    let idx = index.min(queue.len() - 1);
    let target = queue[idx].target.clone();
    {
        let mut st = ui.state.borrow_mut();
        st.video_queue = queue;
        st.video_index = idx;
        st.video_eof_handled = false;
    }
    start_video_target(ui, target);
}

fn play_video_delta(ui: &UiRefs, delta: isize) {
    let (len, cur, shuffle, queue) = {
        let st = ui.state.borrow();
        (
            st.video_queue.len(),
            st.video_index,
            st.video_shuffle,
            st.video_queue.clone(),
        )
    };
    if len == 0 {
        return;
    }
    let next = if shuffle && len > 1 {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
            .unwrap_or(1);
        pick_shuffle_index(len, cur, seed)
    } else {
        (cur as isize + delta).rem_euclid(len as isize) as usize
    };
    start_video_playlist(ui, queue, next);
}

fn cycle_audio_repeat(ui: &UiRefs) {
    let mode = {
        let mut st = ui.state.borrow_mut();
        st.audio_repeat = st.audio_repeat.next();
        st.audio_repeat
    };
    ui.audio_repeat_btn.set_label(mode.label());
    if mode == RepeatMode::Off {
        ui.audio_repeat_btn.remove_css_class("tv-btn-primary");
    } else {
        ui.audio_repeat_btn.add_css_class("tv-btn-primary");
    }
    show_toast(ui, mode.toast());
}

fn update_tray_buttons(ui: &UiRefs, tray_open: bool) {
    if tray_open {
        ui.home_eject_btn.set_label("⏬  Close Tray");
        ui.audio_eject_btn.set_label("⏬");
        ui.audio_eject_btn.set_tooltip_text(Some("Close disc tray"));
    } else {
        ui.home_eject_btn.set_label("⏏  Eject");
        ui.audio_eject_btn.set_label("⏏");
        ui.audio_eject_btn.set_tooltip_text(Some("Eject disc"));
    }
}

fn play_audio_delta(ui: &UiRefs, delta: isize) {
    let (len, cur, shuffle, theme) = {
        let st = ui.state.borrow();
        let theme = if st
            .current_target
            .as_ref()
            .and_then(|t| t.disc_kind)
            == Some(DiscKind::AudioCd)
        {
            DiscVisualTheme::AudioCd
        } else {
            DiscVisualTheme::LocalAudio
        };
        (
            st.audio_queue.len(),
            st.audio_index,
            st.audio_shuffle,
            theme,
        )
    };
    if len == 0 {
        return;
    }
    let next = if shuffle && len > 1 {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ d.as_secs())
            .unwrap_or(1);
        pick_shuffle_index(len, cur, seed)
    } else {
        (cur as isize + delta).rem_euclid(len as isize) as usize
    };
    let queue = ui.state.borrow().audio_queue.clone();
    start_audio_queue(ui, queue, next, theme);
}

fn poll_player(ui: &UiRefs) {
    poll_thumbnails(ui);
    let screen_now = ui.state.borrow().screen;
    if !matches!(screen_now, ActiveScreen::Video | ActiveScreen::Audio) {
        return;
    }
    let mut snap = {
        let p = ui.player.borrow();
        let Some(ref mpv) = *p else { return };
        mpv.poll_snapshot_opts(false)
    };

    let (screen, hide_after, last_activity, osd_pinned, prev_menu) = {
        let mut st = ui.state.borrow_mut();
        st.video_width = snap.video_width;
        st.video_height = snap.video_height;
        let prev = st.disc_menu_active;
        st.disc_menu_active = snap.disc_menu_active;
        (
            st.screen,
            st.osd_hide_after,
            st.last_osd_activity,
            st.osd_pinned,
            prev,
        )
    };

    if screen == ActiveScreen::Video {
        if snap.disc_menu_active && !prev_menu {
            show_toast(ui, "Disc Menu active · Arrows & Enter navigate · M for remote");
        }
        ui.video_menu_pill.set_visible(snap.disc_menu_active);

        let is_audio_item = ui
            .state
            .borrow()
            .current_target
            .as_ref()
            .map(|t| t.is_audio_only)
            .unwrap_or(false);

        if !snap.media_title.is_empty() {
            ui.video_title.set_text(&snap.media_title);
            if is_audio_item {
                ui.video_audio_title.set_text(&snap.media_title);
            }
        }
        let v_stats = if is_audio_item {
            snap.audio_stats_line()
        } else {
            snap.video_stats_line()
        };
        if v_stats.is_empty() {
            ui.video_stats_label.set_visible(false);
        } else {
            ui.video_stats_label.set_text(&v_stats);
            ui.video_stats_label.set_visible(true);
        }
        ui.video_play_btn
            .set_label(if snap.paused { "▶  Play" } else { "⏸  Pause" });
        ui.video_mute_btn
            .set_label(if snap.muted { "🔇" } else { "🔊" });
        ui.video_vol_label.set_text(&format!("{:.0}%", snap.volume));

        if snap.chapters > 0 {
            ui.video_chapter_label
                .set_text(&format!("Ch {} / {}", snap.chapter + 1, snap.chapters));
        } else {
            ui.video_chapter_label.set_text("");
        }

        ui.syncing_seek.set(true);
        if snap.duration > 0.0 {
            ui.video_seek.set_range(0.0, snap.duration);
            ui.video_seek.set_value(snap.position.clamp(0.0, snap.duration));
            ui.video_dur_label.set_text(&format_time(snap.duration));
        } else {
            ui.video_seek.set_range(0.0, 100.0);
            ui.video_seek.set_value(0.0);
            ui.video_dur_label.set_text(if snap.disc_menu_active {
                "MENU"
            } else {
                "--:--"
            });
        }
        ui.video_pos_label.set_text(&format_time(snap.position));
        ui.syncing_seek.set(false);

        // Fetch & rebuild chapter/track drawers ONLY when counts or selections change
        let needs_rebuild = {
            let mut st = ui.state.borrow_mut();
            let diff = st.last_chapter_count != snap.chapters
                || st.last_track_count != snap.track_count
                || st.last_audio_count == usize::MAX
                || st.last_sub_count == usize::MAX;
            if diff {
                st.last_chapter_count = snap.chapters;
                st.last_track_count = snap.track_count;
            }
            diff
        };
        if needs_rebuild {
            if let Some(ref mpv) = *ui.player.borrow() {
                let (audio_tracks, sub_tracks, chapter_list) = mpv.fetch_lists();
                {
                    let mut st = ui.state.borrow_mut();
                    st.last_audio_count = audio_tracks.len();
                    st.last_sub_count = sub_tracks.len();
                }
                snap.audio_tracks = audio_tracks;
                snap.sub_tracks = sub_tracks;
                snap.chapter_list = chapter_list;
            }
            rebuild_tracks_drawer(ui, &snap);
        }

        // Periodically save resume position every 10s during non-menu video playback
        if !snap.paused && snap.duration > 60.0 {
            let mut st = ui.state.borrow_mut();
            if st.last_resume_save.elapsed() >= Duration::from_secs(10) {
                if let Some(ref target) = st.current_target.clone() {
                    if !target.is_audio_only && !target.use_disc_menu {
                        st.config.set_resume(&target.url, snap.position, snap.duration);
                        st.config.save();
                    }
                }
                st.last_resume_save = Instant::now();
            }
        }

        if is_audio_item {
            let viz_on = ui.state.borrow().config.visualizer_enabled && !snap.paused && !snap.idle;
            ui.visualizer.set_active(viz_on);
            ui.video_audio_disc.set_spinning(!snap.paused && !snap.idle);
            ui.video_audio_stage.set_visible(true);
        } else {
            ui.visualizer.set_active(false);
            ui.video_audio_disc.set_spinning(false);
            ui.video_audio_stage.set_visible(false);
        }

        // Reset video EOF latch once playback moves away from the end
        if !snap.ended && snap.duration > 0.0 && snap.position + 1.0 < snap.duration {
            ui.state.borrow_mut().video_eof_handled = false;
        }

        // Handle video Repeat / Playlist auto-advance at natural EOF
        if snap.ended && !snap.idle && !snap.disc_menu_active {
            let already_handled = {
                let mut st = ui.state.borrow_mut();
                if st.video_eof_handled {
                    true
                } else {
                    st.video_eof_handled = true;
                    false
                }
            };
            if !already_handled {
                let (cur, len, repeat) = {
                    let st = ui.state.borrow();
                    (st.video_index, st.video_queue.len(), st.video_repeat)
                };
                match repeat {
                    RepeatMode::One => {
                        if let Some(ref mpv) = *ui.player.borrow() {
                            mpv.seek_absolute(0.0);
                            mpv.set_paused(false);
                        }
                    }
                    RepeatMode::All => {
                        if len <= 1 {
                            if let Some(ref mpv) = *ui.player.borrow() {
                                mpv.seek_absolute(0.0);
                                mpv.set_paused(false);
                            }
                        } else {
                            play_video_delta(ui, 1);
                        }
                    }
                    RepeatMode::Off => {
                        if cur + 1 < len {
                            play_video_delta(ui, 1);
                        } else if let Some(ref mpv) = *ui.player.borrow() {
                            mpv.set_paused(true);
                        }
                    }
                }
            }
        }

        // Auto-hide OSD during active video/menu playback (unless drawer open or pinned or paused)
        let drawer_open = ui.remote_rev.reveals_child() || ui.tracks_rev.reveals_child();
        let any_osd = ui.video_top_rev.reveals_child() || ui.video_bot_rev.reveals_child();
        if any_osd && !drawer_open && !osd_pinned && !snap.paused && last_activity.elapsed() >= hide_after {
            ui.video_top_rev.set_reveal_child(false);
            ui.video_bot_rev.set_reveal_child(false);
            gtk4::prelude::GtkWindowExt::set_focus(&ui.window, None::<&gtk4::Widget>);
            sync_win_video_layers(ui);
            hide_cursor(ui);
        }
    } else if screen == ActiveScreen::Audio {
        let viz_on = ui.state.borrow().config.visualizer_enabled && !snap.paused && !snap.idle;
        ui.visualizer.set_active(viz_on);
        ui.audio_disc.set_spectrum(ui.visualizer.snapshot());
        ui.audio_disc.set_spinning(!snap.paused && !snap.idle);
        let a_stats = snap.audio_stats_line();
        if a_stats.is_empty() {
            ui.audio_stats_label.set_visible(false);
        } else {
            ui.audio_stats_label.set_text(&a_stats);
            ui.audio_stats_label.set_visible(true);
        }
        ui.audio_play_btn
            .set_label(if snap.paused { "▶  Play" } else { "⏸  Pause" });
        ui.audio_vol_label.set_text(&format!("{:.0}%", snap.volume));
        ui.audio_mute_btn
            .set_label(if snap.muted { "🔇" } else { "🔊" });
        ui.syncing_seek.set(true);
        if snap.duration > 0.0 {
            ui.audio_seek.set_range(0.0, snap.duration);
            ui.audio_seek.set_value(snap.position.clamp(0.0, snap.duration));
            ui.audio_dur_label.set_text(&format_time(snap.duration));
        }
        ui.audio_pos_label.set_text(&format_time(snap.position));
        ui.syncing_seek.set(false);

        // Reset EOF latch once playback moves away from the end of the track
        if !snap.ended && snap.duration > 0.0 && snap.position + 1.0 < snap.duration {
            ui.state.borrow_mut().audio_eof_handled = false;
        }

        if snap.ended && !snap.idle {
            let already_handled = {
                let mut st = ui.state.borrow_mut();
                if st.audio_eof_handled {
                    true
                } else {
                    st.audio_eof_handled = true;
                    false
                }
            };
            if already_handled {
                return;
            }
            let (cur, len, repeat, shuffle, is_disc) = {
                let st = ui.state.borrow();
                let is_disc = st
                    .current_target
                    .as_ref()
                    .and_then(|t| t.disc_kind)
                    == Some(DiscKind::AudioCd);
                (
                    st.audio_index,
                    st.audio_queue.len(),
                    st.audio_repeat,
                    st.audio_shuffle,
                    is_disc,
                )
            };
            let theme = if is_disc {
                DiscVisualTheme::AudioCd
            } else {
                DiscVisualTheme::LocalAudio
            };
            match repeat {
                RepeatMode::One => {
                    if let Some(ref mpv) = *ui.player.borrow() {
                        mpv.seek_absolute(0.0);
                        mpv.set_paused(false);
                    }
                    ui.audio_disc.set_spinning(true);
                }
                RepeatMode::All => {
                    if len <= 1 {
                        if let Some(ref mpv) = *ui.player.borrow() {
                            mpv.seek_absolute(0.0);
                            mpv.set_paused(false);
                        }
                        ui.audio_disc.set_spinning(true);
                    } else {
                        play_audio_delta(ui, 1);
                    }
                }
                RepeatMode::Off => {
                    if shuffle && len > 1 {
                        play_audio_delta(ui, 1);
                    } else if cur + 1 < len {
                        play_audio_delta(ui, 1);
                    } else {
                        if let Some(ref mpv) = *ui.player.borrow() {
                            mpv.set_paused(true);
                        }
                        ui.audio_disc.set_spinning(false);
                        ui.visualizer.set_active(false);
                    }
                }
            }
            let _ = theme;
        }
    }
}

fn rebuild_tracks_drawer(ui: &UiRefs, snap: &crate::mpv::PlayerSnapshot) {
    clear_box(&ui.tracks_chapters_box);
    if snap.chapter_list.is_empty() {
        let lbl = Label::new(Some("No chapters reported"));
        lbl.add_css_class("media-sub");
        lbl.set_halign(Align::Start);
        ui.tracks_chapters_box.append(&lbl);
    } else {
        for (idx, ch) in snap.chapter_list.iter().enumerate() {
            let title = ch
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Chapter {}", idx + 1));
            let btn = Button::with_label(&format!("{}   ({})", title, format_time(ch.time)));
            btn.add_css_class("track-row");
            if idx as i64 == snap.chapter {
                btn.add_css_class("track-row-active");
            }
            let u = ui.clone();
            btn.connect_clicked(move |_| {
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.set_chapter(idx as i64);
                }
            });
            ui.tracks_chapters_box.append(&btn);
        }
    }

    clear_box(&ui.tracks_audio_box);
    if snap.audio_tracks.is_empty() {
        let lbl = Label::new(Some("No audio tracks"));
        lbl.add_css_class("media-sub");
        lbl.set_halign(Align::Start);
        ui.tracks_audio_box.append(&lbl);
    } else {
        for t in &snap.audio_tracks {
            let btn = Button::with_label(&t.display_label());
            btn.add_css_class("track-row");
            if t.selected {
                btn.add_css_class("track-row-active");
            }
            let u = ui.clone();
            let id = t.id;
            btn.connect_clicked(move |_| {
                if let Some(ref mpv) = *u.player.borrow() {
                    mpv.set_audio_track(id);
                }
                u.state.borrow_mut().last_audio_count = usize::MAX;
            });
            ui.tracks_audio_box.append(&btn);
        }
    }

    clear_box(&ui.tracks_sub_box);
    let off_btn = Button::with_label("Off");
    off_btn.add_css_class("track-row");
    let any_sub_selected = snap.sub_tracks.iter().any(|t| t.selected);
    if !any_sub_selected {
        off_btn.add_css_class("track-row-active");
    }
    {
        let u = ui.clone();
        off_btn.connect_clicked(move |_| {
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.set_sub_track(None);
            }
            u.state.borrow_mut().last_sub_count = usize::MAX;
        });
    }
    ui.tracks_sub_box.append(&off_btn);

    for t in &snap.sub_tracks {
        let btn = Button::with_label(&t.display_label());
        btn.add_css_class("track-row");
        if t.selected {
            btn.add_css_class("track-row-active");
        }
        let u = ui.clone();
        let id = t.id;
        btn.connect_clicked(move |_| {
            if let Some(ref mpv) = *u.player.borrow() {
                mpv.set_sub_track(Some(id));
            }
            u.state.borrow_mut().last_sub_count = usize::MAX;
        });
        ui.tracks_sub_box.append(&btn);
    }
}

fn refresh_audio_track_list(ui: &UiRefs) {
    clear_box(&ui.audio_tracks_box);
    let (queue, active_idx) = {
        let st = ui.state.borrow();
        (st.audio_queue.clone(), st.audio_index)
    };
    for (idx, entry) in queue.iter().enumerate() {
        let row = Button::new();
        row.add_css_class("track-row");
        if idx == active_idx {
            row.add_css_class("track-row-active");
        }
        let hbox = GtkBox::new(Orientation::Horizontal, 12);
        let title_lbl = Label::new(Some(&entry.title));
        title_lbl.set_hexpand(true);
        title_lbl.set_halign(Align::Start);
        title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        hbox.append(&title_lbl);
        if entry.duration_secs > 0.0 {
            let dur_lbl = Label::new(Some(&format_time(entry.duration_secs)));
            dur_lbl.add_css_class("time-label");
            hbox.append(&dur_lbl);
        }
        row.set_child(Some(&hbox));

        let u = ui.clone();
        row.connect_clicked(move |_| {
            let q = u.state.borrow().audio_queue.clone();
            let theme = if q.get(idx).and_then(|e| e.target.disc_kind) == Some(DiscKind::AudioCd) {
                DiscVisualTheme::AudioCd
            } else {
                DiscVisualTheme::LocalAudio
            };
            start_audio_queue(&u, q, idx, theme);
        });
        ui.audio_tracks_box.append(&row);
    }
}

fn rescan_disc(ui: &UiRefs, announce: bool) {
    let pref = ui.state.borrow().config.optical_device.clone();
    let prev_kind = ui.state.borrow().disc_info.kind;
    let info = probe_optical_disc(&pref);
    let changed = info.kind != prev_kind;
    ui.state.borrow_mut().disc_info = info.clone();
    if changed {
        refresh_home(ui);
    }
    if announce {
        if info.has_disc() {
            show_toast(ui, &format!("Detected {}: {}", info.kind.label(), info.title));
        } else {
            show_toast(ui, "No optical disc detected");
        }
    }
}

fn do_eject(ui: &UiRefs) {
    let pref = ui.state.borrow().config.optical_device.clone();
    let tray_open = is_tray_open(&pref).unwrap_or(false);
    if !tray_open {
        if let Some(ref mpv) = *ui.player.borrow() {
            let is_disc = ui
                .state
                .borrow()
                .current_target
                .as_ref()
                .and_then(|t| t.disc_kind)
                .is_some();
            if is_disc {
                mpv.stop();
            }
        }
    }
    match toggle_disc_tray(&pref) {
        Ok((msg, open_now)) => {
            update_tray_buttons(ui, open_now);
            if open_now {
                ui.state.borrow_mut().disc_info = DiscInfo::empty(None);
                refresh_home(ui);
            } else {
                let u = ui.clone();
                glib::timeout_add_local_once(Duration::from_millis(2500), move || {
                    rescan_disc(&u, true);
                });
            }
            show_toast(ui, &msg);
        }
        Err(err) => show_toast(ui, &err),
    }
}

fn refresh_home(ui: &UiRefs) {
    let (disc, boot_menu, recents, library) = {
        let mut st = ui.state.borrow_mut();
        if st.config.prune_missing_recents() {
            st.config.save();
        }
        (
            st.disc_info.clone(),
            st.config.boot_to_menu,
            st.config.recents.clone(),
            st.media_items.clone(),
        )
    };

    ui.home_disc
        .set_theme(DiscVisualTheme::from_disc_kind(disc.kind));
    ui.home_disc.set_spinning(disc.has_disc());

    ui.home_badge.remove_css_class("hero-badge-dvd");
    ui.home_badge.remove_css_class("hero-badge-audio");

    if disc.has_disc() {
        let dev_txt = disc.device.as_deref().unwrap_or("/dev/sr0");
        ui.home_eyebrow
            .set_text(&format!("SPINDECK  ·  {}", dev_txt.to_uppercase()));
        ui.home_title.set_text(&disc.title);
        ui.home_badge.set_text(if disc.kind.supports_disc_menu() {
            match disc.kind {
                DiscKind::BluRay => "BLU-RAY · DISC MENU",
                DiscKind::DvdVideo => "DVD · DISC MENU",
                _ => "DISC MENU",
            }
        } else {
            match disc.kind {
                DiscKind::AudioCd => "AUDIO CD",
                DiscKind::DvdAudio => "DVD-AUDIO",
                _ => "DISC",
            }
        });
        match disc.kind {
            DiscKind::DvdVideo | DiscKind::DvdAudio => ui.home_badge.add_css_class("hero-badge-dvd"),
            DiscKind::AudioCd => ui.home_badge.add_css_class("hero-badge-audio"),
            _ => {}
        }
        let sub = if disc.kind.supports_disc_menu() {
            if boot_menu {
                "Ready · Boots straight into interactive disc menu".to_string()
            } else {
                "Ready · Press M or X anytime for interactive disc menu".to_string()
            }
        } else if disc.kind == DiscKind::AudioCd {
            format!("{}  ·  {} audio tracks", disc.artist, disc.tracks.len())
        } else {
            disc.artist.clone()
        };
        ui.home_subtitle.set_text(&sub);
        ui.home_play_btn.set_label(if disc.kind.supports_disc_menu() && boot_menu {
            "◎  Open Disc Menu"
        } else {
            "▶  Play Disc"
        });
        ui.home_main_title_btn
            .set_visible(disc.kind.supports_disc_menu() && boot_menu);
        ui.home_eject_btn.set_visible(true);
        let pref = ui.state.borrow().config.optical_device.clone();
        update_tray_buttons(ui, is_tray_open(&pref).unwrap_or(false));
    } else {
        let has_drive = disc.device.is_some();
        ui.home_eyebrow.set_text("SPINDECK");
        ui.home_title.set_text("No Disc Inserted");
        ui.home_badge.set_text(if has_drive {
            "DRIVE READY"
        } else {
            "ISO & MEDIA"
        });
        ui.home_subtitle.set_text(
            "Insert an Audio CD, DVD, or Blu-ray — or open an ISO image, VIDEO_TS, BDMV, or local media below.",
        );
        ui.home_play_btn.set_label("↻  Scan Drive");
        ui.home_main_title_btn.set_visible(false);
        ui.home_eject_btn.set_visible(has_drive);
        if has_drive {
            let pref = ui.state.borrow().config.optical_device.clone();
            update_tray_buttons(ui, is_tray_open(&pref).unwrap_or(false));
        }
    }

    // Midnight Console OS lower-third carousel: Recents first, then Library items
    clear_box(&ui.home_shelf_box);
    let mut added = 0usize;
    let mut seen_paths = std::collections::HashSet::new();

    for (idx, item) in recents.iter().enumerate() {
        seen_paths.insert(item.path.clone());
        let (badge_txt, badge_cls, theme) = match item.kind {
            RecentKind::BluRay => ("Blu-ray", Some("media-badge-bd"), DiscVisualTheme::BluRay),
            RecentKind::Dvd => ("DVD", Some("media-badge-dvd"), DiscVisualTheme::Dvd),
            RecentKind::DvdAudio => ("DVD-Audio", Some("media-badge-dvd"), DiscVisualTheme::DvdAudio),
            RecentKind::AudioCd => ("CD", Some("media-badge-audio"), DiscVisualTheme::AudioCd),
            RecentKind::Audio => ("Music", Some("media-badge-audio"), DiscVisualTheme::LocalAudio),
            RecentKind::Video => ("Video", None, DiscVisualTheme::LocalVideo),
        };
        let card = build_console_card(
            ui,
            Some(Path::new(&item.path)),
            &item.title,
            badge_txt,
            badge_cls,
            theme,
            idx as u64,
            idx == 0,
            ui.ui_scale.get(),
        );
        let u = ui.clone();
        let path = PathBuf::from(&item.path);
        let t_str = item.title.clone();
        let kind = item.kind.clone();
        card.connect_clicked(move |_| {
            if !path.exists() {
                {
                    let mut st = u.state.borrow_mut();
                    st.config.prune_missing_recents();
                    st.config.save();
                }
                refresh_home(&u);
                show_toast(&u, "File not found — removed from history");
                return;
            }
            let boot_menu = u.state.borrow().config.boot_to_menu;
            let target = build_path_target(&path, Some(&t_str), boot_menu);
            if matches!(kind, RecentKind::Audio | RecentKind::AudioCd) {
                start_audio_queue(
                    &u,
                    vec![QueueEntry {
                        title: t_str.clone(),
                        subtitle: target.subtitle.clone(),
                        duration_secs: 0.0,
                        target,
                    }],
                    0,
                    DiscVisualTheme::LocalAudio,
                );
            } else {
                start_video_target(&u, target);
            }
        });
        ui.home_shelf_box.append(&card);
        added += 1;
        if added >= 12 {
            break;
        }
    }

    if added < 12 {
        for (idx, item) in library.into_iter().enumerate() {
            let p_str = item.path.to_string_lossy().to_string();
            if seen_paths.contains(&p_str) {
                continue;
            }
            let (badge_txt, badge_cls, theme) = match item.kind {
                MediaKind::BluRayDisc => ("Blu-ray", Some("media-badge-bd"), DiscVisualTheme::BluRay),
                MediaKind::DvdDisc => ("DVD", Some("media-badge-dvd"), DiscVisualTheme::Dvd),
                MediaKind::DvdAudioDisc => ("DVD-Audio", Some("media-badge-dvd"), DiscVisualTheme::DvdAudio),
                MediaKind::Audio => ("Music", Some("media-badge-audio"), DiscVisualTheme::LocalAudio),
                MediaKind::Video => ("Video", None, DiscVisualTheme::LocalVideo),
            };
            let card = build_console_card(
                ui,
                Some(&item.path),
                &item.title,
                badge_txt,
                badge_cls,
                theme,
                (idx + 3) as u64,
                added == 0,
                ui.ui_scale.get(),
            );
            let u = ui.clone();
            card.connect_clicked(move |_| play_local_item(&u, &item));
            ui.home_shelf_box.append(&card);
            added += 1;
            if added >= 12 {
                break;
            }
        }
    }

    ui.home_shelf_heading.set_text(if added > 0 {
        if !recents.is_empty() {
            "RECENT & LIBRARY"
        } else {
            "YOUR LIBRARY"
        }
    } else {
        "ADD A FOLDER OR OPEN AN ISO TO FILL YOUR SHELF"
    });
}

fn make_thumb_picture(thumb_path: &Path, height: i32) -> Picture {
    let pic = Picture::for_filename(thumb_path);
    pic.set_content_fit(ContentFit::Cover);
    pic.set_can_shrink(true);
    pic.set_hexpand(true);
    pic.set_height_request(height);
    pic.add_css_class("card-thumb");
    pic
}

fn build_card_art_overlay(
    ui: &UiRefs,
    source_path: Option<&Path>,
    theme: DiscVisualTheme,
    height: i32,
    seed: u64,
) -> Overlay {
    let art_overlay = Overlay::new();
    art_overlay.add_css_class("card-thumb-overlay");
    art_overlay.set_overflow(gtk4::Overflow::Hidden);
    art_overlay.set_height_request(height);
    art_overlay.set_hexpand(true);

    if let Some(path) = source_path {
        if let Some(thumb) = ui.thumbnails.get_or_request(path) {
            art_overlay.set_child(Some(&make_thumb_picture(&thumb, height)));
            return art_overlay;
        }
        ui.thumb_slots
            .borrow_mut()
            .entry(path.to_path_buf())
            .or_default()
            .push((art_overlay.clone(), height));
    }

    art_overlay.set_child(Some(&make_card_artwork(theme, height, seed)));
    art_overlay
}

fn poll_thumbnails(ui: &UiRefs) {
    let results = ui.thumbnails.poll_results();
    if results.is_empty() {
        return;
    }
    let mut slots = ui.thumb_slots.borrow_mut();
    for res in results {
        if let Some(list) = slots.remove(&res.source_path) {
            if let Some(thumb_path) = res.thumb_path {
                for (overlay, height) in list {
                    if overlay.parent().is_some() {
                        overlay.set_child(Some(&make_thumb_picture(&thumb_path, height)));
                    }
                }
            }
        }
    }
    slots.retain(|_, list| {
        list.retain(|(ov, _)| ov.parent().is_some());
        !list.is_empty()
    });
}

fn build_console_card(
    ui: &UiRefs,
    source_path: Option<&Path>,
    title: &str,
    badge_text: &str,
    badge_class: Option<&str>,
    theme: DiscVisualTheme,
    seed: u64,
    show_dot: bool,
    scale: f64,
) -> Button {
    let card = Button::new();
    card.add_css_class("console-card");
    card.set_size_request(spx(186, scale), spx(206, scale));

    let vbox = GtkBox::new(Orientation::Vertical, spx(4, scale));
    let art_overlay = build_card_art_overlay(ui, source_path, theme, spx(130, scale), seed);

    let badge = Label::new(Some(badge_text));
    badge.add_css_class("media-badge");
    if let Some(cls) = badge_class {
        badge.add_css_class(cls);
    }
    badge.set_halign(Align::Start);
    badge.set_valign(Align::End);
    badge.set_margin_start(8);
    badge.set_margin_bottom(8);
    art_overlay.add_overlay(&badge);
    vbox.append(&art_overlay);

    let row = GtkBox::new(Orientation::Horizontal, 6);
    row.add_css_class("card-title-row");
    let t_lbl = Label::new(Some(title));
    t_lbl.add_css_class("media-title");
    t_lbl.set_hexpand(true);
    t_lbl.set_halign(Align::Start);
    t_lbl.set_lines(2);
    t_lbl.set_wrap(true);
    t_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&t_lbl);
    if show_dot {
        let dot = Label::new(Some("●"));
        dot.add_css_class("card-active-dot");
        dot.set_valign(Align::Start);
        row.append(&dot);
    }
    vbox.append(&row);

    card.set_child(Some(&vbox));
    card
}

fn refresh_library(ui: &UiRefs) {
    let (mut items, single_files, filter, search, hidden) = {
        let st = ui.state.borrow();
        (
            st.media_items.clone(),
            st.config.single_files.clone(),
            st.filter,
            st.search.trim().to_lowercase(),
            st.config.hidden_items.clone(),
        )
    };
    for sf in single_files {
        let p = Path::new(&sf);
        if !items.iter().any(|m| m.path == p) {
            if let Some(item) = scan_single_file(p) {
                items.push(item);
            }
        }
    }

    let heading = match filter {
        MediaFilter::All => "LIBRARY",
        MediaFilter::Discs => "DISCS & ISOS",
        MediaFilter::Videos => "VIDEOS",
        MediaFilter::Music => "MUSIC",
    };
    ui.lib_heading_label.set_text(heading);

    while let Some(child) = ui.lib_flow.first_child() {
        ui.lib_flow.remove(&child);
    }

    let filtered: Vec<MediaItem> = items
        .into_iter()
        .filter(|m| m.matches_filter(filter))
        .filter(|m| !hidden.iter().any(|h| h == m.path.to_string_lossy().as_ref()))
        .filter(|m| {
            search.is_empty()
                || m.title.to_lowercase().contains(&search)
                || m.subtitle.to_lowercase().contains(&search)
        })
        .collect();

    ui.lib_empty_label.set_visible(filtered.is_empty());

    let scale = ui.ui_scale.get();

    // Render saved playlists at the top of Videos, Music, and All library views
    if matches!(filter, MediaFilter::All | MediaFilter::Videos | MediaFilter::Music) {
        let playlists = ui.state.borrow().config.playlists.clone();
        for (p_idx, pl) in playlists.into_iter().enumerate() {
            let show_here = match filter {
                MediaFilter::Videos => !pl.is_audio,
                MediaFilter::Music => pl.is_audio,
                MediaFilter::All => true,
                _ => false,
            };
            if !show_here {
                continue;
            }
            if !search.is_empty() && !pl.name.to_lowercase().contains(&search) {
                continue;
            }
            ui.lib_empty_label.set_visible(false);
            let card = Button::new();
            card.add_css_class("media-card");
            card.set_widget_name(&format!("playlist:{p_idx}"));
            card.set_size_request(spx(200, scale), spx(198, scale));
            let vbox = GtkBox::new(Orientation::Vertical, spx(6, scale));
            let theme = if pl.is_audio {
                DiscVisualTheme::LocalAudio
            } else {
                DiscVisualTheme::LocalVideo
            };
            let art = make_card_artwork(theme, spx(112, scale), p_idx as u64 + 77);
            vbox.append(&art);
            let title = Label::new(Some(&pl.name));
            title.add_css_class("media-title");
            title.set_halign(Align::Start);
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            vbox.append(&title);
            let sub_text = if pl.is_audio {
                format!("AUDIO PLAYLIST · {} tracks", pl.paths.len())
            } else {
                format!("PLAYLIST · {} videos", pl.paths.len())
            };
            let sub = Label::new(Some(&sub_text));
            sub.add_css_class("media-sub");
            sub.set_halign(Align::Start);
            vbox.append(&sub);
            card.set_child(Some(&vbox));

            let u = ui.clone();
            let paths = pl.paths.clone();
            let is_audio_pl = pl.is_audio;
            card.connect_clicked(move |_| {
                let queue: Vec<QueueEntry> = paths
                    .iter()
                    .filter(|p| Path::new(p.as_str()).exists())
                    .map(|p| {
                        let pb = PathBuf::from(p);
                        let mut t = build_path_target(&pb, None, false);
                        if is_audio_pl {
                            t.is_audio_only = true;
                        }
                        QueueEntry {
                            title: t.title.clone(),
                            subtitle: t.subtitle.clone(),
                            duration_secs: 0.0,
                            target: t,
                        }
                    })
                    .collect();
                if queue.is_empty() {
                    show_toast(&u, "No playable files found in playlist");
                } else if is_audio_pl {
                    start_audio_queue(&u, queue, 0, DiscVisualTheme::LocalAudio);
                } else {
                    start_video_playlist(&u, queue, 0);
                }
            });
            ui.lib_flow.insert(&card, -1);
            if let Some(child) = card.parent() {
                child.set_focusable(false);
            }
        }
    }

    for (idx, item) in filtered.into_iter().enumerate() {
        let card = Button::new();
        card.add_css_class("media-card");
        card.set_widget_name(&format!("media:{}", item.path.to_string_lossy()));
        card.set_size_request(spx(200, scale), spx(198, scale));
        let vbox = GtkBox::new(Orientation::Vertical, spx(6, scale));

        let theme = match item.kind {
            MediaKind::BluRayDisc => DiscVisualTheme::BluRay,
            MediaKind::DvdDisc => DiscVisualTheme::Dvd,
            MediaKind::DvdAudioDisc => DiscVisualTheme::DvdAudio,
            MediaKind::Audio => DiscVisualTheme::LocalAudio,
            MediaKind::Video => DiscVisualTheme::LocalVideo,
        };
        let art_overlay = build_card_art_overlay(
            ui,
            Some(&item.path),
            theme,
            spx(112, scale),
            idx as u64,
        );

        let badge = Label::new(Some(item.kind.badge()));
        badge.add_css_class("media-badge");
        match item.kind {
            MediaKind::DvdDisc | MediaKind::DvdAudioDisc => {
                badge.add_css_class("media-badge-dvd")
            }
            MediaKind::BluRayDisc => badge.add_css_class("media-badge-bd"),
            MediaKind::Audio => badge.add_css_class("media-badge-audio"),
            MediaKind::Video => {}
        }
        badge.set_halign(Align::Start);
        badge.set_valign(Align::End);
        badge.set_margin_start(8);
        badge.set_margin_bottom(8);
        art_overlay.add_overlay(&badge);
        vbox.append(&art_overlay);

        let title = Label::new(Some(&item.title));
        title.add_css_class("media-title");
        title.set_halign(Align::Start);
        title.set_wrap(true);
        title.set_lines(2);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let sub = Label::new(Some(&item.subtitle));
        sub.add_css_class("media-sub");
        sub.set_halign(Align::Start);
        sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        vbox.append(&title);
        vbox.append(&sub);
        card.set_child(Some(&vbox));

        let u = ui.clone();
        card.connect_clicked(move |_| play_local_item(&u, &item));
        ui.lib_flow.insert(&card, -1);
        if let Some(wrapper) = ui.lib_flow.last_child() {
            wrapper.set_focusable(false);
        }
    }
}

fn remove_focused_library_item(ui: &UiRefs) -> bool {
    let Some(w) = gtk4::prelude::GtkWindowExt::focus(&ui.window) else {
        return false;
    };
    let name = w.widget_name().to_string();
    if let Some(idx_str) = name.strip_prefix("playlist:") {
        if let Ok(idx) = idx_str.parse::<usize>() {
            {
                let mut st = ui.state.borrow_mut();
                st.config.remove_playlist(idx);
                st.config.save();
            }
            refresh_library(ui);
            refresh_settings(ui);
            show_toast(ui, "Playlist removed");
            return true;
        }
    } else if let Some(path) = name.strip_prefix("media:") {
        {
            let mut st = ui.state.borrow_mut();
            st.config.hide_item(path);
            st.config.save();
        }
        refresh_library(ui);
        refresh_settings(ui);
        show_toast(ui, "Removed from SpinDeck (file kept on disk)");
        return true;
    }
    false
}

fn refresh_settings(ui: &UiRefs) {
    clear_box(&ui.settings_folders_box);
    let (folders, pref_dev, has_java) = {
        let st = ui.state.borrow();
        (
            st.config.folders.clone(),
            st.config.optical_device.clone(),
            st.has_java,
        )
    };

    if folders.is_empty() {
        let lbl = Label::new(Some("No library folders configured yet."));
        lbl.add_css_class("settings-desc");
        lbl.set_halign(Align::Start);
        ui.settings_folders_box.append(&lbl);
    } else {
        for f in folders {
            let row = GtkBox::new(Orientation::Horizontal, 16);
            row.add_css_class("settings-row");
            let path_lbl = Label::new(Some(&f));
            path_lbl.add_css_class("settings-label");
            path_lbl.set_hexpand(true);
            path_lbl.set_halign(Align::Start);
            path_lbl.set_valign(Align::Center);
            path_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            let rm_btn = Button::with_label("Remove");
            rm_btn.add_css_class("settings-btn");
            rm_btn.set_valign(Align::Center);
            let u = ui.clone();
            let f_rm = f.clone();
            rm_btn.connect_clicked(move |_| {
                {
                    let mut st = u.state.borrow_mut();
                    st.config.remove_folder(&f_rm);
                    st.config.save();
                    st.media_items = scan_folders(&st.config.folders);
                }
                refresh_settings(&u);
                refresh_library(&u);
            });
            row.append(&path_lbl);
            row.append(&rm_btn);
            ui.settings_folders_box.append(&row);
        }
    }

    let playlists = ui.state.borrow().config.playlists.clone();
    for (p_idx, pl) in playlists.into_iter().enumerate() {
        let row = GtkBox::new(Orientation::Horizontal, 14);
        row.add_css_class("settings-row");
        let lbl = Label::new(Some(&format!("PLAYLIST · {} ({} videos)", pl.name, pl.paths.len())));
        lbl.add_css_class("settings-title");
        lbl.set_hexpand(true);
        lbl.set_halign(Align::Start);
        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        let rm_btn = Button::with_label("Remove");
        rm_btn.add_css_class("settings-btn");
        let u = ui.clone();
        rm_btn.connect_clicked(move |_| {
            {
                let mut st = u.state.borrow_mut();
                st.config.remove_playlist(p_idx);
                st.config.save();
            }
            refresh_settings(&u);
            refresh_library(&u);
        });
        row.append(&lbl);
        row.append(&rm_btn);
        ui.settings_folders_box.append(&row);
    }

    let hidden_count = ui.state.borrow().config.hidden_items.len();
    if hidden_count > 0 {
        let row = GtkBox::new(Orientation::Horizontal, 14);
        row.add_css_class("settings-row");
        let lbl = Label::new(Some(&format!("Hidden items: {hidden_count} (kept on disk)")));
        lbl.add_css_class("settings-title");
        lbl.set_hexpand(true);
        lbl.set_halign(Align::Start);
        let restore_btn = Button::with_label("Restore All");
        restore_btn.add_css_class("settings-btn");
        let u = ui.clone();
        restore_btn.connect_clicked(move |_| {
            {
                let mut st = u.state.borrow_mut();
                st.config.clear_hidden_items();
                st.config.save();
            }
            refresh_settings(&u);
            refresh_library(&u);
            show_toast(&u, "Restored all hidden items");
        });
        row.append(&lbl);
        row.append(&restore_btn);
        ui.settings_folders_box.append(&row);
    }

    let drives = find_optical_devices(&pref_dev);
    let drive_str = if drives.is_empty() {
        "None detected right now".to_string()
    } else {
        drives.join(", ")
    };
    let bdj_str = if has_java {
        "Java detected (BD-J Blu-ray menus available)"
    } else {
        "Java not installed (DVD & HDMV Blu-ray menus work natively; install jre-openjdk for BD-J)"
    };
    let pad_st = ui.gamepad.status();
    let pad_str = if !pad_st.devices.is_empty() {
        let tag = if pad_st.has_steam_controller {
            "Steam Controller ready (no Steam required)"
        } else {
            "Gamepad ready"
        };
        format!("{tag}: {}", pad_st.devices.join(", "))
    } else if pad_st.permission_denied {
        "Permission denied on /dev/input/event* (install steam-devices or add user to input group)".to_string()
    } else if cfg!(windows) {
        "No controller connected (XInput gamepad auto-detect active)".to_string()
    } else {
        "No controller connected (native evdev Steam Controller & gamepad auto-detect active)".to_string()
    };
    let engine_str = if ui
        .player
        .borrow()
        .as_ref()
        .map(|m| m.is_native_wid())
        .unwrap_or(false)
    {
        "libmpv (Native D3D11 + D3D11VA zero-copy) + libcdio"
    } else {
        "libmpv (OpenGL + native discnav) + libcdio"
    };
    ui.settings_status_label.set_text(&format!(
        "Engine: {engine_str}\nOptical Drives: {drive_str}\nBlu-ray Menus: {bdj_str}\nControllers: {pad_str}\nTip: On Steam Controller, use Gamepad Mode so Start toggles OSD (Desktop Mode maps Start to Escape).\nConfig: {}",
        AppConfig::config_path().to_string_lossy()
    ));
}

fn open_file_dialog(ui: &UiRefs) {
    let dialog = FileDialog::builder()
        .title("Open Disc Image (.iso), Video, or Audio")
        .build();

    let filter = FileFilter::new();
    filter.set_name(Some("Discs, Video & Audio"));
    for pat in [
        "*.iso", "*.img", "*.mkv", "*.mp4", "*.avi", "*.mov", "*.webm", "*.m4v", "*.mpg", "*.mpeg",
        "*.vob", "*.m2ts", "*.ts", "*.flac", "*.mp3", "*.ogg", "*.opus", "*.wav", "*.m4a", "*.aac",
    ] {
        filter.add_pattern(pat);
        filter.add_pattern(&pat.to_ascii_uppercase());
    }
    let filters = gtk4::gio::ListStore::new::<FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));

    let u = ui.clone();
    dialog.open(Some(&ui.window), None::<&gtk4::gio::Cancellable>, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                let boot_menu = u.state.borrow().config.boot_to_menu;
                let target = build_path_target(&path, None, boot_menu);
                let recent_kind = match target.disc_kind {
                    Some(DiscKind::BluRay) => RecentKind::BluRay,
                    Some(DiscKind::DvdVideo) => RecentKind::Dvd,
                    Some(DiscKind::DvdAudio) => RecentKind::DvdAudio,
                    _ if target.is_audio_only => RecentKind::Audio,
                    _ => RecentKind::Video,
                };
                {
                    let mut st = u.state.borrow_mut();
                    st.config.add_recent(RecentItem {
                        title: target.title.clone(),
                        subtitle: target.subtitle.clone(),
                        path: path.to_string_lossy().to_string(),
                        kind: recent_kind,
                        timestamp: AppState::now_secs(),
                    });
                    st.config.save();
                }
                if target.is_audio_only {
                    start_audio_queue(
                        &u,
                        vec![QueueEntry {
                            title: target.title.clone(),
                            subtitle: target.subtitle.clone(),
                            duration_secs: 0.0,
                            target,
                        }],
                        0,
                        DiscVisualTheme::LocalAudio,
                    );
                } else {
                    start_video_target(&u, target);
                }
            }
        }
    });
}

fn add_playlist_dialog(ui: &UiRefs) {
    if ui.last_input_gamepad.get() {
        let return_screen = ui.state.borrow().screen;
        let u_done = ui.clone();
        let u_cancel = ui.clone();
        ui.file_browser.open(
            BrowserMode::MultiVideo,
            move |selected| {
                save_playlist_paths(&u_done, selected);
            },
            move || {
                navigate_to(&u_cancel, return_screen);
            },
        );
        navigate_to(ui, ActiveScreen::FileBrowser);
        return;
    }

    let dialog = FileDialog::builder()
        .title("Select Videos for New Playlist")
        .build();
    let u = ui.clone();
    dialog.open_multiple(Some(&ui.window), None::<&gtk4::gio::Cancellable>, move |res| {
        if let Ok(list) = res {
            let mut paths = Vec::new();
            for i in 0..list.n_items() {
                if let Some(obj) = list.item(i) {
                    if let Ok(file) = obj.downcast::<gtk4::gio::File>() {
                        if let Some(p) = file.path() {
                            paths.push(p);
                        }
                    }
                }
            }
            save_playlist_paths(&u, paths);
        }
    });
}

fn save_playlist_paths(ui: &UiRefs, selected: Vec<PathBuf>) {
    let paths: Vec<String> = selected
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    if paths.is_empty() {
        return;
    }
    if paths.len() == 1 {
        let p = PathBuf::from(&paths[0]);
        let item = scan_single_file(&p);
        let tab = match item.as_ref().map(|i| i.kind) {
            Some(MediaKind::Audio) => "Music",
            _ => "Videos",
        };
        {
            let mut st = ui.state.borrow_mut();
            st.config.add_single_file(paths[0].clone());
            st.config.save();
        }
        show_toast(ui, &format!("Added to {tab} (1 file isn't a playlist)"));
        refresh_library(ui);
        return;
    }
    let is_audio_pl = ui.state.borrow().filter == MediaFilter::Music;
    let pl_name = {
        let mut st = ui.state.borrow_mut();
        let prefix = if is_audio_pl { "Music Playlist" } else { "Playlist" };
        let name = format!("{prefix} {}", st.config.playlists.len() + 1);
        st.config.add_playlist(name.clone(), paths, is_audio_pl);
        st.config.save();
        name
    };
    show_toast(ui, &format!("Created {pl_name}"));
    refresh_library(ui);
}

fn open_add_folder_dialog(ui: &UiRefs) {
    if ui.last_input_gamepad.get() {
        let return_screen = ui.state.borrow().screen;
        let u_done = ui.clone();
        let u_cancel = ui.clone();
        ui.file_browser.open(
            BrowserMode::Folder,
            move |selected| {
                if let Some(path) = selected.into_iter().next() {
                    handle_added_folder(&u_done, path);
                }
            },
            move || {
                if u_cancel.state.borrow().screen == ActiveScreen::FileBrowser {
                    navigate_to(&u_cancel, return_screen);
                }
            },
        );
        navigate_to(ui, ActiveScreen::FileBrowser);
        return;
    }

    let dialog = FileDialog::builder()
        .title("Select Media or Disc Folder (VIDEO_TS / BDMV)")
        .build();
    let u = ui.clone();
    dialog.select_folder(Some(&ui.window), None::<&gtk4::gio::Cancellable>, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                handle_added_folder(&u, path);
            }
        }
    });
}

fn handle_added_folder(ui: &UiRefs, path: PathBuf) {
    // If user selects a VIDEO_TS or BDMV folder directly, play it immediately as a disc!
    let upper = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default();
    if matches!(upper.as_str(), "VIDEO_TS" | "BDMV" | "AUDIO_TS") {
        let boot_menu = ui.state.borrow().config.boot_to_menu;
        let target = build_path_target(&path, None, boot_menu);
        start_video_target(ui, target);
        return;
    }
    let p_str = path.to_string_lossy().to_string();
    {
        let mut st = ui.state.borrow_mut();
        st.config.add_folder(p_str.clone());
        // Unhide any previously removed items inside this folder when re-adding it
        st.config
            .hidden_items
            .retain(|h| !Path::new(h).starts_with(&path));
        st.config.save();
        st.media_items = scan_folders(&st.config.folders);
    }
    refresh_settings(ui);
    refresh_library(ui);
    show_toast(ui, &format!("Added folder: {p_str}"));
}

fn show_toast(ui: &UiRefs, message: &str) {
    let gen = ui.toast_gen.get().wrapping_add(1);
    ui.toast_gen.set(gen);
    ui.toast_label.set_text(message);
    ui.toast_revealer.set_reveal_child(true);
    #[cfg(windows)]
    {
        ui.video_toast_label.set_text(message);
        ui.video_toast_revealer.set_reveal_child(true);
        sync_win_video_layers(ui);
    }
    let rev = ui.toast_revealer.clone();
    #[cfg(windows)]
    let v_rev = ui.video_toast_revealer.clone();
    #[cfg(windows)]
    let u_sync = ui.clone();
    let tg = ui.toast_gen.clone();
    glib::timeout_add_local_once(Duration::from_millis(2800), move || {
        if tg.get() == gen {
            rev.set_reveal_child(false);
            #[cfg(windows)]
            {
                v_rev.set_reveal_child(false);
                sync_win_video_layers(&u_sync);
            }
        }
    });
}

fn make_nav_pill(label: &str, active: bool) -> Button {
    let btn = Button::with_label(label);
    btn.add_css_class("nav-pill");
    if active {
        btn.add_css_class("nav-pill-active");
    }
    btn
}

fn make_dpad_btn(label: &str, is_ok: bool) -> Button {
    let btn = Button::with_label(label);
    btn.add_css_class("dpad-btn");
    if is_ok {
        btn.add_css_class("dpad-ok");
    }
    btn
}

fn make_osd_btn(label: &str, accent: bool) -> Button {
    let btn = Button::with_label(label);
    btn.add_css_class("osd-btn");
    if accent {
        btn.add_css_class("osd-btn-accent");
    }
    btn
}

fn style_tv_dropdown(dd: &DropDown, width: i32, _ui_scale: &Rc<Cell<f64>>) {
    dd.add_css_class("tv-dropdown");
    dd.set_size_request(width, -1);
    dd.set_valign(Align::Center);
    // Disable popover arrow and clip the Win32 HWND to exact rounded corners (16px)
    // so Windows Vulkan popups stay rounded with zero black shadow/corner artifacts.
    let mut child = dd.first_child();
    while let Some(c) = child {
        if let Ok(pop) = c.clone().downcast::<gtk4::Popover>() {
            pop.set_has_arrow(false);
            #[cfg(windows)]
            {
                let sc = _ui_scale.clone();
                let last_geom = Cell::new((0i32, 0i32, 0i32));
                pop.add_tick_callback(move |p, _| {
                    let key = (p.width(), p.height(), p.scale_factor());
                    if key.0 > 0 && key.1 > 0 && last_geom.get() != key {
                        last_geom.set(key);
                        crate::win_video::clip_native_rounded(p, spx(16, sc.get()));
                    }
                    glib::ControlFlow::Continue
                });
            }
        }
        child = c.next_sibling();
    }
}

fn make_settings_row(title: &str, desc: &str, control: &impl IsA<gtk4::Widget>) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 24);
    row.add_css_class("settings-row");
    let text = GtkBox::new(Orientation::Vertical, 4);
    text.set_hexpand(true);
    let t = Label::new(Some(title));
    t.add_css_class("settings-label");
    t.set_halign(Align::Start);
    let d = Label::new(Some(desc));
    d.add_css_class("settings-desc");
    d.set_halign(Align::Start);
    d.set_wrap(true);
    text.append(&t);
    text.append(&d);
    row.append(&text);
    row.append(control);
    row
}

fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn current_clock_string() -> String {
    glib::DateTime::now_local()
        .and_then(|dt| dt.format("%H:%M"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn poll_gamepad(ui: &UiRefs) {
    while let Ok(ev) = ui.gamepad.rx.try_recv() {
        match ev {
            GamepadEvent::Connected { name, is_steam } => {
                ui.pad_icon.add_css_class("controller-indicator-active");
                if is_steam {
                    show_toast(ui, &format!("Steam Controller connected: {name}"));
                } else {
                    show_toast(ui, &format!("Controller connected: {name}"));
                }
                if ui.state.borrow().screen == ActiveScreen::Settings {
                    refresh_settings(ui);
                }
                continue;
            }
            GamepadEvent::Disconnected { name } => {
                if ui.gamepad.status().devices.is_empty() {
                    ui.pad_icon.remove_css_class("controller-indicator-active");
                }
                show_toast(ui, &format!("Controller disconnected: {name}"));
                if ui.state.borrow().screen == ActiveScreen::Settings {
                    refresh_settings(ui);
                }
                continue;
            }
            _ => {}
        }

        // Ignore controller input when SpinDeck is not the active focused window
        #[cfg(windows)]
        let app_active = ui.window.is_active() || ui.osd_window.is_active();
        #[cfg(not(windows))]
        let app_active = ui.window.is_active();
        if !app_active {
            continue;
        }

        hide_cursor(ui);
        ui.last_input_gamepad.set(true);
        handle_gamepad_action(ui, ev);
    }
}

fn handle_gamepad_action(ui: &UiRefs, ev: GamepadEvent) {
    if ui.state.borrow().screen == ActiveScreen::FileBrowser {
        match ev {
            GamepadEvent::Dir(d) | GamepadEvent::StickDir(d) => move_ui_focus(ui, d),
            GamepadEvent::Accept => activate_focused_widget(ui),
            GamepadEvent::Back => ui.file_browser.go_back(),
            GamepadEvent::Menu => ui.file_browser.confirm(),
            GamepadEvent::Select => ui.file_browser.cancel(),
            _ => {}
        }
        return;
    }

    if ui.osk.is_open() {
        match ev {
            GamepadEvent::Dir(d) | GamepadEvent::StickDir(d) => ui.osk.move_cursor(d),
            GamepadEvent::Accept => ui.osk.press_focused(),
            GamepadEvent::ActionX => ui.osk.backspace(),
            GamepadEvent::ActionY => ui.osk.insert_space(),
            GamepadEvent::ShoulderPrev => ui.osk.move_text_cursor(-1),
            GamepadEvent::ShoulderNext => ui.osk.move_text_cursor(1),
            GamepadEvent::TriggerLeft => ui.osk.cycle_shift(),
            GamepadEvent::TriggerRight | GamepadEvent::Menu => ui.osk.submit(),
            GamepadEvent::Select => ui.osk.toggle_symbols(),
            GamepadEvent::Back => ui.osk.close(),
            _ => {}
        }
        return;
    }

    let (screen, menu_active) = {
        let st = ui.state.borrow();
        (st.screen, st.disc_menu_active)
    };

    if screen == ActiveScreen::Video {
        let remote_open = ui.remote_rev.reveals_child();
        let tracks_open = ui.tracks_rev.reveals_child();
        let drawer_open = remote_open || tracks_open;

        if drawer_open {
            ui.state.borrow_mut().touch_osd();
            match ev {
                GamepadEvent::Dir(d) | GamepadEvent::StickDir(d) => move_ui_focus(ui, d),
                GamepadEvent::Accept => activate_focused_widget(ui),
                GamepadEvent::Back | GamepadEvent::Select => {
                    ui.tracks_rev.set_reveal_child(false);
                    ui.remote_rev.set_reveal_child(false);
                    sync_win_video_layers(ui);
                }
                GamepadEvent::Menu => toggle_video_osd(ui),
                _ => {}
            }
            return;
        }

        let osd_visible = ui.video_bot_rev.reveals_child();

        if menu_active {
            if osd_visible {
                ui.state.borrow_mut().touch_osd();
            }
            match ev {
                GamepadEvent::Dir(PadDir::Up) => send_discnav(ui, DiscNavAction::Up),
                GamepadEvent::Dir(PadDir::Down) => send_discnav(ui, DiscNavAction::Down),
                GamepadEvent::Dir(PadDir::Left) => send_discnav(ui, DiscNavAction::Left),
                GamepadEvent::Dir(PadDir::Right) => send_discnav(ui, DiscNavAction::Right),
                GamepadEvent::StickDir(d) if osd_visible => move_ui_focus(ui, d),
                GamepadEvent::Accept => send_discnav(ui, DiscNavAction::Select),
                GamepadEvent::Back => send_discnav(ui, DiscNavAction::Prev),
                GamepadEvent::Select => toggle_tracks_drawer(ui),
                GamepadEvent::Menu => toggle_video_osd(ui),
                _ => {}
            }
            return;
        }

        // Normal video playback:
        // - Start (Menu): toggle hide/show OSD UI
        // - Select: toggle unified Menu & Tracks drawer (Root Menu, Title Menu, Tracks)
        // - D-pad: Left/Right seek ±10s, Up/Down volume ±5%
        // - Left stick: ONLY navigates UI when the OSD is shown (ignored otherwise)
        if osd_visible && !matches!(ev, GamepadEvent::Menu | GamepadEvent::Back) {
            ui.state.borrow_mut().touch_osd();
        }
        match ev {
            GamepadEvent::StickDir(d) if osd_visible => move_ui_focus(ui, d),
            GamepadEvent::Dir(PadDir::Left) => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.seek_relative(-10.0);
                }
            }
            GamepadEvent::Dir(PadDir::Right) => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.seek_relative(10.0);
                }
            }
            GamepadEvent::Dir(PadDir::Up) => {
                ui.state.borrow_mut().touch_osd();
                adjust_volume(ui, 5.0);
            }
            GamepadEvent::Dir(PadDir::Down) => {
                ui.state.borrow_mut().touch_osd();
                adjust_volume(ui, -5.0);
            }
            GamepadEvent::Accept => {
                if osd_visible {
                    ui.state.borrow_mut().touch_osd();
                    let focus_win = active_focus_window(ui);
                    let focused_btn = gtk4::prelude::GtkWindowExt::focus(&focus_win)
                        .and_then(|w| w.downcast::<Button>().ok());
                    if let Some(btn) = focused_btn {
                        btn.emit_clicked();
                        return;
                    }
                }
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.toggle_pause();
                }
                show_video_osd(ui, !osd_visible);
            }
            GamepadEvent::Back => go_back(ui),
            GamepadEvent::Menu => toggle_video_osd(ui),
            GamepadEvent::Select => toggle_tracks_drawer(ui),
            GamepadEvent::ShoulderPrev => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.prev_chapter();
                }
            }
            GamepadEvent::ShoulderNext => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.next_chapter();
                }
            }
            GamepadEvent::TriggerLeft => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.seek_relative(-30.0);
                }
            }
            GamepadEvent::TriggerRight => {
                ui.state.borrow_mut().touch_osd();
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.seek_relative(30.0);
                }
            }
            _ => {}
        }
        return;
    }

    // Home / Library / Audio / Settings
    match ev {
        GamepadEvent::Dir(d) | GamepadEvent::StickDir(d) => move_ui_focus(ui, d),
        GamepadEvent::Accept => activate_focused_widget(ui),
        GamepadEvent::Back => {
            if screen != ActiveScreen::Home {
                go_back(ui);
            }
        }
        GamepadEvent::ActionX => {
            if screen == ActiveScreen::Audio {
                if let Some(ref mpv) = *ui.player.borrow() {
                    mpv.toggle_pause();
                }
            } else if screen == ActiveScreen::Library && remove_focused_library_item(ui) {
                // Removed focused playlist or media item from SpinDeck
            } else {
                rescan_disc(ui, true);
            }
        }
        GamepadEvent::Menu => {
            refresh_settings(ui);
            navigate_to(ui, ActiveScreen::Settings);
        }
        GamepadEvent::Select => do_eject(ui),
        GamepadEvent::Home => {
            if screen != ActiveScreen::Home {
                go_back(ui);
            }
        }
        GamepadEvent::ShoulderPrev => {
            if screen == ActiveScreen::Audio {
                play_audio_delta(ui, -1);
            } else {
                cycle_nav_tab(ui, -1);
            }
        }
        GamepadEvent::ShoulderNext => {
            if screen == ActiveScreen::Audio {
                play_audio_delta(ui, 1);
            } else {
                cycle_nav_tab(ui, 1);
            }
        }
        GamepadEvent::TriggerLeft => adjust_volume(ui, -5.0),
        GamepadEvent::TriggerRight => adjust_volume(ui, 5.0),
        _ => {}
    }
}

fn show_update_prompt(
    ui: &UiRefs,
    latest: String,
    asset_url: Option<String>,
    asset_name: Option<String>,
    page_url: String,
) {
    let scale = ui.ui_scale.get();
    let dialog = gtk4::Window::builder()
        .transient_for(&ui.window)
        .modal(true)
        .decorated(false)
        .resizable(false)
        .title(&format!("Update Available: {latest}"))
        .build();
    dialog.add_css_class("exit-dialog");

    let card = GtkBox::new(Orientation::Vertical, spx(16, scale));
    card.add_css_class("remote-drawer");

    let title = Label::new(Some(&format!("Update Available: {latest}")));
    title.add_css_class("video-title-osd");
    title.set_halign(Align::Center);
    card.append(&title);

    let sub = Label::new(Some(&format!(
        "You have v{}. Install {latest} and restart now?",
        crate::updater::CURRENT_VERSION
    )));
    sub.add_css_class("hero-subtitle");
    sub.set_halign(Align::Center);
    card.append(&sub);

    let btns = GtkBox::new(Orientation::Horizontal, spx(14, scale));
    btns.set_halign(Align::Center);
    btns.set_margin_top(spx(8, scale));

    let later_btn = Button::with_label("Later");
    later_btn.add_css_class("tv-btn");
    let install_btn = Button::with_label(if asset_url.is_some() {
        "Install Update"
    } else {
        "Open Release"
    });
    install_btn.add_css_class("tv-btn");
    install_btn.add_css_class("tv-btn-primary");
    btns.append(&later_btn);
    btns.append(&install_btn);
    card.append(&btns);

    dialog.set_child(Some(&card));

    {
        let d = dialog.clone();
        later_btn.connect_clicked(move |_| d.close());
    }
    {
        let d = dialog.clone();
        let u = ui.clone();
        let l_btn = later_btn.clone();
        install_btn.connect_clicked(move |btn| {
            let (Some(url), Some(name)) = (asset_url.clone(), asset_name.clone()) else {
                crate::updater::open_url(&page_url);
                d.close();
                return;
            };
            btn.set_sensitive(false);
            l_btn.set_sensitive(false);
            btn.set_label("Downloading…");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::updater::download_and_install(&url, &name));
            });
            let d_cb = d.clone();
            let u_cb = u.clone();
            let b_cb = btn.clone();
            let l_cb = l_btn.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || match rx.try_recv() {
                Ok(Ok(exe)) => {
                    b_cb.set_label("Restarting…");
                    crate::updater::relaunch_now(&exe);
                    glib::ControlFlow::Break
                }
                Ok(Err(err)) => {
                    b_cb.set_sensitive(true);
                    l_cb.set_sensitive(true);
                    b_cb.set_label("Install Update");
                    d_cb.close();
                    show_toast(&u_cb, &format!("Update failed: {err}"));
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    b_cb.set_sensitive(true);
                    l_cb.set_sensitive(true);
                    d_cb.close();
                    glib::ControlFlow::Break
                }
            });
        });
    }
    {
        let d = dialog.clone();
        let keys = EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == Key::Escape {
                d.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        dialog.add_controller(keys);
    }

    #[cfg(windows)]
    {
        let rad = spx(26, scale);
        let last_geom = Cell::new((0i32, 0i32, 0i32));
        dialog.add_tick_callback(move |d, _| {
            let key = (d.width(), d.height(), d.scale_factor());
            if key.0 > 0 && key.1 > 0 && last_geom.get() != key {
                last_geom.set(key);
                crate::win_video::clip_native_rounded(d, rad);
            }
            glib::ControlFlow::Continue
        });
    }

    dialog.present();
    install_btn.grab_focus();
}

fn show_exit_prompt(ui: &UiRefs) {
    let scale = ui.ui_scale.get();
    let dialog = gtk4::Window::builder()
        .transient_for(&ui.window)
        .modal(true)
        .decorated(false)
        .resizable(false)
        .title("Quit SpinDeck?")
        .build();
    dialog.add_css_class("exit-dialog");

    let card = GtkBox::new(Orientation::Vertical, spx(16, scale));
    card.add_css_class("remote-drawer");

    let title = Label::new(Some("Quit SpinDeck?"));
    title.add_css_class("video-title-osd");
    title.set_halign(Align::Center);
    card.append(&title);

    let sub = Label::new(Some("Are you sure you want to exit?"));
    sub.add_css_class("hero-subtitle");
    sub.set_halign(Align::Center);
    card.append(&sub);

    let btns = GtkBox::new(Orientation::Horizontal, spx(14, scale));
    btns.set_halign(Align::Center);
    btns.set_margin_top(spx(8, scale));

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.add_css_class("tv-btn");
    let quit_btn = Button::with_label("Quit");
    quit_btn.add_css_class("tv-btn");
    quit_btn.add_css_class("tv-btn-primary");
    btns.append(&cancel_btn);
    btns.append(&quit_btn);
    card.append(&btns);

    dialog.set_child(Some(&card));

    {
        let d = dialog.clone();
        cancel_btn.connect_clicked(move |_| d.close());
    }
    {
        let d = dialog.clone();
        let w = ui.window.clone();
        quit_btn.connect_clicked(move |_| {
            d.close();
            w.close();
        });
    }
    {
        let d = dialog.clone();
        let keys = EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == Key::Escape {
                d.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
    }

    #[cfg(windows)]
    {
        let rad = spx(26, scale);
        let last_geom = Cell::new((0i32, 0i32, 0i32));
        dialog.add_tick_callback(move |d, _| {
            let key = (d.width(), d.height(), d.scale_factor());
            if key.0 > 0 && key.1 > 0 && last_geom.get() != key {
                last_geom.set(key);
                crate::win_video::clip_native_rounded(d, rad);
            }
            glib::ControlFlow::Continue
        });
    }

    dialog.present();
    cancel_btn.grab_focus();
}

fn cycle_nav_tab(ui: &UiRefs, delta: isize) {
    let tabs = [
        &ui.nav_home_btn,
        &ui.nav_discs_btn,
        &ui.nav_videos_btn,
        &ui.nav_music_btn,
        &ui.nav_settings_btn,
    ];
    let (screen, filter) = {
        let st = ui.state.borrow();
        (st.screen, st.filter)
    };
    let cur: isize = match screen {
        ActiveScreen::Home => 0,
        ActiveScreen::Library => match filter {
            MediaFilter::Discs => 1,
            MediaFilter::Videos | MediaFilter::All => 2,
            MediaFilter::Music => 3,
        },
        ActiveScreen::Settings => 4,
        ActiveScreen::Audio => 3,
        ActiveScreen::Video | ActiveScreen::FileBrowser => 0,
    };
    let len = tabs.len() as isize;
    let next = (cur + delta).rem_euclid(len) as usize;
    tabs[next].emit_clicked();
}

fn focus_tab_content(ui: &UiRefs) {
    let screen = ui.state.borrow().screen;
    if screen == ActiveScreen::Library {
        if let Some(child) = ui.lib_flow.child_at_index(0) {
            if let Some(inner) = child.child() {
                if inner.is_focusable() {
                    inner.grab_focus();
                    return;
                }
            }
            child.grab_focus();
            return;
        }
    }
    if let Some(page) = ui.stack.visible_child() {
        let _ = page.child_focus(gtk4::DirectionType::TabForward);
    }
}

fn focus_active_nav_tab(ui: &UiRefs) {
    let (screen, filter) = {
        let st = ui.state.borrow();
        (st.screen, st.filter)
    };
    let target = match screen {
        ActiveScreen::Home => &ui.nav_home_btn,
        ActiveScreen::Library => match filter {
            MediaFilter::Discs => &ui.nav_discs_btn,
            MediaFilter::Videos => &ui.nav_videos_btn,
            MediaFilter::Music => &ui.nav_music_btn,
            MediaFilter::All => &ui.nav_videos_btn,
        },
        ActiveScreen::Settings => &ui.nav_settings_btn,
        ActiveScreen::Audio => &ui.nav_music_btn,
        ActiveScreen::Video | ActiveScreen::FileBrowser => &ui.nav_home_btn,
    };
    target.grab_focus();
}

fn active_focus_window(ui: &UiRefs) -> gtk4::Window {
    #[cfg(windows)]
    if ui.state.borrow().screen == ActiveScreen::Video && ui.osd_window.is_visible() {
        return ui.osd_window.clone();
    }
    ui.window.clone().upcast::<gtk4::Window>()
}

fn video_viewport_size(ui: &UiRefs) -> (f64, f64) {
    #[cfg(not(windows))]
    {
        (ui.gl_area.width() as f64, ui.gl_area.height() as f64)
    }
    #[cfg(windows)]
    {
        let w = ui.video_viewport.width().max(ui.window.width()) as f64;
        let h = ui.video_viewport.height().max(ui.window.height()) as f64;
        (w, h)
    }
}

fn attach_video_pointer_controllers(target: &gtk4::Widget, ui: &UiRefs) {
    {
        let u = ui.clone();
        let motion = EventControllerMotion::new();
        motion.connect_motion(move |_, x, y| {
            let (moved, in_video, menu_active, vw, vh) = {
                let mut st = u.state.borrow_mut();
                let moved = match st.last_pointer_pos {
                    Some((lx, ly)) => (x - lx).abs() >= 3.0 || (y - ly).abs() >= 3.0,
                    None => {
                        st.last_pointer_pos = Some((x, y));
                        false
                    }
                };
                if moved {
                    st.last_pointer_pos = Some((x, y));
                    st.touch_osd();
                }
                (
                    moved,
                    st.screen == ActiveScreen::Video,
                    st.disc_menu_active,
                    st.video_width as f64,
                    st.video_height as f64,
                )
            };
            if !moved {
                return;
            }
            show_cursor(&u);
            if in_video {
                if menu_active {
                    let (ww, wh) = video_viewport_size(&u);
                    if let Some((nx, ny)) = map_widget_to_video_norm(x, y, ww, wh, vw, vh) {
                        if let Some(ref mpv) = *u.player.borrow() {
                            mpv.discnav_mouse(false, nx, ny);
                        }
                    }
                } else {
                    u.video_top_rev.set_reveal_child(true);
                    u.video_bot_rev.set_reveal_child(true);
                    sync_win_video_layers(&u);
                }
            }
        });
        target.add_controller(motion);
    }
    {
        let u = ui.clone();
        let click = GestureClick::new();
        click.connect_pressed(move |_, n_press, x, y| {
            let (menu_active, vw, vh) = {
                let mut st = u.state.borrow_mut();
                st.touch_osd();
                (
                    st.disc_menu_active,
                    st.video_width as f64,
                    st.video_height as f64,
                )
            };
            if n_press == 2 && !menu_active {
                toggle_fullscreen(&u.window);
                return;
            }
            if menu_active {
                let (ww, wh) = video_viewport_size(&u);
                if let Some((nx, ny)) = map_widget_to_video_norm(x, y, ww, wh, vw, vh) {
                    if let Some(ref mpv) = *u.player.borrow() {
                        mpv.discnav_mouse(true, nx, ny);
                    }
                }
            } else if let Some(ref mpv) = *u.player.borrow() {
                mpv.toggle_pause();
                u.video_top_rev.set_reveal_child(true);
                u.video_bot_rev.set_reveal_child(true);
                sync_win_video_layers(&u);
            }
        });
        target.add_controller(click);
    }
}

#[cfg(windows)]
fn widget_osd_rect(
    widget: &impl IsA<gtk4::Widget>,
    osd_win: &gtk4::Window,
    scale: i32,
    radius: i32,
) -> Option<crate::win_video::OsdRect> {
    let bounds = widget.compute_bounds(osd_win)?;
    let x1 = (bounds.x() * scale as f32).floor() as i32;
    let y1 = (bounds.y() * scale as f32).floor() as i32;
    let x2 = ((bounds.x() + bounds.width()) * scale as f32).ceil() as i32;
    let y2 = ((bounds.y() + bounds.height()) * scale as f32).ceil() as i32;
    if x2 - x1 < 4 || y2 - y1 < 4 {
        return None;
    }
    Some(crate::win_video::OsdRect {
        x1,
        y1,
        x2,
        y2,
        radius,
    })
}

#[cfg(windows)]
fn sync_win_video_layers(ui: &UiRefs) {
    let (in_video, is_audio_item) = {
        let st = ui.state.borrow();
        let is_audio = st
            .current_target
            .as_ref()
            .map(|t| t.is_audio_only)
            .unwrap_or(false);
        (st.screen == ActiveScreen::Video, is_audio)
    };
    let show_d3d11 = in_video && !is_audio_item;

    let top_on = in_video && ui.video_top_rev.reveals_child();
    let bot_on = in_video && ui.video_bot_rev.reveals_child();
    let tracks_on = in_video && ui.tracks_rev.reveals_child();
    let remote_on = in_video && ui.remote_rev.reveals_child();
    let toast_on = in_video && ui.video_toast_revealer.reveals_child();

    let any_interactive_osd = top_on || bot_on || tracks_on || remote_on;
    let toast_only = !any_interactive_osd && toast_on;
    let want_osd = any_interactive_osd || toast_only;

    if want_osd {
        let mw = ui.window.width();
        let mh = ui.window.height();
        if mw > 0 && mh > 0 {
            let (cur_w, cur_h) = ui.osd_hit_box.size_request();
            if cur_w != mw || cur_h != mh {
                ui.osd_hit_box.set_size_request(mw, mh);
                ui.osd_window.set_default_size(mw, mh);
            }
        }
        if !ui.osd_window.is_visible() {
            ui.osd_window.set_visible(true);
        }
    }

    let osd_hwnd = crate::win_video::hwnd_from_native(&ui.osd_window).unwrap_or(0);
    let mut rects = Vec::new();
    if want_osd && osd_hwnd != 0 {
        let dpi = ui.osd_window.scale_factor().max(1);
        let ui_sc = ui.ui_scale.get();
        let drawer_rad = spx(26, ui_sc) * dpi;
        if top_on {
            if let Some(r) = widget_osd_rect(&ui.video_top_rev, &ui.osd_window, dpi, 0) {
                rects.push(r);
            }
        }
        if bot_on {
            if let Some(r) = widget_osd_rect(&ui.video_bot_rev, &ui.osd_window, dpi, 0) {
                rects.push(r);
            }
        }
        if tracks_on {
            if let Some(r) = widget_osd_rect(&ui.tracks_rev, &ui.osd_window, dpi, drawer_rad) {
                rects.push(r);
            }
        }
        if remote_on {
            if let Some(r) = widget_osd_rect(&ui.remote_rev, &ui.osd_window, dpi, drawer_rad) {
                rects.push(r);
            }
        }
        if toast_on {
            if let Some(mut r) = widget_osd_rect(&ui.video_toast_revealer, &ui.osd_window, dpi, 0) {
                r.radius = (r.y2 - r.y1) / 2;
                rects.push(r);
            }
        }
    }

    if let Ok(mut host_opt) = ui.win_video_host.try_borrow_mut() {
        if let Some(ref mut host) = *host_opt {
            host.sync_video(show_d3d11);
            host.sync_osd(osd_hwnd, want_osd, toast_only, &rects);
        }
    }

    if !want_osd && ui.osd_window.is_visible() {
        ui.osd_window.set_visible(false);
    }
}

#[cfg(not(windows))]
fn sync_win_video_layers(_ui: &UiRefs) {}

fn move_ui_focus(ui: &UiRefs, dir: PadDir) {
    let focus_win = active_focus_window(ui);
    let before = gtk4::prelude::GtkWindowExt::focus(&focus_win);
    if ui.state.borrow().screen == ActiveScreen::FileBrowser {
        if let Some(ref w) = before {
            if ui.file_browser.is_in_grid(w) && ui.file_browser.move_grid_focus(w, dir) {
                return;
            }
        }
    }
    let in_topbar = before
        .as_ref()
        .map(|w| w.is_ancestor(&ui.topbar))
        .unwrap_or(false);

    let gtk_dir = match dir {
        PadDir::Up => gtk4::DirectionType::Up,
        PadDir::Down => gtk4::DirectionType::Down,
        PadDir::Left => gtk4::DirectionType::Left,
        PadDir::Right => gtk4::DirectionType::Right,
    };
    let moved = focus_win.child_focus(gtk_dir);
    let after = gtk4::prelude::GtkWindowExt::focus(&focus_win);
    let stuck = !moved || before == after;

    if stuck && ui.state.borrow().screen == ActiveScreen::FileBrowser {
        if let Some(ref w) = before {
            if ui.file_browser.is_in_grid(w) {
                match dir {
                    PadDir::Left => ui.file_browser.focus_sidebar(),
                    PadDir::Up => ui.file_browser.focus_toolbar(),
                    _ => {}
                }
            } else if ui.file_browser.is_in_sidebar(w) && dir == PadDir::Right {
                ui.file_browser.focus_first();
            } else if ui.file_browser.is_in_toolbar(w) && dir == PadDir::Down {
                ui.file_browser.focus_first();
            }
        }
        return;
    }

    // If pressing Up from outside the top bar can't move any higher (e.g. top row
    // of Library cards, Search box, + Add Folder, or Settings), jump straight to
    // the active top navigation tab so users never get trapped below it.
    if dir == PadDir::Up
        && !in_topbar
        && stuck
        && ui.state.borrow().screen != ActiveScreen::Video
    {
        focus_active_nav_tab(ui);
    }
}

fn apply_accent_theme(ui: &UiRefs, theme: &str) {
    ui.window.remove_css_class("theme-amber");
    ui.window.remove_css_class("theme-emerald");
    #[cfg(windows)]
    {
        ui.osd_window.remove_css_class("theme-amber");
        ui.osd_window.remove_css_class("theme-emerald");
    }
    match theme {
        "amber" => {
            ui.window.add_css_class("theme-amber");
            #[cfg(windows)]
            ui.osd_window.add_css_class("theme-amber");
        }
        "emerald" => {
            ui.window.add_css_class("theme-emerald");
            #[cfg(windows)]
            ui.osd_window.add_css_class("theme-emerald");
        }
        _ => {}
    }
}

#[cfg(not(windows))]
fn extract_native_display(display: &Display) -> Option<crate::mpv::NativeDisplay> {
    use std::ffi::{c_char, c_void, CStr};
    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn g_type_name_from_instance(instance: *mut c_void) -> *const c_char;
    }
    const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();

    unsafe {
        let obj_ptr = display.as_ptr() as *mut c_void;
        if obj_ptr.is_null() {
            return None;
        }
        let type_name_ptr = g_type_name_from_instance(obj_ptr);
        if type_name_ptr.is_null() {
            return None;
        }
        let type_name = CStr::from_ptr(type_name_ptr).to_string_lossy();
        if type_name.contains("Wayland") {
            let sym = dlsym(RTLD_DEFAULT, b"gdk_wayland_display_get_wl_display\0".as_ptr() as *const c_char);
            if !sym.is_null() {
                let f: unsafe extern "C" fn(*mut c_void) -> *mut c_void = std::mem::transmute(sym);
                let wl = f(obj_ptr);
                if !wl.is_null() {
                    return Some(crate::mpv::NativeDisplay::Wayland(wl));
                }
            }
        } else if type_name.contains("X11") {
            let sym = dlsym(RTLD_DEFAULT, b"gdk_x11_display_get_xdisplay\0".as_ptr() as *const c_char);
            if !sym.is_null() {
                let f: unsafe extern "C" fn(*mut c_void) -> *mut c_void = std::mem::transmute(sym);
                let x11 = f(obj_ptr);
                if !x11.is_null() {
                    return Some(crate::mpv::NativeDisplay::X11(x11));
                }
            }
        }
    }
    None
}

fn hide_cursor(ui: &UiRefs) {
    ui.window.add_css_class("cursor-hidden");
    ui.window.set_cursor_from_name(Some("none"));
    #[cfg(not(windows))]
    ui.gl_area.set_cursor_from_name(Some("none"));
    #[cfg(windows)]
    {
        ui.video_viewport.set_cursor_from_name(Some("none"));
        ui.osd_window.add_css_class("cursor-hidden");
        ui.osd_window.set_cursor_from_name(Some("none"));
    }
}

fn show_cursor(ui: &UiRefs) {
    ui.last_input_gamepad.set(false);
    ui.window.remove_css_class("cursor-hidden");
    ui.window.set_cursor_from_name(None);
    #[cfg(not(windows))]
    ui.gl_area.set_cursor_from_name(None);
    #[cfg(windows)]
    {
        ui.video_viewport.set_cursor_from_name(None);
        ui.osd_window.remove_css_class("cursor-hidden");
        ui.osd_window.set_cursor_from_name(None);
    }
}

fn activate_focused_widget(ui: &UiRefs) {
    let focus_win = active_focus_window(ui);
    if let Some(w) = gtk4::prelude::GtkWindowExt::focus(&focus_win) {
        if let Some(se) = w
            .downcast_ref::<SearchEntry>()
            .cloned()
            .or_else(|| {
                w.ancestor(SearchEntry::static_type())
                    .and_then(|p| p.downcast::<SearchEntry>().ok())
            })
        {
            let prompt = se
                .placeholder_text()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Search library…".to_string());
            let ret = se.clone();
            ui.osk
                .open_for(se.upcast::<gtk4::Editable>(), &prompt, move || {
                    ret.grab_focus();
                });
            return;
        }
        if let Some(ent) = w
            .downcast_ref::<Entry>()
            .cloned()
            .or_else(|| {
                w.ancestor(Entry::static_type())
                    .and_then(|p| p.downcast::<Entry>().ok())
            })
        {
            let prompt = ent
                .placeholder_text()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Text input…".to_string());
            let ret = ent.clone();
            ui.osk
                .open_for(ent.upcast::<gtk4::Editable>(), &prompt, move || {
                    ret.grab_focus();
                });
            return;
        }
        if let Some(btn) = w.downcast_ref::<Button>() {
            btn.emit_clicked();
        } else if let Some(child) = w.downcast_ref::<gtk4::FlowBoxChild>() {
            if let Some(inner) = child.child() {
                if let Some(btn) = inner.downcast_ref::<Button>() {
                    btn.emit_clicked();
                } else {
                    let _ = inner.activate();
                }
            }
        } else {
            let _ = w.activate();
        }
    }
}

fn initial_monitor_scale() -> f64 {
    if let Some(display) = Display::default() {
        if let Some(obj) = display.monitors().item(0) {
            if let Ok(mon) = obj.downcast::<gtk4::gdk::Monitor>() {
                let geom = mon.geometry();
                return compute_ui_scale(geom.width(), geom.height());
            }
        }
    }
    1.0
}

fn restyle_subtree(widget: &gtk4::Widget) {
    let classes: Vec<_> = widget
        .css_classes()
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    if !classes.is_empty() {
        let refs: Vec<&str> = classes.iter().map(|s| s.as_str()).collect();
        widget.set_css_classes(&[]);
        widget.set_css_classes(&refs);
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        restyle_subtree(&c);
        child = c.next_sibling();
    }
}

fn load_css(scale: f64) -> CssProvider {
    let provider = CssProvider::new();
    provider.load_from_string(&scale_css(STYLE_CSS, scale));
    if let Some(display) = Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    provider
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_ui_scale_resolutions() {
        assert_eq!(compute_ui_scale(0, 0), 1.0);
        assert_eq!(compute_ui_scale(1280, 780), 1.0);
        assert_eq!(compute_ui_scale(1280, 720), 0.9);
        assert_eq!(compute_ui_scale(1920, 1080), 1.35);
        assert_eq!(compute_ui_scale(1920, 1000), 1.25);
        assert_eq!(compute_ui_scale(2560, 1440), 1.8);
        assert_eq!(compute_ui_scale(3840, 2160), 2.75);
        // Small window clamps at 0.75
        assert_eq!(compute_ui_scale(800, 500), 0.75);
    }

    #[test]
    fn scale_css_preserves_pills_and_hairlines() {
        let css = "font-size: 20px; border: 2px solid #fff; border-radius: 999px; padding: 0px 10px;";
        let scaled = scale_css(css, 1.5);
        assert_eq!(
            scaled,
            "font-size: 30px; border: 2px solid #fff; border-radius: 999px; padding: 0px 15px;"
        );
        let scaled_4k = scale_css("border: 2px solid #fff; font-size: 20px;", 2.0);
        assert_eq!(scaled_4k, "border: 4px solid #fff; font-size: 40px;");
        assert_eq!(scale_css(css, 1.0), css);
    }

    #[test]
    fn repeat_and_shuffle_helpers() {
        assert_eq!(RepeatMode::Off.next(), RepeatMode::All);
        assert_eq!(RepeatMode::All.next(), RepeatMode::One);
        assert_eq!(RepeatMode::One.next(), RepeatMode::Off);
        for seed in 0..20 {
            let next = pick_shuffle_index(5, 2, seed);
            assert!(next < 5);
            assert_ne!(next, 2);
        }
        assert_eq!(pick_shuffle_index(1, 0, 7), 0);
    }
}
