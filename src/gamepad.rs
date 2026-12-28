#[cfg(unix)]
use std::collections::HashMap;
#[cfg(unix)]
use std::fs::{self, File, OpenOptions};
#[cfg(unix)]
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::raw::{c_char, c_int, c_ulong, c_void};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
#[cfg(unix)]
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// Linux evdev constants
const O_NONBLOCK: i32 = 0x800;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0x00;

// Gamepad button codes from <linux/input-event-codes.h>
const BTN_SOUTH: u16 = 0x130; // A
const BTN_EAST: u16 = 0x131; // B
const BTN_NORTH: u16 = 0x133; // X on Xbox / Y on Steam Controller layout
const BTN_WEST: u16 = 0x134; // Y on Xbox / X on Steam Controller layout
const BTN_TL: u16 = 0x136; // LB
const BTN_TR: u16 = 0x137; // RB
const BTN_TL2: u16 = 0x138; // LT / Left Grip fallback
const BTN_TR2: u16 = 0x139; // RT / Right Grip fallback
const BTN_SELECT: u16 = 0x13a; // Back / Select
const BTN_START: u16 = 0x13b; // Start / Menu
const BTN_MODE: u16 = 0x13c; // Steam / Guide button
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;
const BTN_TRIGGER_HAPPY1: u16 = 0x2c0; // Steam Controller left grip on some kernels
const BTN_TRIGGER_HAPPY2: u16 = 0x2c1; // Steam Controller right grip on some kernels

// Absolute axis codes
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02; // Left trigger analog
const ABS_RZ: u16 = 0x05; // Right trigger analog
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const VALVE_VENDOR_ID: u16 = 0x28de;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputEvent {
    tv_sec: i64,
    tv_usec: i64,
    event_type: u16,
    code: u16,
    value: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[cfg(unix)]
extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

#[cfg(unix)]
const fn ior(nr: c_ulong, size: c_ulong) -> c_ulong {
    (2 << 30) | ((b'E' as c_ulong) << 8) | nr | (size << 16)
}

#[cfg(unix)]
const EVIOCGID: c_ulong = ior(0x02, std::mem::size_of::<InputId>() as c_ulong);

#[cfg(unix)]
const fn eviocgname(len: usize) -> c_ulong {
    ior(0x06, len as c_ulong)
}

#[cfg(unix)]
const fn eviocgbit(ev: u16, len: usize) -> c_ulong {
    ior(0x20 + ev as c_ulong, len as c_ulong)
}

#[cfg(unix)]
const fn eviocgabs(abs: u16) -> c_ulong {
    ior(
        0x40 + abs as c_ulong,
        std::mem::size_of::<InputAbsInfo>() as c_ulong,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamepadEvent {
    Connected { name: String, is_steam: bool },
    Disconnected { name: String },
    Dir(Direction),       // D-pad
    StickDir(Direction),  // Left analog stick
    Accept,               // A
    Back,         // B
    ActionX,      // X
    ActionY,      // Y
    Menu,         // Start
    Select,       // Back / Select
    Home,         // Steam / Guide button
    ShoulderPrev, // LB
    ShoulderNext, // RB
    TriggerLeft,  // LT
    TriggerRight, // RT
}

#[derive(Debug, Clone, Default)]
pub struct GamepadStatus {
    pub devices: Vec<String>,
    pub has_steam_controller: bool,
    pub permission_denied: bool,
}

#[cfg(unix)]
struct AxisRange {
    min: i32,
    max: i32,
}

#[cfg(unix)]
impl AxisRange {
    fn normalize(&self, val: i32) -> f32 {
        let span = (self.max - self.min) as f32;
        if span <= 1.0 {
            return 0.0;
        }
        let mid = (self.max as f32 + self.min as f32) * 0.5;
        ((val as f32 - mid) / (span * 0.5)).clamp(-1.0, 1.0)
    }

    fn trigger_ratio(&self, val: i32) -> f32 {
        let span = (self.max - self.min) as f32;
        if span <= 1.0 {
            return 0.0;
        }
        ((val - self.min) as f32 / span).clamp(0.0, 1.0)
    }
}

#[cfg(unix)]
struct OpenDevice {
    name: String,
    is_steam: bool,
    file: File,
    abs_ranges: HashMap<u16, AxisRange>,
    held_dir: Option<Direction>,
    next_repeat: Option<Instant>,
    dir_repeat_count: u32,
    held_stick_dir: Option<Direction>,
    next_stick_repeat: Option<Instant>,
    stick_repeat_count: u32,
    lt_active: bool,
    rt_active: bool,
    stick_x: f32,
    stick_y: f32,
    stick_dirty: bool,
}

#[cfg(unix)]
impl OpenDevice {
    fn update_direction(&mut self, dir: Option<Direction>, tx: &Sender<GamepadEvent>) {
        if dir != self.held_dir {
            self.held_dir = dir;
            self.dir_repeat_count = 0;
            if let Some(d) = dir {
                let _ = tx.send(GamepadEvent::Dir(d));
                self.next_repeat = Some(Instant::now() + INITIAL_REPEAT_DELAY);
            } else {
                self.next_repeat = None;
            }
        }
    }

    fn update_stick_direction(&mut self, dir: Option<Direction>, tx: &Sender<GamepadEvent>) {
        if dir != self.held_stick_dir {
            self.held_stick_dir = dir;
            self.stick_repeat_count = 0;
            if let Some(d) = dir {
                let _ = tx.send(GamepadEvent::StickDir(d));
                self.next_stick_repeat = Some(Instant::now() + INITIAL_REPEAT_DELAY);
            } else {
                self.next_stick_repeat = None;
            }
        }
    }

    fn poll_repeat(&mut self, tx: &Sender<GamepadEvent>) {
        let now = Instant::now();
        if let (Some(d), Some(at)) = (self.held_dir, self.next_repeat) {
            if now >= at {
                let _ = tx.send(GamepadEvent::Dir(d));
                let delay = accelerated_repeat_interval(self.dir_repeat_count);
                self.dir_repeat_count = self.dir_repeat_count.saturating_add(1);
                self.next_repeat = Some(now + delay);
            }
        }
        if let (Some(d), Some(at)) = (self.held_stick_dir, self.next_stick_repeat) {
            if now >= at {
                let _ = tx.send(GamepadEvent::StickDir(d));
                let delay = accelerated_repeat_interval(self.stick_repeat_count);
                self.stick_repeat_count = self.stick_repeat_count.saturating_add(1);
                self.next_stick_repeat = Some(now + delay);
            }
        }
    }

    fn handle_event(&mut self, ev: InputEvent, tx: &Sender<GamepadEvent>) {
        match ev.event_type {
            EV_SYN if ev.code == SYN_REPORT => {
                if self.stick_dirty {
                    self.stick_dirty = false;
                    let dir = stick_to_direction_hysteresis(
                        self.stick_x,
                        self.stick_y,
                        self.held_stick_dir,
                    );
                    self.update_stick_direction(dir, tx);
                }
            }
            EV_KEY => {
                let pressed = ev.value == 1;
                let released = ev.value == 0;
                match ev.code {
                    BTN_DPAD_UP => {
                        if pressed {
                            self.update_direction(Some(Direction::Up), tx);
                        } else if released && self.held_dir == Some(Direction::Up) {
                            self.update_direction(None, tx);
                        }
                    }
                    BTN_DPAD_DOWN => {
                        if pressed {
                            self.update_direction(Some(Direction::Down), tx);
                        } else if released && self.held_dir == Some(Direction::Down) {
                            self.update_direction(None, tx);
                        }
                    }
                    BTN_DPAD_LEFT => {
                        if pressed {
                            self.update_direction(Some(Direction::Left), tx);
                        } else if released && self.held_dir == Some(Direction::Left) {
                            self.update_direction(None, tx);
                        }
                    }
                    BTN_DPAD_RIGHT => {
                        if pressed {
                            self.update_direction(Some(Direction::Right), tx);
                        } else if released && self.held_dir == Some(Direction::Right) {
                            self.update_direction(None, tx);
                        }
                    }
                    _ if pressed => {
                        if let Some(action) = map_button_press(ev.code) {
                            let _ = tx.send(action);
                        }
                    }
                    _ => {}
                }
            }
            EV_ABS => match ev.code {
                ABS_HAT0X => {
                    let dir = if ev.value < 0 {
                        Some(Direction::Left)
                    } else if ev.value > 0 {
                        Some(Direction::Right)
                    } else {
                        None
                    };
                    if dir.is_some()
                        || matches!(self.held_dir, Some(Direction::Left | Direction::Right))
                    {
                        self.update_direction(dir, tx);
                    }
                }
                ABS_HAT0Y => {
                    let dir = if ev.value < 0 {
                        Some(Direction::Up)
                    } else if ev.value > 0 {
                        Some(Direction::Down)
                    } else {
                        None
                    };
                    if dir.is_some()
                        || matches!(self.held_dir, Some(Direction::Up | Direction::Down))
                    {
                        self.update_direction(dir, tx);
                    }
                }
                ABS_X => {
                    if let Some(r) = self.abs_ranges.get(&ABS_X) {
                        self.stick_x = r.normalize(ev.value);
                        self.stick_dirty = true;
                    }
                }
                ABS_Y => {
                    if let Some(r) = self.abs_ranges.get(&ABS_Y) {
                        self.stick_y = r.normalize(ev.value);
                        self.stick_dirty = true;
                    }
                }
                ABS_Z => {
                    let ratio = self
                        .abs_ranges
                        .get(&ABS_Z)
                        .map(|r| r.trigger_ratio(ev.value))
                        .unwrap_or(0.0);
                    if ratio > 0.65 && !self.lt_active {
                        self.lt_active = true;
                        let _ = tx.send(GamepadEvent::TriggerLeft);
                    } else if ratio < 0.30 {
                        self.lt_active = false;
                    }
                }
                ABS_RZ => {
                    let ratio = self
                        .abs_ranges
                        .get(&ABS_RZ)
                        .map(|r| r.trigger_ratio(ev.value))
                        .unwrap_or(0.0);
                    if ratio > 0.65 && !self.rt_active {
                        self.rt_active = true;
                        let _ = tx.send(GamepadEvent::TriggerRight);
                    } else if ratio < 0.30 {
                        self.rt_active = false;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}

pub fn map_button_press(code: u16) -> Option<GamepadEvent> {
    match code {
        BTN_SOUTH => Some(GamepadEvent::Accept),
        BTN_EAST => Some(GamepadEvent::Back),
        BTN_NORTH => Some(GamepadEvent::ActionX), // Linux BTN_X == BTN_NORTH (0x133)
        BTN_WEST => Some(GamepadEvent::ActionY),  // Linux BTN_Y == BTN_WEST (0x134)
        BTN_START => Some(GamepadEvent::Menu),
        BTN_SELECT => Some(GamepadEvent::Select),
        BTN_MODE => Some(GamepadEvent::Home),
        BTN_TL | BTN_TRIGGER_HAPPY1 => Some(GamepadEvent::ShoulderPrev),
        BTN_TR | BTN_TRIGGER_HAPPY2 => Some(GamepadEvent::ShoulderNext),
        BTN_TL2 => Some(GamepadEvent::TriggerLeft),
        BTN_TR2 => Some(GamepadEvent::TriggerRight),
        _ => None,
    }
}

const INITIAL_REPEAT_DELAY: Duration = Duration::from_millis(320);

/// Returns a progressively shorter repeat interval the longer a direction is held,
/// so cursor navigation speeds up naturally instead of crawling at one speed.
pub fn accelerated_repeat_interval(repeat_count: u32) -> Duration {
    match repeat_count {
        0..=2 => Duration::from_millis(115),
        3..=7 => Duration::from_millis(70),
        _ => Duration::from_millis(38),
    }
}

#[cfg(test)]
pub fn stick_to_direction(x: f32, y: f32) -> Option<Direction> {
    stick_to_direction_hysteresis(x, y, None)
}

pub fn stick_to_direction_hysteresis(
    x: f32,
    y: f32,
    current: Option<Direction>,
) -> Option<Direction> {
    const PRESS_DEADZONE: f32 = 0.58;
    const RELEASE_DEADZONE: f32 = 0.34;
    let threshold = if current.is_some() {
        RELEASE_DEADZONE
    } else {
        PRESS_DEADZONE
    };
    let ax = x.abs();
    let ay = y.abs();
    if ax < threshold && ay < threshold {
        return None;
    }
    if ax > ay {
        if x < 0.0 {
            Some(Direction::Left)
        } else {
            Some(Direction::Right)
        }
    } else if y < 0.0 {
        Some(Direction::Up)
    } else {
        Some(Direction::Down)
    }
}

pub fn is_steam_controller_id(vendor: u16, name: &str) -> bool {
    if vendor == VALVE_VENDOR_ID {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("steam controller") || lower.contains("valve software steam")
}

#[cfg(unix)]
fn test_bit(bits: &[u8], bit: u16) -> bool {
    let idx = (bit / 8) as usize;
    let shift = bit % 8;
    bits.get(idx).map(|b| (b & (1 << shift)) != 0).unwrap_or(false)
}

#[cfg(unix)]
fn inspect_and_open(path: &PathBuf) -> Result<Option<OpenDevice>, io::Error> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)?;
    let fd = file.as_raw_fd();

    let mut id = InputId::default();
    let id_rc = unsafe { ioctl(fd, EVIOCGID, &mut id as *mut InputId) };
    if id_rc < 0 {
        return Ok(None);
    }

    let mut name_buf = [0u8; 256];
    let name_len = unsafe { ioctl(fd, eviocgname(name_buf.len()), name_buf.as_mut_ptr() as *mut c_char) };
    let name = if name_len > 0 {
        let slice = &name_buf[..(name_len as usize).min(name_buf.len())];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..end]).trim().to_string()
    } else {
        String::new()
    };

    // Check capability bits: must look like a gamepad (BTN_SOUTH/BTN_GAMEPAD) or Steam Controller
    let mut key_bits = [0u8; 96]; // enough for codes up to 0x2ff
    let key_rc = unsafe { ioctl(fd, eviocgbit(EV_KEY, key_bits.len()), key_bits.as_mut_ptr() as *mut c_void) };
    if key_rc < 0 {
        return Ok(None);
    }

    let is_steam = is_steam_controller_id(id.vendor, &name);
    let has_gamepad_btn = test_bit(&key_bits, BTN_SOUTH) || test_bit(&key_bits, BTN_START);

    // Filter out hid-steam's Lizard-mode keyboard/mouse child nodes; only open the gamepad node
    if !has_gamepad_btn {
        return Ok(None);
    }
    if is_steam && !test_bit(&key_bits, BTN_SOUTH) {
        return Ok(None);
    }

    let mut abs_bits = [0u8; 8];
    let mut abs_ranges = HashMap::new();
    let abs_rc = unsafe { ioctl(fd, eviocgbit(EV_ABS, abs_bits.len()), abs_bits.as_mut_ptr() as *mut c_void) };
    if abs_rc >= 0 {
        for code in [ABS_X, ABS_Y, ABS_Z, ABS_RZ, ABS_HAT0X, ABS_HAT0Y] {
            if test_bit(&abs_bits, code) {
                let mut info = InputAbsInfo::default();
                let rc = unsafe { ioctl(fd, eviocgabs(code), &mut info as *mut InputAbsInfo) };
                if rc >= 0 {
                    abs_ranges.insert(
                        code,
                        AxisRange {
                            min: info.minimum,
                            max: info.maximum,
                        },
                    );
                }
            }
        }
    }

    let display_name = if name.is_empty() {
        if is_steam {
            "Steam Controller".to_string()
        } else {
            "Gamepad".to_string()
        }
    } else {
        name
    };

    Ok(Some(OpenDevice {
        name: display_name,
        is_steam,
        file,
        abs_ranges,
        held_dir: None,
        next_repeat: None,
        dir_repeat_count: 0,
        held_stick_dir: None,
        next_stick_repeat: None,
        stick_repeat_count: 0,
        lt_active: false,
        rt_active: false,
        stick_x: 0.0,
        stick_y: 0.0,
        stick_dirty: false,
    }))
}

pub struct GamepadHandle {
    pub rx: Receiver<GamepadEvent>,
    status: Arc<Mutex<GamepadStatus>>,
}

impl GamepadHandle {
    pub fn status(&self) -> GamepadStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

#[cfg(unix)]
pub fn start_gamepad_monitor() -> GamepadHandle {
    let (tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(GamepadStatus::default()));
    let status_bg = status.clone();

    thread::spawn(move || {
        let mut devices: HashMap<PathBuf, OpenDevice> = HashMap::new();
        let mut last_scan = Instant::now() - Duration::from_secs(10);
        let mut raw_buf = [0u8; std::mem::size_of::<InputEvent>() * 16];

        loop {
            if last_scan.elapsed() >= Duration::from_secs(2) {
                last_scan = Instant::now();
                let mut permission_denied = false;
                if let Ok(entries) = fs::read_dir("/dev/input") {
                    for entry in entries.flatten() {
                        let fname = entry.file_name().to_string_lossy().to_string();
                        if !fname.starts_with("event") {
                            continue;
                        }
                        let path = entry.path();
                        if devices.contains_key(&path) {
                            continue;
                        }
                        match inspect_and_open(&path) {
                            Ok(Some(dev)) => {
                                let _ = tx.send(GamepadEvent::Connected {
                                    name: dev.name.clone(),
                                    is_steam: dev.is_steam,
                                });
                                devices.insert(path, dev);
                            }
                            Ok(None) => {}
                            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                                permission_denied = true;
                            }
                            Err(_) => {}
                        }
                    }
                }
                update_status(&status_bg, &devices, permission_denied);
            }

            let mut disconnected = Vec::new();
            for (path, dev) in devices.iter_mut() {
                loop {
                    match dev.file.read(&mut raw_buf) {
                        Ok(n) if n >= std::mem::size_of::<InputEvent>() => {
                            let ev_size = std::mem::size_of::<InputEvent>();
                            let count = n / ev_size;
                            for i in 0..count {
                                let start = i * ev_size;
                                let ev = unsafe {
                                    std::ptr::read_unaligned(
                                        raw_buf[start..].as_ptr() as *const InputEvent,
                                    )
                                };
                                dev.handle_event(ev, &tx);
                            }
                        }
                        Ok(_) => break,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            disconnected.push(path.clone());
                            break;
                        }
                    }
                }
                dev.poll_repeat(&tx);
            }

            if !disconnected.is_empty() {
                for p in disconnected {
                    if let Some(dev) = devices.remove(&p) {
                        let _ = tx.send(GamepadEvent::Disconnected { name: dev.name });
                    }
                }
                let prev_perm = status_bg
                    .lock()
                    .map(|s| s.permission_denied)
                    .unwrap_or(false);
                update_status(&status_bg, &devices, prev_perm);
            }

            thread::sleep(Duration::from_millis(16));
        }
    });

    GamepadHandle { rx, status }
}

#[cfg(unix)]
fn update_status(
    status: &Arc<Mutex<GamepadStatus>>,
    devices: &HashMap<PathBuf, OpenDevice>,
    permission_denied: bool,
) {
    if let Ok(mut st) = status.lock() {
        st.devices = devices.values().map(|d| d.name.clone()).collect();
        st.devices.sort();
        st.has_steam_controller = devices.values().any(|d| d.is_steam);
        st.permission_denied = permission_denied && devices.is_empty();
    }
}

#[cfg(windows)]
pub fn start_gamepad_monitor() -> GamepadHandle {
    use std::os::raw::{c_char, c_void};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputGamepad {
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        thumb_lx: i16,
        thumb_ly: i16,
        thumb_rx: i16,
        thumb_ry: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputState {
        packet_number: u32,
        gamepad: XInputGamepad,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

    const XINPUT_DPAD_UP: u16 = 0x0001;
    const XINPUT_DPAD_DOWN: u16 = 0x0002;
    const XINPUT_DPAD_LEFT: u16 = 0x0004;
    const XINPUT_DPAD_RIGHT: u16 = 0x0008;
    const XINPUT_START: u16 = 0x0010;
    const XINPUT_BACK: u16 = 0x0020;
    const XINPUT_LB: u16 = 0x0100;
    const XINPUT_RB: u16 = 0x0200;
    const XINPUT_A: u16 = 0x1000;
    const XINPUT_B: u16 = 0x2000;
    const XINPUT_X: u16 = 0x4000;
    const XINPUT_Y: u16 = 0x8000;

    let (tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(GamepadStatus::default()));
    let status_bg = status.clone();

    thread::spawn(move || {
        let get_state: Option<XInputGetStateFn> = unsafe {
            let dll = LoadLibraryA(b"xinput1_4.dll\0".as_ptr() as *const c_char);
            if dll.is_null() {
                None
            } else {
                let proc = GetProcAddress(dll, b"XInputGetState\0".as_ptr() as *const c_char);
                if proc.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<*mut c_void, XInputGetStateFn>(proc))
                }
            }
        };
        let Some(xinput_get_state) = get_state else {
            return;
        };

        let mut connected = [false; 4];
        let mut prev_buttons = [0u16; 4];
        let mut prev_lt = [false; 4];
        let mut prev_rt = [false; 4];
        let mut held_dir: [Option<Direction>; 4] = [None; 4];
        let mut next_repeat: [Option<Instant>; 4] = [None; 4];
        let mut repeat_count = [0u32; 4];
        let mut held_stick: [Option<Direction>; 4] = [None; 4];
        let mut next_stick_repeat: [Option<Instant>; 4] = [None; 4];
        let mut stick_repeat_count = [0u32; 4];

        loop {
            let now = Instant::now();
            let mut active_names = Vec::new();
            for i in 0..4u32 {
                let idx = i as usize;
                let mut state = XInputState::default();
                let rc = unsafe { xinput_get_state(i, &mut state) };
                if rc != 0 {
                    if connected[idx] {
                        connected[idx] = false;
                        prev_buttons[idx] = 0;
                        held_dir[idx] = None;
                        held_stick[idx] = None;
                        let _ = tx.send(GamepadEvent::Disconnected {
                            name: format!("XInput Controller {}", i + 1),
                        });
                    }
                    continue;
                }
                if !connected[idx] {
                    connected[idx] = true;
                    let _ = tx.send(GamepadEvent::Connected {
                        name: format!("XInput Controller {}", i + 1),
                        is_steam: false,
                    });
                }
                active_names.push(format!("XInput Controller {}", i + 1));

                let b = state.gamepad.buttons;
                let pressed = b & !prev_buttons[idx];
                prev_buttons[idx] = b;

                for (mask, ev) in [
                    (XINPUT_A, GamepadEvent::Accept),
                    (XINPUT_B, GamepadEvent::Back),
                    (XINPUT_X, GamepadEvent::ActionX),
                    (XINPUT_Y, GamepadEvent::ActionY),
                    (XINPUT_START, GamepadEvent::Menu),
                    (XINPUT_BACK, GamepadEvent::Select),
                    (XINPUT_LB, GamepadEvent::ShoulderPrev),
                    (XINPUT_RB, GamepadEvent::ShoulderNext),
                ] {
                    if pressed & mask != 0 {
                        let _ = tx.send(ev);
                    }
                }

                let lt = state.gamepad.left_trigger > 160;
                if lt && !prev_lt[idx] {
                    let _ = tx.send(GamepadEvent::TriggerLeft);
                }
                prev_lt[idx] = lt;

                let rt = state.gamepad.right_trigger > 160;
                if rt && !prev_rt[idx] {
                    let _ = tx.send(GamepadEvent::TriggerRight);
                }
                prev_rt[idx] = rt;

                let dpad = if b & XINPUT_DPAD_UP != 0 {
                    Some(Direction::Up)
                } else if b & XINPUT_DPAD_DOWN != 0 {
                    Some(Direction::Down)
                } else if b & XINPUT_DPAD_LEFT != 0 {
                    Some(Direction::Left)
                } else if b & XINPUT_DPAD_RIGHT != 0 {
                    Some(Direction::Right)
                } else {
                    None
                };
                if dpad != held_dir[idx] {
                    held_dir[idx] = dpad;
                    repeat_count[idx] = 0;
                    if let Some(d) = dpad {
                        let _ = tx.send(GamepadEvent::Dir(d));
                        next_repeat[idx] = Some(now + INITIAL_REPEAT_DELAY);
                    } else {
                        next_repeat[idx] = None;
                    }
                } else if let (Some(d), Some(at)) = (held_dir[idx], next_repeat[idx]) {
                    if now >= at {
                        let _ = tx.send(GamepadEvent::Dir(d));
                        let delay = accelerated_repeat_interval(repeat_count[idx]);
                        repeat_count[idx] = repeat_count[idx].saturating_add(1);
                        next_repeat[idx] = Some(now + delay);
                    }
                }

                let sx = state.gamepad.thumb_lx as f32 / 32767.0;
                let sy = -(state.gamepad.thumb_ly as f32 / 32767.0);
                let sdir = stick_to_direction_hysteresis(sx, sy, held_stick[idx]);
                if sdir != held_stick[idx] {
                    held_stick[idx] = sdir;
                    stick_repeat_count[idx] = 0;
                    if let Some(d) = sdir {
                        let _ = tx.send(GamepadEvent::StickDir(d));
                        next_stick_repeat[idx] = Some(now + INITIAL_REPEAT_DELAY);
                    } else {
                        next_stick_repeat[idx] = None;
                    }
                } else if let (Some(d), Some(at)) = (held_stick[idx], next_stick_repeat[idx]) {
                    if now >= at {
                        let _ = tx.send(GamepadEvent::StickDir(d));
                        let delay = accelerated_repeat_interval(stick_repeat_count[idx]);
                        stick_repeat_count[idx] = stick_repeat_count[idx].saturating_add(1);
                        next_stick_repeat[idx] = Some(now + delay);
                    }
                }
            }

            if let Ok(mut st) = status_bg.lock() {
                st.devices = active_names;
                st.has_steam_controller = false;
                st.permission_denied = false;
            }
            thread::sleep(Duration::from_millis(16));
        }
    });

    GamepadHandle { rx, status }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_steam_controller() {
        assert!(is_steam_controller_id(0x28de, "Valve Software Steam Controller"));
        assert!(is_steam_controller_id(0x28de, "Wireless Steam Controller"));
        assert!(is_steam_controller_id(0x0000, "Steam Controller"));
        assert!(!is_steam_controller_id(0x045e, "Xbox Wireless Controller"));
    }

    #[test]
    fn deadzone_and_direction_mapping() {
        assert_eq!(stick_to_direction(0.1, 0.2), None);
        assert_eq!(stick_to_direction(0.55, 0.0), None);
        assert_eq!(
            stick_to_direction_hysteresis(0.45, 0.0, Some(Direction::Right)),
            Some(Direction::Right)
        );
        assert_eq!(
            stick_to_direction_hysteresis(0.25, 0.0, Some(Direction::Right)),
            None
        );
        assert_eq!(stick_to_direction(-0.9, 0.2), Some(Direction::Left));
        assert_eq!(stick_to_direction(0.8, 0.1), Some(Direction::Right));
        assert_eq!(stick_to_direction(0.1, -0.85), Some(Direction::Up));
        assert_eq!(stick_to_direction(0.1, 0.85), Some(Direction::Down));
    }

    #[test]
    fn repeat_interval_accelerates() {
        assert!(accelerated_repeat_interval(0) > accelerated_repeat_interval(4));
        assert!(accelerated_repeat_interval(4) > accelerated_repeat_interval(10));
        assert_eq!(accelerated_repeat_interval(12), Duration::from_millis(38));
    }

    #[test]
    fn button_mappings() {
        assert_eq!(map_button_press(BTN_SOUTH), Some(GamepadEvent::Accept));
        assert_eq!(map_button_press(BTN_EAST), Some(GamepadEvent::Back));
        assert_eq!(map_button_press(BTN_NORTH), Some(GamepadEvent::ActionX));
        assert_eq!(map_button_press(BTN_WEST), Some(GamepadEvent::ActionY));
        assert_eq!(map_button_press(BTN_MODE), Some(GamepadEvent::Home));
        assert_eq!(map_button_press(BTN_START), Some(GamepadEvent::Menu));
        assert_eq!(map_button_press(BTN_SELECT), Some(GamepadEvent::Select));
    }
}
