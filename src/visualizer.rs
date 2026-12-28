use std::f32::consts::PI;
use std::io::Read;
use std::process::Child;
#[cfg(unix)]
use std::process::{Command, Stdio};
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

/// Captures real PCM audio from the system's default PipeWire / PulseAudio sink monitor
/// and computes a genuine Hann-windowed radix-2 Cooley-Tukey FFT spectrum.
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
                    let mut any_nonzero = false;
                    for v in &mut smoothed {
                        *v *= 0.78;
                        if *v < 0.005 {
                            *v = 0.0;
                        } else {
                            any_nonzero = true;
                        }
                    }
                    smooth_bass *= 0.78;
                    if smooth_bass < 0.005 {
                        smooth_bass = 0.0;
                    }
                    if let Ok(mut d) = data_bg.lock() {
                        d.bands = smoothed;
                        d.bass = smooth_bass;
                    }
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

                let raw = compute_spectrum(&samples);

                // Tuned for 172 Hz hop rate: snappy attack, velvety decay
                for i in 0..NUM_BANDS {
                    let target = raw.bands[i];
                    let alpha = if target > smoothed[i] { 0.42 } else { 0.11 };
                    smoothed[i] = smoothed[i] + (target - smoothed[i]) * alpha;
                }
                let bass_alpha = if raw.bass > smooth_bass { 0.36 } else { 0.09 };
                smooth_bass = smooth_bass + (raw.bass - smooth_bass) * bass_alpha;

                if let Ok(mut d) = data_bg.lock() {
                    d.bands = smoothed;
                    d.bass = smooth_bass;
                }
            }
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

#[cfg(windows)]
fn spawn_monitor_capture() -> Option<Child> {
    // Windows WASAPI loopback integration hook; falls back cleanly to silent spectrum when absent.
    None
}

/// Computes a Hann-windowed radix-2 FFT and bins magnitudes logarithmically from 45 Hz to 14 kHz.
pub fn compute_spectrum(samples: &[f32; FFT_SIZE]) -> SpectrumSnapshot {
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
    let bin_hz = SAMPLE_RATE / FFT_SIZE as f32;
    let min_hz = 45.0f32;
    let max_hz = 14_000.0f32;
    let ratio = max_hz / min_hz;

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
}
