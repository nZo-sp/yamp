//! 10-band equalizer node with a loudness contour and automatic headroom (spec 038),
//! loudness-matched against a flat curve within a hidden level reserve (spec 045).
//!
//! Filters are RBJ cookbook biquads (f32, transposed direct form II), one state per
//! channel. A parameter change builds a new filter set and crossfades the old and new
//! outputs over 20 ms, so changes don't click.

use crate::engine::volume_to_gain;
use crate::node::{AudioNode, StreamSpec};
use std::f64::consts::PI;

/// Number of EQ bands.
pub const BAND_COUNT: usize = 10;
/// Centre frequencies of the bands, in Hz.
pub const BAND_FREQS: [f32; BAND_COUNT] = [
    31.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// Allowed gain and preamp range, in dB (0.5 dB steps).
pub const GAIN_RANGE_DB: (f32, f32) = (-12.0, 12.0);
/// Allowed Q range.
pub const Q_RANGE: (f32, f32) = (0.3, 8.0);
/// Default Q of a band.
pub const DEFAULT_Q: f32 = 1.41;

/// Bands above this fraction of the sample rate are skipped.
const MAX_FREQ_RATIO: f32 = 0.45;
const CROSSFADE_MS: u32 = 20;
const LOUD_BASS_HZ: f32 = 100.0;
const LOUD_TREBLE_HZ: f32 = 10_000.0;
const LOUD_Q: f32 = 0.7;
const LOUD_BASS_MAX_DB: f32 = 10.0;
const LOUD_TREBLE_MAX_DB: f32 = 5.0;
const HEADROOM_GRID: usize = 256;
const HEADROOM_MIN_HZ: f64 = 20.0;

/// Filter shape of one band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EqBandType {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
}

/// One band's settings (its frequency is fixed by its index, see [`BAND_FREQS`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBand {
    pub kind: EqBandType,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            kind: EqBandType::Peaking,
            gain_db: 0.0,
            q: DEFAULT_Q,
        }
    }
}

/// A full EQ curve: preamp plus the 10 bands.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EqCurve {
    pub preamp_db: f32,
    pub bands: [EqBand; BAND_COUNT],
}

impl EqCurve {
    /// The flat curve (all bands 0 dB, preamp 0 dB).
    pub fn flat() -> Self {
        Self::default()
    }

    /// Checks the ranges of spec 038 D2. The error names the bad field.
    pub fn validate(&self) -> Result<(), String> {
        check_gain("preamp_db", self.preamp_db)?;
        for (i, band) in self.bands.iter().enumerate() {
            check_gain(&format!("bands[{i}].gain_db"), band.gain_db)?;
            if !(Q_RANGE.0..=Q_RANGE.1).contains(&band.q) {
                return Err(format!(
                    "bands[{i}].q must be between {} and {}",
                    Q_RANGE.0, Q_RANGE.1
                ));
            }
        }
        Ok(())
    }
}

fn check_gain(field: &str, db: f32) -> Result<(), String> {
    if !(GAIN_RANGE_DB.0..=GAIN_RANGE_DB.1).contains(&db) {
        return Err(format!(
            "{field} must be between {} and {} dB",
            GAIN_RANGE_DB.0, GAIN_RANGE_DB.1
        ));
    }
    if (db * 2.0).fract() != 0.0 {
        return Err(format!("{field} must be a multiple of 0.5 dB"));
    }
    Ok(())
}

/// What the EQ node applies: the curve (`None` = EQ off) and the loudness contour.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EqParams {
    pub curve: Option<EqCurve>,
    pub loudness: bool,
}

/// Loudness contour boost `(bass_db, treble_db)` for a 0..=100 volume (spec 038 D9).
pub fn loudness_db(volume: u8) -> (f32, f32) {
    let gain = volume_to_gain(volume);
    let atten = if gain > 0.0 {
        (-20.0 * gain.log10()).max(0.0)
    } else {
        f32::INFINITY
    };
    (
        (atten / 3.0).min(LOUD_BASS_MAX_DB),
        (atten / 6.0).min(LOUD_TREBLE_MAX_DB),
    )
}

/// Normalized biquad coefficients (a0 = 1).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Coeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coeffs {
    /// RBJ Audio EQ Cookbook design.
    fn design(kind: EqBandType, freq: f32, gain_db: f32, q: f32, rate: u32) -> Self {
        let a = 10f64.powf(f64::from(gain_db) / 40.0);
        let w0 = 2.0 * PI * f64::from(freq) / f64::from(rate);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * f64::from(q));
        let (b0, b1, b2, a0, a1, a2) = match kind {
            EqBandType::Peaking => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            EqBandType::LowShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - k),
                    (a + 1.0) + (a - 1.0) * cos + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - k,
                )
            }
            EqBandType::HighShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - k),
                    (a + 1.0) - (a - 1.0) * cos + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - k,
                )
            }
        };
        Self {
            b0: (b0 / a0) as f32,
            b1: (b1 / a0) as f32,
            b2: (b2 / a0) as f32,
            a1: (a1 / a0) as f32,
            a2: (a2 / a0) as f32,
        }
    }

    /// Magnitude response in dB at `freq`.
    fn response_db(&self, freq: f64, rate: u32) -> f64 {
        let w = 2.0 * PI * freq / f64::from(rate);
        // z^-1 = e^{-jw}; H = (b0 + b1 z^-1 + b2 z^-2) / (1 + a1 z^-1 + a2 z^-2).
        let (c1, s1) = (w.cos(), -w.sin());
        let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
        let (b0, b1, b2) = (f64::from(self.b0), f64::from(self.b1), f64::from(self.b2));
        let (a1, a2) = (f64::from(self.a1), f64::from(self.a2));
        let num = (b0 + b1 * c1 + b2 * c2, b1 * s1 + b2 * s2);
        let den = (1.0 + a1 * c1 + a2 * c2, a1 * s1 + a2 * s2);
        let mag2 = (num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1);
        10.0 * mag2.log10()
    }
}

/// TDF2 state of one biquad on one channel.
#[derive(Debug, Clone, Copy, Default)]
struct State {
    s1: f32,
    s2: f32,
}

/// A designed set of active filters plus an output gain, with per-channel state.
#[derive(Debug, Clone)]
struct FilterSet {
    coeffs: Vec<Coeffs>,
    gain: f32,
    /// `channels × coeffs.len()` states, channel-major.
    states: Vec<State>,
}

impl FilterSet {
    fn identity() -> Self {
        Self {
            coeffs: Vec::new(),
            gain: 1.0,
            states: Vec::new(),
        }
    }

    fn with_channels(coeffs: Vec<Coeffs>, gain: f32, channels: usize) -> Self {
        let states = vec![State::default(); coeffs.len() * channels];
        Self {
            coeffs,
            gain,
            states,
        }
    }

    fn is_identity(&self) -> bool {
        self.coeffs.is_empty() && self.gain == 1.0
    }

    fn same_design(&self, other: &Self) -> bool {
        self.coeffs == other.coeffs && self.gain == other.gain
    }

    #[inline]
    fn sample(&mut self, ch: usize, x: f32) -> f32 {
        let n = self.coeffs.len();
        let states = &mut self.states[ch * n..(ch + 1) * n];
        let mut y = x;
        for (c, s) in self.coeffs.iter().zip(states) {
            let out = c.b0 * y + s.s1;
            s.s1 = c.b1 * y - c.a1 * out + s.s2;
            s.s2 = c.b2 * y - c.a2 * out;
            y = out;
        }
        y * self.gain
    }

    fn reset(&mut self) {
        self.states.fill(State::default());
    }

    /// Flushes denormal-range states to zero (silence would otherwise slow the CPU).
    fn flush_denormals(&mut self) {
        for s in &mut self.states {
            if s.s1.abs() < 1e-20 {
                s.s1 = 0.0;
            }
            if s.s2.abs() < 1e-20 {
                s.s2 = 0.0;
            }
        }
    }
}

/// The EQ node: curve, then loudness contour, then preamp × auto level.
pub struct EqNode {
    spec: Option<StreamSpec>,
    params: EqParams,
    /// The hidden level reserve `R`, in dB (≥ 0).
    reserve_db: f32,
    volume: u8,
    headroom_db: f32,
    current: FilterSet,
    /// The previous set while a crossfade runs, and the frames left in it.
    fading: Option<(FilterSet, u32)>,
    fade_len: u32,
    /// The latest set designed during a crossfade; faded to when it ends.
    pending: Option<FilterSet>,
}

impl EqNode {
    /// A node with the EQ off, loudness off, volume 100 and the given level reserve
    /// (spec 045 `R`, in dB; negative or non-finite values count as 0).
    pub fn new(reserve_db: f32) -> Self {
        Self {
            spec: None,
            params: EqParams::default(),
            reserve_db: clean_reserve(reserve_db),
            volume: 100,
            headroom_db: 0.0,
            current: FilterSet::identity(),
            fading: None,
            fade_len: 1,
            pending: None,
        }
    }

    pub fn set_params(&mut self, params: EqParams) {
        if params != self.params {
            self.params = params;
            self.update(true);
        }
    }

    /// Changes the level reserve `R` (same clamping as [`Self::new`]). Crossfaded.
    pub fn set_reserve(&mut self, reserve_db: f32) {
        let reserve_db = clean_reserve(reserve_db);
        if reserve_db != self.reserve_db {
            self.reserve_db = reserve_db;
            self.update(true);
        }
    }

    pub fn set_volume(&mut self, volume: u8) {
        let volume = volume.min(100);
        if volume != self.volume {
            self.volume = volume;
            self.update(true);
        }
    }

    /// The automatic level change applied now on top of the preamp, in dB (spec 045:
    /// `gain − pre`; can be > 0 for cut curves).
    pub fn headroom_db(&self) -> f32 {
        self.headroom_db
    }

    /// Designs the set for the current params (updating the headroom at once) and moves
    /// to it: crossfaded when `fade`, after the running crossfade if there is one.
    fn update(&mut self, fade: bool) {
        let Some(next) = self.design() else {
            return;
        };
        if self.fading.is_some() {
            self.pending = Some(next);
        } else if !next.same_design(&self.current) {
            let old = std::mem::replace(&mut self.current, next);
            if fade {
                self.fading = Some((old, self.fade_len));
            }
        }
    }

    /// The filter set for the current params; sets `headroom_db`.
    fn design(&mut self) -> Option<FilterSet> {
        let spec = self.spec?;
        let rate = spec.sample_rate;
        let max_freq = MAX_FREQ_RATIO * rate as f32;
        let mut coeffs = Vec::new();
        let mut preamp_db = 0.0;
        if let Some(curve) = &self.params.curve {
            preamp_db = curve.preamp_db;
            coeffs = curve_coeffs(curve, rate);
        }
        // The loudness match uses the curve bands only (spec 045 D7).
        let loudness = loudness_delta_db(&coeffs, rate);
        if self.params.loudness {
            let (bass, treble) = loudness_db(self.volume);
            for (kind, freq, db) in [
                (EqBandType::LowShelf, LOUD_BASS_HZ, bass),
                (EqBandType::HighShelf, LOUD_TREBLE_HZ, treble),
            ] {
                if db != 0.0 && freq <= max_freq {
                    coeffs.push(Coeffs::design(kind, freq, db, LOUD_Q, rate));
                }
            }
        }
        // gain = min(pre − L, R − P) − R: loudness-matched, clamped so gain + P ≤ 0.
        let peak = peak_db(&coeffs, 0.0, rate);
        let pre = f64::from(preamp_db);
        let reserve = f64::from(self.reserve_db);
        let gain_db = (pre - loudness).min(reserve - peak) - reserve;
        self.headroom_db = (gain_db - pre) as f32;
        let gain = 10f64.powf(gain_db / 20.0) as f32;
        Some(FilterSet::with_channels(
            coeffs,
            gain,
            usize::from(spec.channels),
        ))
    }
}

/// A usable reserve: negative or non-finite values count as 0.
fn clean_reserve(reserve_db: f32) -> f32 {
    if reserve_db.is_finite() {
        reserve_db.max(0.0)
    } else {
        0.0
    }
}

/// The active band filters of a curve (bands at 0 dB or above the max frequency are left out).
fn curve_coeffs(curve: &EqCurve, rate: u32) -> Vec<Coeffs> {
    let max_freq = MAX_FREQ_RATIO * rate as f32;
    curve
        .bands
        .iter()
        .zip(&BAND_FREQS)
        .filter(|(band, freq)| band.gain_db != 0.0 && **freq <= max_freq)
        .map(|(band, &freq)| Coeffs::design(band.kind, freq, band.gain_db, band.q, rate))
        .collect()
}

/// The log-spaced analysis grid, 20 Hz..Nyquist, in Hz.
fn grid(rate: u32) -> impl Iterator<Item = f64> {
    let nyquist = f64::from(rate) / 2.0;
    let ratio = (nyquist / HEADROOM_MIN_HZ).ln();
    (0..HEADROOM_GRID).map(move |i| {
        let f = HEADROOM_MIN_HZ * (ratio * i as f64 / (HEADROOM_GRID - 1) as f64).exp();
        f.min(nyquist * 0.999)
    })
}

/// Combined response of a filter chain at `f`, in dB.
fn chain_db(coeffs: &[Coeffs], f: f64, rate: u32) -> f64 {
    coeffs.iter().map(|c| c.response_db(f, rate)).sum()
}

/// Highest point of the combined response (filters + preamp) on a log grid, in dB.
fn peak_db(coeffs: &[Coeffs], preamp_db: f32, rate: u32) -> f64 {
    grid(rate)
        .map(|f| chain_db(coeffs, f, rate))
        .fold(f64::NEG_INFINITY, f64::max)
        + f64::from(preamp_db)
}

/// The two K-weighting filters of ITU-R BS.1770 (high shelf, then high-pass), designed
/// for `rate` from the analog prototype parameters (as libebur128 does).
fn k_weighting(rate: u32) -> [Coeffs; 2] {
    let fs = f64::from(rate);
    // Stage 1: high shelf, +4 dB above ~1.7 kHz.
    let (f0, g, q) = (
        1_681.974_450_955_533,
        3.999_843_853_973_347,
        0.707_175_236_955_419_6,
    );
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Coeffs {
        b0: ((vh + vb * k / q + k * k) / a0) as f32,
        b1: (2.0 * (k * k - vh) / a0) as f32,
        b2: ((vh - vb * k / q + k * k) / a0) as f32,
        a1: (2.0 * (k * k - 1.0) / a0) as f32,
        a2: ((1.0 - k / q + k * k) / a0) as f32,
    };
    // Stage 2: high-pass at ~38 Hz.
    let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let k = (PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let highpass = Coeffs {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: (2.0 * (k * k - 1.0) / a0) as f32,
        a2: ((1.0 - k / q + k * k) / a0) as f32,
    };
    [shelf, highpass]
}

/// Loudness change of a filter chain for typical music, in dB (spec 045 `L`): the
/// K-weighted power gain averaged over the log grid (equal weight per point = pink
/// noise). 0 for an empty chain.
fn loudness_delta_db(coeffs: &[Coeffs], rate: u32) -> f64 {
    if coeffs.is_empty() {
        return 0.0;
    }
    let kw = k_weighting(rate);
    let (mut weighted, mut total) = (0.0, 0.0);
    for f in grid(rate) {
        let k = 10f64.powf(chain_db(&kw, f, rate) / 10.0);
        weighted += k * 10f64.powf(chain_db(coeffs, f, rate) / 10.0);
        total += k;
    }
    10.0 * (weighted / total).log10()
}

impl AudioNode for EqNode {
    fn configure(&mut self, spec: StreamSpec) {
        self.spec = Some(spec);
        self.fade_len = (spec.sample_rate * CROSSFADE_MS / 1000).max(1);
        self.fading = None;
        self.pending = None;
        self.current = FilterSet::identity();
        self.update(false);
    }

    fn process(&mut self, buf: &mut [f32]) {
        let Some(spec) = self.spec else {
            return;
        };
        let channels = usize::from(spec.channels).max(1);
        let mut frames = buf.chunks_exact_mut(channels);
        while let Some((old, left)) = &mut self.fading {
            let len = self.fade_len as f32;
            while *left > 0 {
                let Some(frame) = frames.next() else {
                    break;
                };
                // Weight of the new set goes 0 → 1 over the fade.
                let w = 1.0 - *left as f32 / len;
                for (ch, s) in frame.iter_mut().enumerate() {
                    let x = *s;
                    let y_new = self.current.sample(ch, x);
                    let y_old = old.sample(ch, x);
                    *s = y_old + (y_new - y_old) * w;
                }
                *left -= 1;
            }
            if *left > 0 {
                break; // buffer done, fade continues in the next call
            }
            self.fading = None;
            if let Some(next) = self.pending.take()
                && !next.same_design(&self.current)
            {
                let old = std::mem::replace(&mut self.current, next);
                self.fading = Some((old, self.fade_len));
            }
        }
        if !self.current.is_identity() {
            for frame in frames {
                for (ch, s) in frame.iter_mut().enumerate() {
                    *s = self.current.sample(ch, *s);
                }
            }
        }
        self.current.flush_denormals();
        if let Some((old, _)) = &mut self.fading {
            old.flush_denormals();
        }
    }

    fn reset(&mut self) {
        // Jump straight to the latest set: there is no sound to crossfade from.
        self.fading = None;
        if let Some(next) = self.pending.take() {
            self.current = next;
        }
        self.current.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn node(params: EqParams, volume: u8) -> EqNode {
        node_r(params, volume, 0.0)
    }

    fn node_r(params: EqParams, volume: u8, reserve_db: f32) -> EqNode {
        let mut n = EqNode::new(reserve_db);
        n.set_volume(volume);
        n.set_params(params);
        n.configure(StreamSpec::new(RATE, 2));
        n
    }

    fn curve_with(band: usize, kind: EqBandType, gain_db: f32) -> EqCurve {
        let mut c = EqCurve::flat();
        c.bands[band] = EqBand {
            kind,
            gain_db,
            q: DEFAULT_Q,
        };
        c
    }

    fn eq_on(c: EqCurve) -> EqParams {
        EqParams {
            curve: Some(c),
            loudness: false,
        }
    }

    /// Stereo sine, `frames` long.
    fn sine(freq: f32, amp: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    fn rms(buf: &[f32]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
    }

    fn total_response_db(n: &EqNode, f: f64) -> f64 {
        n.current
            .coeffs
            .iter()
            .map(|c| c.response_db(f, RATE))
            .sum::<f64>()
    }

    #[test]
    fn validation_ranges() {
        assert!(EqCurve::flat().validate().is_ok());
        let mut c = EqCurve::flat();
        c.preamp_db = 12.5;
        assert!(c.validate().unwrap_err().contains("preamp_db"));
        c.preamp_db = -12.0;
        c.bands[3].gain_db = 1.25;
        assert!(c.validate().unwrap_err().contains("bands[3].gain_db"));
        c.bands[3].gain_db = 1.5;
        c.bands[9].q = 0.2;
        assert!(c.validate().unwrap_err().contains("bands[9].q"));
        c.bands[9].q = f32::NAN;
        assert!(c.validate().is_err());
        c.bands[9].q = 8.0;
        assert!(c.validate().is_ok());
    }

    #[test]
    fn flat_and_off_are_passthrough() {
        let input = sine(440.0, 0.5, 4800);
        for params in [EqParams::default(), eq_on(EqCurve::flat())] {
            let mut n = node(params, 100);
            let mut buf = input.clone();
            n.process(&mut buf);
            assert_eq!(buf, input);
            assert_eq!(n.headroom_db(), 0.0);
        }
    }

    #[test]
    fn band_gain_at_its_centre() {
        let n = node(eq_on(curve_with(5, EqBandType::Peaking, -6.0)), 100);
        assert!((total_response_db(&n, 1000.0) + 6.0).abs() < 0.01);
        assert!(total_response_db(&n, 100.0).abs() < 0.1);
        // Measured on a signal: a 1 kHz sine is cut by 6 dB.
        let mut n = n;
        let input = sine(1000.0, 0.5, 48_000);
        let mut buf = input.clone();
        n.process(&mut buf);
        let skip = 9600; // let the filter settle
        let ratio_db = 20.0 * (rms(&buf[skip..]) / rms(&input[skip..])).log10();
        assert!((ratio_db + 6.0).abs() < 0.1, "{ratio_db}");
    }

    #[test]
    fn shelf_levels() {
        let n = node(eq_on(curve_with(3, EqBandType::LowShelf, -6.0)), 100);
        assert!((total_response_db(&n, 20.0) + 6.0).abs() < 0.1);
        assert!(total_response_db(&n, 10_000.0).abs() < 0.05);
        let n = node(eq_on(curve_with(6, EqBandType::HighShelf, -6.0)), 100);
        assert!((total_response_db(&n, 20_000.0) + 6.0).abs() < 0.1);
        assert!(total_response_db(&n, 100.0).abs() < 0.05);
    }

    #[test]
    fn bands_above_045_fs_are_skipped() {
        let mut n = EqNode::new(0.0);
        n.set_params(eq_on(curve_with(9, EqBandType::Peaking, -6.0)));
        n.configure(StreamSpec::new(32_000, 2)); // 16 kHz > 14.4 kHz
        assert!(n.current.is_identity());
    }

    #[test]
    fn headroom_for_boost_and_cut() {
        let n = node(eq_on(curve_with(5, EqBandType::Peaking, 6.0)), 100);
        assert!((n.headroom_db() + 6.0).abs() < 0.1, "{}", n.headroom_db());
        let mut c = curve_with(5, EqBandType::Peaking, 6.0);
        c.preamp_db = -3.0;
        let n = node(eq_on(c), 100);
        assert!((n.headroom_db() + 3.0).abs() < 0.1);
        let n = node(eq_on(curve_with(5, EqBandType::Peaking, -6.0)), 100);
        assert!(n.headroom_db().abs() < 1e-3, "{}", n.headroom_db());
        // Boosted 1 kHz sine at the boost frequency comes out no louder than it went in.
        let mut n = node(eq_on(curve_with(5, EqBandType::Peaking, 6.0)), 100);
        let input = sine(1000.0, 0.5, 48_000);
        let mut buf = input.clone();
        n.process(&mut buf);
        let ratio_db = 20.0 * (rms(&buf[9600..]) / rms(&input[9600..])).log10();
        assert!(ratio_db < 0.1 && ratio_db > -0.2, "{ratio_db}");
    }

    #[test]
    fn loudness_contour() {
        assert_eq!(loudness_db(100), (0.0, 0.0));
        assert_eq!(loudness_db(0), (10.0, 5.0));
        // 50 % → gain 0.125 → ~18 dB attenuation → bass 6 dB, treble 3 dB.
        let (bass, treble) = loudness_db(50);
        assert!((bass - 6.02).abs() < 0.05 && (treble - 3.01).abs() < 0.05);
        let (bass, treble) = loudness_db(5);
        assert_eq!((bass, treble), (10.0, 5.0));
        // In the node: off at 100 %, boosting bass (and headroom) at low volume.
        let loud = EqParams {
            curve: None,
            loudness: true,
        };
        let n = node(loud, 100);
        assert!(n.current.is_identity());
        let mut n = node(loud, 50);
        assert!(total_response_db(&n, 20.0) > 5.0);
        assert!(n.headroom_db() < -5.0);
        n.set_volume(100);
        assert!(n.current.is_identity());
        assert_eq!(n.headroom_db(), 0.0);
    }

    #[test]
    fn crossfade_has_no_jump() {
        let mut n = node(EqParams::default(), 100);
        // 1 kHz at 0.5: the largest natural step between samples is ~0.065.
        let input = sine(1000.0, 0.5, 9600);
        let mut buf = input.clone();
        let (a, b) = buf.split_at_mut(4800);
        n.process(a);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, -12.0)));
        n.process(b);
        let max_step = buf
            .iter()
            .step_by(2)
            .copied()
            .collect::<Vec<_>>()
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_step < 0.08, "{max_step}");
        // After the fade the signal is cut.
        assert!(rms(&buf[8000..]) < rms(&input[8000..]) * 0.5);
        assert!(n.fading.is_none());
    }

    #[test]
    fn change_during_fade_is_applied_after_it() {
        let mut n = node(EqParams::default(), 100);
        let mut buf = sine(1000.0, 0.5, 100);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, -6.0)));
        n.process(&mut buf);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, -12.0)));
        assert!(n.pending.is_some());
        let mut buf = sine(1000.0, 0.5, 4800);
        n.process(&mut buf);
        assert!(n.pending.is_none() && n.fading.is_none());
        assert!((total_response_db(&n, 1000.0) + 12.0).abs() < 0.01);
    }

    #[test]
    fn headroom_follows_changes_while_idle() {
        // Nothing is processed (paused): a fade never ends, yet the headroom is current.
        let mut n = node(EqParams::default(), 100);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, 3.0)));
        assert!((n.headroom_db() + 3.0).abs() < 0.1);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, 6.0)));
        assert!((n.headroom_db() + 6.0).abs() < 0.1);
        // A reset (seek/load) jumps to the latest set.
        n.reset();
        assert!(n.pending.is_none() && n.fading.is_none());
        assert!((total_response_db(&n, 1000.0) - 6.0).abs() < 0.01);
    }

    /// The built-in genre presets as audio-crate curves.
    fn genre_presets() -> Vec<(&'static str, EqCurve)> {
        yamp_library::EQ_PRESETS
            .iter()
            .map(|p| {
                let lib = p.curve();
                let mut c = EqCurve::flat();
                c.preamp_db = lib.preamp_db;
                for (band, b) in c.bands.iter_mut().zip(lib.bands) {
                    assert_eq!(b.kind, yamp_library::EqBandType::Peaking);
                    *band = EqBand {
                        kind: EqBandType::Peaking,
                        gain_db: b.gain_db,
                        q: b.q,
                    };
                }
                (p.id, c)
            })
            .collect()
    }

    #[test]
    fn k_weighting_shape() {
        for rate in [44_100, 48_000, 96_000] {
            let kw = k_weighting(rate);
            // ~0 dB at 1 kHz reference area, +4 dB treble, steep cut below ~38 Hz.
            assert!(chain_db(&kw, 500.0, rate).abs() < 0.5, "{rate}");
            assert!((chain_db(&kw, 10_000.0, rate) - 4.0).abs() < 0.2, "{rate}");
            assert!(chain_db(&kw, 20.0, rate) < -4.0, "{rate}");
        }
    }

    #[test]
    fn loudness_delta_of_curves() {
        assert_eq!(loudness_delta_db(&[], RATE), 0.0);
        assert_eq!(
            loudness_delta_db(&curve_coeffs(&EqCurve::flat(), RATE), RATE),
            0.0
        );
        for gain in [6.0, -6.0] {
            let coeffs = curve_coeffs(&curve_with(3, EqBandType::LowShelf, gain), RATE);
            let l = loudness_delta_db(&coeffs, RATE);
            assert!(l * f64::from(gain) > 0.0 && l.abs() < 6.0, "{gain}: {l}");
            let coeffs = curve_coeffs(&curve_with(6, EqBandType::HighShelf, gain), RATE);
            let l = loudness_delta_db(&coeffs, RATE);
            assert!(l * f64::from(gain) > 0.0 && l.abs() < 6.0, "{gain}: {l}");
        }
        for (id, curve) in genre_presets() {
            let coeffs = curve_coeffs(&curve, RATE);
            let l = loudness_delta_db(&coeffs, RATE);
            let p = peak_db(&coeffs, 0.0, RATE);
            assert!(l <= p, "{id}: L {l} P {p}");
        }
    }

    fn gain_db(n: &EqNode) -> f64 {
        20.0 * f64::from(n.current.gain).log10()
    }

    #[test]
    fn reserve_off_and_flat_sit_at_minus_r() {
        for params in [
            EqParams::default(),
            eq_on(EqCurve::flat()),
            EqParams {
                curve: None,
                loudness: true,
            },
        ] {
            let n = node_r(params, 100, 6.0);
            assert!(n.current.coeffs.is_empty());
            assert!((gain_db(&n) + 6.0).abs() < 1e-4, "{}", gain_db(&n));
            assert!((n.headroom_db() + 6.0).abs() < 1e-4);
        }
        // Negative and non-finite reserves count as 0.
        for r in [-3.0, f32::NAN, f32::INFINITY] {
            assert!(node_r(EqParams::default(), 100, r).current.is_identity());
        }
    }

    #[test]
    fn set_reserve_changes_the_level_live() {
        let mut n = node_r(EqParams::default(), 100, 6.0);
        n.set_reserve(3.0);
        assert!((n.headroom_db() + 3.0).abs() < 1e-4, "{}", n.headroom_db());
        assert!(n.fading.is_some(), "a live change crossfades");
        let mut n = node_r(EqParams::default(), 100, 6.0);
        n.set_reserve(f32::NAN);
        assert!(n.current.is_identity());
        assert_eq!(n.headroom_db(), 0.0);
    }

    #[test]
    fn curves_match_flat_loudness() {
        let r = 6.0;
        for curve in [
            curve_with(3, EqBandType::LowShelf, 6.0),
            curve_with(6, EqBandType::HighShelf, -6.0),
            curve_with(5, EqBandType::Peaking, -12.0),
            curve_with(5, EqBandType::Peaking, 4.0),
        ] {
            let n = node_r(eq_on(curve), 100, r);
            let l = loudness_delta_db(&n.current.coeffs, RATE);
            let g = gain_db(&n);
            assert!(
                (l + g + f64::from(r)).abs() < 1e-3,
                "{curve:?}: L {l} gain {g}"
            );
            assert!(g + peak_db(&n.current.coeffs, 0.0, RATE) <= 1e-4);
        }
        // A cut curve is raised: the automatic level is above the flat −R.
        let n = node_r(eq_on(curve_with(3, EqBandType::LowShelf, -6.0)), 100, r);
        assert!(n.headroom_db() > -r);
        // The preamp stays a trim on top of the matched level (D6).
        let mut c = curve_with(3, EqBandType::LowShelf, 6.0);
        let base = gain_db(&node_r(eq_on(c), 100, r));
        c.preamp_db = -2.0;
        assert!((gain_db(&node_r(eq_on(c), 100, r)) - base + 2.0).abs() < 1e-3);
    }

    #[test]
    fn extreme_boost_is_clamped_by_the_clip_guard() {
        let mut c = EqCurve::flat();
        c.bands[0] = EqBand {
            kind: EqBandType::Peaking,
            gain_db: 12.0,
            q: 8.0,
        };
        let n = node_r(eq_on(c), 100, 6.0);
        let p = peak_db(&n.current.coeffs, 0.0, RATE);
        let l = loudness_delta_db(&n.current.coeffs, RATE);
        assert!(p - l > 6.0, "P {p} L {l}");
        assert!((gain_db(&n) + p).abs() < 1e-3, "{} {p}", gain_db(&n));
    }

    #[test]
    fn presets_never_clip() {
        for r in [0.0, 6.0, 12.0] {
            for (id, curve) in genre_presets() {
                for (loudness, volume) in [(false, 100), (true, 100), (true, 40), (true, 5)] {
                    let n = node_r(
                        EqParams {
                            curve: Some(curve),
                            loudness,
                        },
                        volume,
                        r,
                    );
                    let p = peak_db(&n.current.coeffs, 0.0, RATE);
                    assert!(gain_db(&n) + p <= 1e-4, "{id} R {r} vol {volume}");
                }
            }
        }
    }

    #[test]
    fn reset_clears_state_and_fade() {
        let mut n = node(EqParams::default(), 100);
        n.set_params(eq_on(curve_with(5, EqBandType::Peaking, -6.0)));
        let mut buf = sine(1000.0, 0.5, 100);
        n.process(&mut buf);
        n.reset();
        assert!(n.fading.is_none());
        assert!(n.current.states.iter().all(|s| s.s1 == 0.0 && s.s2 == 0.0));
    }
}
