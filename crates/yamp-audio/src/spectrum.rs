//! Spectrum analysis for visualizers: a rolling mono window → Hann → real FFT → 64
//! log-spaced bands (40 Hz–16 kHz), each a `u8` mapped from -70..0 dBFS; plus the sample
//! peak of the left and right channels over the same window, on the same scale.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use rtrb::Consumer;

use crate::output::Shared;

/// Number of bands returned by [`Analyzer::bands`].
pub const BANDS: usize = 64;
/// Samples per FFT.
const WINDOW: usize = 2048;
/// Lowest band edge (Hz).
const F_MIN: f32 = 40.0;
/// Highest band edge (Hz).
const F_MAX: f32 = 16_000.0;
/// dBFS mapped to 0; 0 dBFS maps to 255.
const DB_FLOOR: f32 = -70.0;

/// Lower edge of band `i` (Hz); `band_edge(BANDS)` is the top edge of the last band.
pub fn band_edge(i: usize) -> f32 {
    F_MIN * (F_MAX / F_MIN).powf(i as f32 / BANDS as f32)
}

/// Rolling analysis window over mono samples. Not real-time safe (`bands` runs an FFT);
/// keep it off the audio callback.
pub struct Analyzer {
    rate: u32,
    /// Ring of the last `WINDOW` samples; `pos` is the oldest.
    window: Vec<f32>,
    pos: usize,
    /// Samples pushed since creation (never reset), so callers can detect new audio.
    total: u64,
    hann: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Analyzer {
    pub fn new(rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW);
        let hann = (0..WINDOW)
            .map(|i| {
                let x = std::f32::consts::PI * i as f32 / WINDOW as f32;
                x.sin().powi(2)
            })
            .collect();
        Self {
            rate: rate.max(1),
            window: vec![0.0; WINDOW],
            pos: 0,
            total: 0,
            hann,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Changes the sample rate (clears the window).
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate.max(1);
        self.clear();
    }

    /// Samples pushed so far.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Forgets the window (silence), e.g. after a seek. `total` keeps counting.
    pub fn clear(&mut self) {
        self.window.fill(0.0);
        self.pos = 0;
    }

    /// Appends mono samples; only the last `WINDOW` are kept.
    pub fn push(&mut self, samples: &[f32]) {
        self.total += samples.len() as u64;
        let samples = &samples[samples.len().saturating_sub(WINDOW)..];
        for &s in samples {
            self.window[self.pos] = s;
            self.pos = (self.pos + 1) % WINDOW;
        }
    }

    /// Band levels of the current window.
    pub fn bands(&mut self) -> [u8; BANDS] {
        for (i, (x, h)) in self.input.iter_mut().zip(&self.hann).enumerate() {
            *x = self.window[(self.pos + i) % WINDOW] * h;
        }
        let mut out = [0u8; BANDS];
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .is_err()
        {
            return out;
        }
        // Full-scale sine → |X| = N/4 with a Hann window (coherent gain 0.5).
        let norm = 4.0 / WINDOW as f32;
        let mags: Vec<f32> = self.output.iter().map(|c| c.norm() * norm).collect();
        let bin_hz = self.rate as f32 / WINDOW as f32;
        let nyquist = self.rate as f32 / 2.0;
        for (i, o) in out.iter_mut().enumerate() {
            let (lo, hi) = (band_edge(i), band_edge(i + 1));
            if lo >= nyquist {
                break;
            }
            let first = (lo / bin_hz).ceil() as usize;
            let last = ((hi.min(nyquist) / bin_hz).floor() as usize).min(mags.len() - 1);
            let amp = if first <= last {
                mags[first..=last].iter().copied().fold(0.0, f32::max)
            } else {
                // Band narrower than a bin: interpolate at its centre.
                let pos = (lo * hi).sqrt() / bin_hz;
                let k = (pos.floor() as usize).min(mags.len() - 2);
                let t = pos - k as f32;
                mags[k] * (1.0 - t) + mags[k + 1] * t
            };
            *o = level(amp);
        }
        out
    }
}

/// One tap frame: `[mono mix, left, right]`, pre-gain.
pub(crate) type TapFrame = [f32; 3];

/// Rolling sample peaks of the left and right channels over the last `WINDOW` frames.
struct PeakWindow {
    /// `|left|`, `|right|` of the last `WINDOW` frames; `pos` is the oldest.
    window: Vec<[f32; 2]>,
    pos: usize,
}

impl PeakWindow {
    fn new() -> Self {
        Self {
            window: vec![[0.0; 2]; WINDOW],
            pos: 0,
        }
    }

    fn clear(&mut self) {
        self.window.fill([0.0; 2]);
        self.pos = 0;
    }

    fn push(&mut self, frames: &[TapFrame]) {
        for f in &frames[frames.len().saturating_sub(WINDOW)..] {
            self.window[self.pos] = [f[1].abs(), f[2].abs()];
            self.pos = (self.pos + 1) % WINDOW;
        }
    }

    /// Left and right peak levels (0..=255 over -70..0 dBFS).
    fn levels(&self) -> [u8; 2] {
        let [l, r] = self
            .window
            .iter()
            .fold([0f32; 2], |[l, r], s| [l.max(s[0]), r.max(s[1])]);
        [level(l), level(r)]
    }
}

/// A spectrum frame: see [`Spectrum::frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Band levels of the mono mix.
    pub bands: [u8; BANDS],
    /// Sample peaks of the left and right channels (a mono device: both the same), over
    /// the same window and scale as the bands.
    pub peaks: [u8; 2],
}

/// Cloneable handle to the engine's spectrum tap (see [`crate::Engine::spectrum`]).
/// Callers share one window; each keeps its own `seen` counter.
#[derive(Clone)]
pub struct Spectrum(Arc<Mutex<Tap>>);

struct Tap {
    rx: Consumer<TapFrame>,
    shared: Arc<Shared>,
    windows: Windows,
}

/// What the tap feeds: the FFT window of the mono mix and the channel peaks.
struct Windows {
    analyzer: Analyzer,
    peaks: PeakWindow,
    /// Scratch for the mono column of a chunk.
    mono: Vec<f32>,
}

impl Windows {
    fn push(&mut self, frames: &[TapFrame]) {
        self.mono.clear();
        self.mono.extend(frames.iter().map(|f| f[0]));
        self.analyzer.push(&self.mono);
        self.peaks.push(frames);
    }

    fn clear(&mut self) {
        self.analyzer.clear();
        self.peaks.clear();
    }
}

/// Written into the tap by the sink when it acknowledges a flush (seek, stop, track
/// change): the analyzer clears its window there, so old audio never mixes with new.
pub(crate) const FLUSH_MARK: TapFrame = [f32::NAN; 3];

fn is_flush(f: &TapFrame) -> bool {
    f[0].is_nan()
}

impl Spectrum {
    pub(crate) fn new(rx: Consumer<TapFrame>, shared: Arc<Shared>) -> Self {
        let rate = shared.rate.load(Ordering::Relaxed);
        Self(Arc::new(Mutex::new(Tap {
            rx,
            shared,
            windows: Windows {
                analyzer: Analyzer::new(rate),
                peaks: PeakWindow::new(),
                mono: Vec::new(),
            },
        })))
    }

    /// Bands and channel peaks of the latest audio, or `None` if no samples arrived since
    /// the caller's last frame (`seen` is updated). After a flush the window restarts from
    /// silence.
    pub fn frame(&self, seen: &mut u64) -> Option<Frame> {
        let mut tap = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Tap {
            rx,
            shared,
            windows: w,
        } = &mut *tap;
        let rate = shared.rate.load(Ordering::Relaxed);
        if rate != 0 && rate != w.analyzer.rate() {
            w.analyzer.set_rate(rate);
            w.peaks.clear();
        }
        if let Ok(chunk) = rx.read_chunk(rx.slots()) {
            let (a, b) = chunk.as_slices();
            for part in [a, b] {
                for seg in part.split_inclusive(is_flush) {
                    match seg.split_last() {
                        Some((last, rest)) if is_flush(last) => {
                            w.push(rest);
                            w.clear();
                        }
                        _ => w.push(seg),
                    }
                }
            }
            chunk.commit_all();
        }
        if w.analyzer.total() == *seen {
            return None;
        }
        *seen = w.analyzer.total();
        Some(Frame {
            bands: w.analyzer.bands(),
            peaks: w.peaks.levels(),
        })
    }
}

/// Amplitude (1.0 = full scale) → 0..=255 over `DB_FLOOR..0` dBFS.
/// A sample magnitude as a level 0..=255 over -70..0 dBFS (the band and peak scale).
pub fn level(amp: f32) -> u8 {
    if amp <= 0.0 {
        return 0;
    }
    let db = 20.0 * amp.log10();
    ((db - DB_FLOOR) / -DB_FLOOR * 255.0)
        .clamp(0.0, 255.0)
        .round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    fn band_of(hz: f32) -> usize {
        (0..BANDS)
            .find(|&i| band_edge(i) <= hz && hz < band_edge(i + 1))
            .unwrap()
    }

    #[test]
    fn edges_span_40_to_16k() {
        assert!((band_edge(0) - 40.0).abs() < 1e-3);
        assert!((band_edge(BANDS) - 16_000.0).abs() < 0.5);
        assert!((1..=BANDS).all(|i| band_edge(i) > band_edge(i - 1)));
    }

    #[test]
    fn silence_is_zero() {
        let mut a = Analyzer::new(48_000);
        assert_eq!(a.bands(), [0; BANDS]);
        a.push(&[0.0; 4096]);
        assert_eq!(a.bands(), [0; BANDS]);
    }

    #[test]
    fn sine_peaks_in_its_band() {
        let mut a = Analyzer::new(48_000);
        a.push(&sine(48_000, 1000.0, 1.0, 4096));
        let b = a.bands();
        let k = band_of(1000.0);
        let max = *b.iter().max().unwrap();
        assert_eq!(b[k], max, "{b:?}");
        // Full scale ≈ 0 dBFS.
        assert!(b[k] > 240, "{}", b[k]);
        // Far away bands are much lower.
        assert!(
            b[band_of(100.0)] < 100 && b[band_of(10_000.0)] < 100,
            "{b:?}"
        );
    }

    #[test]
    fn quieter_sine_is_lower() {
        let mut a = Analyzer::new(44_100);
        a.push(&sine(44_100, 440.0, 0.1, 4096)); // -20 dBFS
        let v = a.bands()[band_of(440.0)];
        let want = ((-20.0 - DB_FLOOR) / -DB_FLOOR * 255.0) as i32;
        assert!((i32::from(v) - want).abs() < 12, "{v} vs {want}");
    }

    #[test]
    fn bands_above_nyquist_are_zero() {
        let mut a = Analyzer::new(8_000);
        a.push(&sine(8_000, 1000.0, 1.0, 4096));
        let b = a.bands();
        assert!(b[band_of(1000.0)] > 200);
        assert!((band_of(4_100.0)..BANDS).all(|i| b[i] == 0), "{b:?}");
    }

    #[test]
    fn peak_window_keeps_the_channels_apart() {
        let mut p = PeakWindow::new();
        assert_eq!(p.levels(), [0, 0]);
        // Left at full scale, right at -20 dBFS.
        p.push(&[[0.0, -1.0, 0.1], [0.0, 0.5, -0.05]]);
        let want_r = ((-20.0 - DB_FLOOR) / -DB_FLOOR * 255.0).round() as u8;
        assert_eq!(p.levels(), [255, want_r]);
        // Older than the window: forgotten.
        p.push(&vec![[0.0, 0.0, 0.0]; WINDOW]);
        assert_eq!(p.levels(), [0, 0]);
        p.push(&[[0.0, 1.0, 1.0]]);
        p.clear();
        assert_eq!(p.levels(), [0, 0]);
    }

    #[test]
    fn clear_and_total() {
        let mut a = Analyzer::new(48_000);
        a.push(&sine(48_000, 1000.0, 1.0, 5000));
        assert_eq!(a.total(), 5000);
        a.clear();
        assert_eq!(a.bands(), [0; BANDS]);
        assert_eq!(a.total(), 5000);
        a.set_rate(44_100);
        assert_eq!(a.rate(), 44_100);
    }
}
