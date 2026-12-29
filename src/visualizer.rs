use std::f32::consts::PI;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const FFT_SIZE: usize = 1024;
pub const HOP_SIZE: usize = 256;
pub const NUM_BANDS: usize = 48;
const SAMPLE_RATE: f32 = 44_100.0;

#[derive(Clone, Debug)]
pub struct SpectrumSnapshot {
    pub bands: [f32; NUM_BANDS],
    pub bass: f32,
}

impl Default for SpectrumSnapshot {
    fn default() -> Self {
        Self {
            bands: [0.0; NUM_BANDS],
            bass: 0.0,
        }
    }
}

/// Captures real PCM audio from the system's default output monitor
/// (PipeWire/PulseAudio on Linux, WASAPI loopback on Windows) and computes
/// a genuine Hann-windowed radix-2 Cooley-Tukey FFT spectrum.
pub struct AudioVisualizer {
    active: Arc<AtomicBool>,
    data: Arc<Mutex<SpectrumSnapshot>>,
}

impl AudioVisualizer {
    pub fn start() -> Self {
        let active = Arc::new(AtomicBool::new(false));
        let data = Arc::new(Mutex::new(SpectrumSnapshot::default()));
        let active_bg = active.clone();
        let data_bg = data.clone();

        thread::spawn(move || {
            #[cfg(unix)]
            run_unix_capture_loop(active_bg, data_bg);
            #[cfg(windows)]
            run_windows_wasapi_loop(active_bg, data_bg);
        });

        Self { active, data }
    }

    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> SpectrumSnapshot {
        self.data.lock().map(|d| d.clone()).unwrap_or_default()
    }
}

fn decay_spectrum(
    smoothed: &mut [f32; NUM_BANDS],
    smooth_bass: &mut f32,
    data: &Arc<Mutex<SpectrumSnapshot>>,
    factor: f32,
) -> bool {
    let mut any_nonzero = false;
    for v in smoothed.iter_mut() {
        *v *= factor;
        if *v < 0.005 {
            *v = 0.0;
        } else {
            any_nonzero = true;
        }
    }
    *smooth_bass *= factor;
    if *smooth_bass < 0.005 {
        *smooth_bass = 0.0;
    }
    if let Ok(mut d) = data.lock() {
        d.bands = *smoothed;
        d.bass = *smooth_bass;
    }
    any_nonzero
}

fn smooth_and_publish(
    raw: &SpectrumSnapshot,
    smoothed: &mut [f32; NUM_BANDS],
    smooth_bass: &mut f32,
    data: &Arc<Mutex<SpectrumSnapshot>>,
) {
    // Tuned for ~172-187 Hz hop rate: snappy attack, velvety decay
    for i in 0..NUM_BANDS {
        let target = raw.bands[i];
        let alpha = if target > smoothed[i] { 0.42 } else { 0.11 };
        smoothed[i] = smoothed[i] + (target - smoothed[i]) * alpha;
    }
    let bass_alpha = if raw.bass > *smooth_bass { 0.36 } else { 0.09 };
    *smooth_bass = *smooth_bass + (raw.bass - *smooth_bass) * bass_alpha;

    if let Ok(mut d) = data.lock() {
        d.bands = *smoothed;
        d.bass = *smooth_bass;
    }
}

#[cfg(unix)]
fn run_unix_capture_loop(active_bg: Arc<AtomicBool>, data_bg: Arc<Mutex<SpectrumSnapshot>>) {
    let mut child: Option<Child> = None;
    let mut buf = [0u8; HOP_SIZE * 2];
    let mut samples = [0.0f32; FFT_SIZE];
    let mut smoothed = [0.0f32; NUM_BANDS];
    let mut smooth_bass = 0.0f32;

    loop {
        if !active_bg.load(Ordering::Relaxed) {
            if let Some(mut c) = child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let any_nonzero = decay_spectrum(&mut smoothed, &mut smooth_bass, &data_bg, 0.78);
            thread::sleep(Duration::from_millis(if any_nonzero { 30 } else { 120 }));
            continue;
        }

        if child.is_none() {
            child = spawn_monitor_capture();
            if child.is_none() {
                thread::sleep(Duration::from_millis(800));
                continue;
            }
        }

        let read_ok = if let Some(ref mut c) = child {
            if let Some(ref mut out) = c.stdout {
                out.read_exact(&mut buf).is_ok()
            } else {
                false
            }
        } else {
            false
        };

        if !read_ok {
            if let Some(mut c) = child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            thread::sleep(Duration::from_millis(300));
            continue;
        }

        // Sliding 256-sample hop (~5.8ms, ~172 FFT updates/sec) into the 1024-sample window
        samples.copy_within(HOP_SIZE..FFT_SIZE, 0);
        let tail = FFT_SIZE - HOP_SIZE;
        for (i, chunk) in buf.chunks_exact(2).enumerate() {
            samples[tail + i] = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0;
        }

        let raw = compute_spectrum_with_rate(&samples, SAMPLE_RATE);
        smooth_and_publish(&raw, &mut smoothed, &mut smooth_bass, &data_bg);
    }
}

#[cfg(unix)]
fn spawn_monitor_capture() -> Option<Child> {
    // Prefer parec (PulseAudio / pipewire-pulse) capturing the default sink monitor
    if let Ok(c) = Command::new("parec")
        .args([
            "--raw",
            "--format=s16le",
            "--channels=1",
            "--rate=44100",
            "--latency-msec=12",
            "-d",
            "@DEFAULT_MONITOR@",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        return Some(c);
    }

    // Fallback to PipeWire pw-record if parec is unavailable
    Command::new("pw-record")
        .args([
            "--raw",
            "--format=s16",
            "--channels=1",
            "--rate=44100",
            "-P",
            "{ stream.capture.sink=true }",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Float32,
    Int16,
    Int24,
    Int32,
}

/// Decodes interleaved multi-channel PCM/float frames into downmixed mono `f32` samples.
pub fn decode_interleaved_to_mono(
    bytes: &[u8],
    frames: usize,
    channels: usize,
    format: SampleFormat,
    out: &mut Vec<f32>,
) {
    if frames == 0 || channels == 0 {
        return;
    }
    let bps = match format {
        SampleFormat::Float32 | SampleFormat::Int32 => 4usize,
        SampleFormat::Int24 => 3usize,
        SampleFormat::Int16 => 2usize,
    };
    let frame_bytes = channels.saturating_mul(bps);
    if frame_bytes == 0 {
        return;
    }
    let avail_frames = (bytes.len() / frame_bytes).min(frames);
    let inv_ch = 1.0 / channels as f32;
    out.reserve(avail_frames);

    for f in 0..avail_frames {
        let base = f * frame_bytes;
        let mut sum = 0.0f32;
        for c in 0..channels {
            let off = base + c * bps;
            let sample = match format {
                SampleFormat::Float32 => f32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]),
                SampleFormat::Int16 => {
                    i16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32 / 32768.0
                }
                SampleFormat::Int24 => {
                    // Sign-extend 24-bit little-endian signed integer
                    let raw = (bytes[off] as i32)
                        | ((bytes[off + 1] as i32) << 8)
                        | ((bytes[off + 2] as i8 as i32) << 16);
                    raw as f32 / 8_388_608.0
                }
                SampleFormat::Int32 => {
                    i32::from_le_bytes([
                        bytes[off],
                        bytes[off + 1],
                        bytes[off + 2],
                        bytes[off + 3],
                    ]) as f32
                        / 2_147_483_648.0
                }
            };
            sum += sample;
        }
        out.push((sum * inv_ch).clamp(-1.0, 1.0));
    }
}

#[cfg(windows)]
mod wasapi {
    use super::{SampleFormat, decode_interleaved_to_mono};
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    const IID_IAUDIO_CLIENT: Guid = Guid {
        data1: 0x1CB9_AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };
    const IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid {
        data1: 0xC8AD_BD64,
        data2: 0xE71E,
        data3: 0x48A0,
        data4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17],
    };
    const KSDATAFORMAT_SUBTYPE_PCM: Guid = Guid {
        data1: 0x0000_0001,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    };
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid = Guid {
        data1: 0x0000_0003,
        data2: 0x0000,
        data3: 0x0010,
        data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    };

    const COINIT_MULTITHREADED: u32 = 0x0;
    const CLSCTX_ALL: u32 = 23;
    const E_RENDER: i32 = 0;
    const E_CONSOLE: i32 = 0;
    const AUDCLNT_SHAREMODE_SHARED: i32 = 0;
    const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
    const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;

    const WAVE_FORMAT_PCM: u16 = 0x0001;
    const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

    #[repr(C, packed)]
    #[derive(Clone, Copy)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    #[inline]
    unsafe fn vtable_entry(obj: *mut c_void, index: usize) -> *const c_void {
        let vtbl = *(obj as *const *const *const c_void);
        *vtbl.add(index)
    }

    #[inline]
    unsafe fn com_release(obj: *mut c_void) {
        if !obj.is_null() {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(vtable_entry(obj, 2));
            release(obj);
        }
    }

    pub struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        pub fn init_multithreaded() -> Self {
            let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
            // S_OK (0) or S_FALSE (1) require matching CoUninitialize;
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            Self {
                should_uninit: hr == 0 || hr == 1,
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub struct WasapiLoopback {
        enumerator: *mut c_void,
        device: *mut c_void,
        client: *mut c_void,
        capture: *mut c_void,
        pub sample_rate: f32,
        channels: usize,
        format: SampleFormat,
        bytes_per_frame: usize,
    }

    impl WasapiLoopback {
        pub fn open() -> Option<Self> {
            unsafe {
                let mut enumerator: *mut c_void = ptr::null_mut();
                let hr = CoCreateInstance(
                    &CLSID_MM_DEVICE_ENUMERATOR,
                    ptr::null_mut(),
                    CLSCTX_ALL,
                    &IID_IMM_DEVICE_ENUMERATOR,
                    &mut enumerator,
                );
                if hr < 0 || enumerator.is_null() {
                    return None;
                }

                // IMMDeviceEnumerator::GetDefaultAudioEndpoint (vtable index 4)
                type GetDefaultEndpointFn =
                    unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32;
                let get_default: GetDefaultEndpointFn =
                    std::mem::transmute(vtable_entry(enumerator, 4));
                let mut device: *mut c_void = ptr::null_mut();
                let hr = get_default(enumerator, E_RENDER, E_CONSOLE, &mut device);
                if hr < 0 || device.is_null() {
                    com_release(enumerator);
                    return None;
                }

                // IMMDevice::Activate (vtable index 3)
                type ActivateFn = unsafe extern "system" fn(
                    *mut c_void,
                    *const Guid,
                    u32,
                    *mut c_void,
                    *mut *mut c_void,
                ) -> i32;
                let activate: ActivateFn = std::mem::transmute(vtable_entry(device, 3));
                let mut client: *mut c_void = ptr::null_mut();
                let hr = activate(
                    device,
                    &IID_IAUDIO_CLIENT,
                    CLSCTX_ALL,
                    ptr::null_mut(),
                    &mut client,
                );
                if hr < 0 || client.is_null() {
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                // IAudioClient::GetMixFormat (vtable index 8)
                type GetMixFormatFn =
                    unsafe extern "system" fn(*mut c_void, *mut *mut WaveFormatEx) -> i32;
                let get_mix_format: GetMixFormatFn = std::mem::transmute(vtable_entry(client, 8));
                let mut fmt_ptr: *mut WaveFormatEx = ptr::null_mut();
                let hr = get_mix_format(client, &mut fmt_ptr);
                if hr < 0 || fmt_ptr.is_null() {
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                let wfx = ptr::read_unaligned(fmt_ptr);
                let tag = wfx.w_format_tag;
                let channels = wfx.n_channels as usize;
                let sample_rate = wfx.n_samples_per_sec as f32;
                let bits = wfx.w_bits_per_sample;
                let cb_size = wfx.cb_size;

                let sample_format = if tag == WAVE_FORMAT_IEEE_FLOAT && bits == 32 {
                    Some(SampleFormat::Float32)
                } else if tag == WAVE_FORMAT_PCM {
                    match bits {
                        16 => Some(SampleFormat::Int16),
                        24 => Some(SampleFormat::Int24),
                        32 => Some(SampleFormat::Int32),
                        _ => None,
                    }
                } else if tag == WAVE_FORMAT_EXTENSIBLE && cb_size >= 22 {
                    // WAVEFORMATEXTENSIBLE::SubFormat sits at byte offset 24 (18 + 2 + 4)
                    let subfmt = ptr::read_unaligned((fmt_ptr as *const u8).add(24) as *const Guid);
                    if subfmt == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
                        Some(SampleFormat::Float32)
                    } else if subfmt == KSDATAFORMAT_SUBTYPE_PCM {
                        match bits {
                            16 => Some(SampleFormat::Int16),
                            24 => Some(SampleFormat::Int24),
                            32 => Some(SampleFormat::Int32),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                let Some(format) = sample_format else {
                    CoTaskMemFree(fmt_ptr.cast());
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                };

                if channels == 0 || sample_rate < 8000.0 {
                    CoTaskMemFree(fmt_ptr.cast());
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                // IAudioClient::Initialize (vtable index 3): shared loopback with 20ms buffer
                type InitializeFn = unsafe extern "system" fn(
                    *mut c_void,
                    i32,
                    u32,
                    i64,
                    i64,
                    *const WaveFormatEx,
                    *const Guid,
                ) -> i32;
                let initialize: InitializeFn = std::mem::transmute(vtable_entry(client, 3));
                let hr = initialize(
                    client,
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    200_000, // 20 ms in 100-ns units
                    0,
                    fmt_ptr,
                    ptr::null(),
                );
                CoTaskMemFree(fmt_ptr.cast());
                if hr < 0 {
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                // IAudioClient::GetService (vtable index 14) -> IAudioCaptureClient
                type GetServiceFn = unsafe extern "system" fn(
                    *mut c_void,
                    *const Guid,
                    *mut *mut c_void,
                ) -> i32;
                let get_service: GetServiceFn = std::mem::transmute(vtable_entry(client, 14));
                let mut capture: *mut c_void = ptr::null_mut();
                let hr = get_service(client, &IID_IAUDIO_CAPTURE_CLIENT, &mut capture);
                if hr < 0 || capture.is_null() {
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                // IAudioClient::Start (vtable index 10)
                type StartFn = unsafe extern "system" fn(*mut c_void) -> i32;
                let start: StartFn = std::mem::transmute(vtable_entry(client, 10));
                let hr = start(client);
                if hr < 0 {
                    com_release(capture);
                    com_release(client);
                    com_release(device);
                    com_release(enumerator);
                    return None;
                }

                let bps = match format {
                    SampleFormat::Float32 | SampleFormat::Int32 => 4usize,
                    SampleFormat::Int24 => 3usize,
                    SampleFormat::Int16 => 2usize,
                };

                Some(Self {
                    enumerator,
                    device,
                    client,
                    capture,
                    sample_rate,
                    channels,
                    format,
                    bytes_per_frame: channels * bps,
                })
            }
        }

        /// Drains all currently queued WASAPI loopback packets into `out` (mono f32 samples).
        /// Returns `Err(())` if the audio device was invalidated/disconnected so caller can reopen.
        pub fn drain_mono(&mut self, out: &mut Vec<f32>) -> Result<usize, ()> {
            unsafe {
                type GetNextPacketSizeFn =
                    unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
                type GetBufferFn = unsafe extern "system" fn(
                    *mut c_void,
                    *mut *mut u8,
                    *mut u32,
                    *mut u32,
                    *mut u64,
                    *mut u64,
                ) -> i32;
                type ReleaseBufferFn = unsafe extern "system" fn(*mut c_void, u32) -> i32;

                let get_next_pkt: GetNextPacketSizeFn =
                    std::mem::transmute(vtable_entry(self.capture, 5));
                let get_buf: GetBufferFn = std::mem::transmute(vtable_entry(self.capture, 3));
                let rel_buf: ReleaseBufferFn = std::mem::transmute(vtable_entry(self.capture, 4));

                let mut total_frames = 0usize;
                loop {
                    let mut pkt_frames: u32 = 0;
                    let hr = get_next_pkt(self.capture, &mut pkt_frames);
                    if hr < 0 {
                        return Err(());
                    }
                    if pkt_frames == 0 {
                        break;
                    }

                    let mut data_ptr: *mut u8 = ptr::null_mut();
                    let mut num_frames: u32 = 0;
                    let mut flags: u32 = 0;
                    let hr = get_buf(
                        self.capture,
                        &mut data_ptr,
                        &mut num_frames,
                        &mut flags,
                        ptr::null_mut(),
                        ptr::null_mut(),
                    );
                    if hr < 0 {
                        return Err(());
                    }

                    let nf = num_frames as usize;
                    if nf > 0 {
                        total_frames += nf;
                        if (flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0 || data_ptr.is_null() {
                            out.resize(out.len() + nf, 0.0);
                        } else {
                            let byte_len = nf.saturating_mul(self.bytes_per_frame);
                            let slice = std::slice::from_raw_parts(data_ptr, byte_len);
                            decode_interleaved_to_mono(
                                slice,
                                nf,
                                self.channels,
                                self.format,
                                out,
                            );
                        }
                    }

                    let hr = rel_buf(self.capture, num_frames);
                    if hr < 0 {
                        return Err(());
                    }
                }
                Ok(total_frames)
            }
        }
    }

    impl Drop for WasapiLoopback {
        fn drop(&mut self) {
            unsafe {
                if !self.client.is_null() {
                    type StopFn = unsafe extern "system" fn(*mut c_void) -> i32;
                    let stop: StopFn = std::mem::transmute(vtable_entry(self.client, 11));
                    let _ = stop(self.client);
                }
                com_release(self.capture);
                com_release(self.client);
                com_release(self.device);
                com_release(self.enumerator);
            }
        }
    }
}

#[cfg(windows)]
fn run_windows_wasapi_loop(active_bg: Arc<AtomicBool>, data_bg: Arc<Mutex<SpectrumSnapshot>>) {
    use std::time::Instant;
    let _com = wasapi::ComGuard::init_multithreaded();

    let mut session: Option<wasapi::WasapiLoopback> = None;
    let mut samples = [0.0f32; FFT_SIZE];
    let mut smoothed = [0.0f32; NUM_BANDS];
    let mut smooth_bass = 0.0f32;
    let mut pending: Vec<f32> = Vec::with_capacity(HOP_SIZE * 8);
    let mut last_audio_at = Instant::now();

    loop {
        if !active_bg.load(Ordering::Relaxed) {
            session = None;
            pending.clear();
            let any_nonzero = decay_spectrum(&mut smoothed, &mut smooth_bass, &data_bg, 0.78);
            thread::sleep(Duration::from_millis(if any_nonzero { 30 } else { 120 }));
            continue;
        }

        if session.is_none() {
            session = wasapi::WasapiLoopback::open();
            if session.is_none() {
                let _ = decay_spectrum(&mut smoothed, &mut smooth_bass, &data_bg, 0.78);
                thread::sleep(Duration::from_millis(600));
                continue;
            }
            pending.clear();
            last_audio_at = Instant::now();
        }

        let Some(ref mut cap) = session else {
            continue;
        };

        let sample_rate = cap.sample_rate;
        match cap.drain_mono(&mut pending) {
            Ok(frames) if frames > 0 => {
                last_audio_at = Instant::now();
                let mut offset = 0usize;
                let tail = FFT_SIZE - HOP_SIZE;
                while pending.len().saturating_sub(offset) >= HOP_SIZE {
                    samples.copy_within(HOP_SIZE..FFT_SIZE, 0);
                    samples[tail..FFT_SIZE].copy_from_slice(&pending[offset..offset + HOP_SIZE]);
                    offset += HOP_SIZE;
                    let raw = compute_spectrum_with_rate(&samples, sample_rate);
                    smooth_and_publish(&raw, &mut smoothed, &mut smooth_bass, &data_bg);
                }
                if offset > 0 {
                    pending.drain(..offset);
                }
            }
            Ok(_) => {
                // WASAPI loopback yields 0 packets when no app is actively rendering audio.
                // Decay smoothly so spectrum bars drop cleanly on pause/silence.
                if last_audio_at.elapsed() >= Duration::from_millis(35) {
                    let _ = decay_spectrum(&mut smoothed, &mut smooth_bass, &data_bg, 0.84);
                }
            }
            Err(()) => {
                // Default audio device changed or invalidated — reopen seamlessly.
                session = None;
                pending.clear();
                thread::sleep(Duration::from_millis(250));
                continue;
            }
        }

        thread::sleep(Duration::from_millis(6));
    }
}

/// Computes a Hann-windowed radix-2 FFT and bins magnitudes logarithmically from 45 Hz to 14 kHz
/// assuming the default 44.1 kHz sample rate.
#[allow(dead_code)]
pub fn compute_spectrum(samples: &[f32; FFT_SIZE]) -> SpectrumSnapshot {
    compute_spectrum_with_rate(samples, SAMPLE_RATE)
}

/// Computes a Hann-windowed radix-2 FFT for an arbitrary capture `sample_rate` (e.g. 44.1 kHz or 48 kHz).
pub fn compute_spectrum_with_rate(samples: &[f32; FFT_SIZE], sample_rate: f32) -> SpectrumSnapshot {
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];

    // Apply Hann window to minimize spectral leakage
    let denom = (FFT_SIZE - 1) as f32;
    for i in 0..FFT_SIZE {
        let w = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        re[i] = samples[i] * w;
    }

    fft_in_place(&mut re, &mut im);

    let half = FFT_SIZE / 2;
    let rate = sample_rate.max(8_000.0);
    let bin_hz = rate / FFT_SIZE as f32;
    let min_hz = 45.0f32;
    let max_hz = 14_000.0f32.min(rate * 0.45);
    let ratio = (max_hz / min_hz).max(2.0);

    let mut bands = [0.0f32; NUM_BANDS];
    for b in 0..NUM_BANDS {
        let f0 = min_hz * ratio.powf(b as f32 / NUM_BANDS as f32);
        let f1 = min_hz * ratio.powf((b + 1) as f32 / NUM_BANDS as f32);
        let mut i0 = (f0 / bin_hz).floor() as usize;
        let mut i1 = (f1 / bin_hz).ceil() as usize;
        i0 = i0.clamp(1, half - 1);
        i1 = i1.clamp(i0 + 1, half);

        let mut peak = 0.0f32;
        for k in i0..i1 {
            let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() / (FFT_SIZE as f32 * 0.25);
            if mag > peak {
                peak = mag;
            }
        }
        // Subtle perceptual tilt so treble stays visible alongside bass
        let tilt = 1.0 + (b as f32 / NUM_BANDS as f32) * 1.4;
        // Convert to normalized dB-like scale in [0.0, 1.0]
        let db = 20.0 * (peak * tilt + 1e-6).log10();
        bands[b] = ((db + 48.0) / 42.0).clamp(0.0, 1.0);
    }

    // Bass energy averaged over ~45–180 Hz
    let bass_bins = (0..6).map(|i| bands[i]).sum::<f32>() / 6.0;
    SpectrumSnapshot {
        bands,
        bass: bass_bins.clamp(0.0, 1.0),
    }
}

fn fft_in_place(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    let n = FFT_SIZE;
    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Iterative Cooley-Tukey butterflies
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        let half = len / 2;
        for start in (0..n).step_by(len) {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;
                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_produces_zero_spectrum() {
        let samples = [0.0f32; FFT_SIZE];
        let spec = compute_spectrum(&samples);
        assert!(spec.bands.iter().all(|&b| b == 0.0));
        assert_eq!(spec.bass, 0.0);
    }

    #[test]
    fn detects_low_vs_high_sine_waves() {
        let mut low = [0.0f32; FFT_SIZE];
        let mut high = [0.0f32; FFT_SIZE];
        for i in 0..FFT_SIZE {
            let t = i as f32 / SAMPLE_RATE;
            low[i] = (2.0 * PI * 120.0 * t).sin() * 0.8;
            high[i] = (2.0 * PI * 5000.0 * t).sin() * 0.8;
        }
        let s_low = compute_spectrum(&low);
        let s_high = compute_spectrum(&high);
        assert!(s_low.bass > 0.5, "expected strong bass energy, got {}", s_low.bass);
        assert!(s_low.bass > s_high.bass, "120 Hz should have more bass than 5 kHz");
        let high_peak_band = s_high
            .bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(idx, _)| idx)
            .unwrap();
        assert!(
            high_peak_band > NUM_BANDS / 2,
            "5 kHz should peak in upper half of bands, got {high_peak_band}"
        );
    }

    #[test]
    fn detects_sine_at_48khz_wasapi_rate() {
        let rate = 48_000.0f32;
        let mut low = [0.0f32; FFT_SIZE];
        let mut high = [0.0f32; FFT_SIZE];
        for i in 0..FFT_SIZE {
            let t = i as f32 / rate;
            low[i] = (2.0 * PI * 100.0 * t).sin() * 0.75;
            high[i] = (2.0 * PI * 6000.0 * t).sin() * 0.75;
        }
        let s_low = compute_spectrum_with_rate(&low, rate);
        let s_high = compute_spectrum_with_rate(&high, rate);
        assert!(s_low.bass > 0.5);
        assert!(s_low.bass > s_high.bass);
    }

    #[test]
    fn decodes_wasapi_float_and_int16_stereo_to_mono() {
        // Stereo float32: frame0=(0.5, -0.5) -> 0.0, frame1=(0.8, 0.4) -> 0.6
        let mut f32_bytes = Vec::new();
        for v in [0.5f32, -0.5, 0.8, 0.4] {
            f32_bytes.extend_from_slice(&v.to_le_bytes());
        }
        let mut out = Vec::new();
        decode_interleaved_to_mono(&f32_bytes, 2, 2, SampleFormat::Float32, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].abs() < 1e-6);
        assert!((out[1] - 0.6).abs() < 1e-6);

        // Stereo int16: frame0=(16384, 16384) -> 0.5
        let mut i16_bytes = Vec::new();
        for v in [16384i16, 16384i16] {
            i16_bytes.extend_from_slice(&v.to_le_bytes());
        }
        out.clear();
        decode_interleaved_to_mono(&i16_bytes, 1, 2, SampleFormat::Int16, &mut out);
        assert_eq!(out.len(), 1);
        assert!((out[0] - 0.5).abs() < 1e-4);
    }
}
