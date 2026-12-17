//! Outputs: the consumer side of the ring buffer.
//!
//! The engine thread pushes samples into an `rtrb` ring. An [`Output`] calls
//! [`Sink::fill`] from its real-time context; the sink is the final node of the pipeline:
//! it drains the ring, copies a mono mix and the left/right channels to the spectrum tap, applies the atomic volume
//! gain and counts played frames.

mod cpal;
mod null;

pub use self::cpal::{CpalOutput, devices as cpal_devices};
pub use self::null::NullOutput;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use rtrb::{Consumer, Producer};

use crate::spectrum::TapFrame;
use crate::{Result, StreamSpec};

/// A sound sink driven by its own clock. Lives on the engine thread (need not be `Send`).
pub trait Output {
    /// Format the device expects.
    fn spec(&self) -> StreamSpec;
    /// Starts the stream in the paused state, feeding it from `sink`.
    fn start(&mut self, sink: Sink) -> Result<()>;
    fn play(&mut self) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    /// Called regularly while playing. Recovers from device errors; returns the new spec if
    /// the device was re-opened with a different format.
    fn maintain(&mut self) -> Option<StreamSpec> {
        None
    }
    /// Switches to another requested device (`None` = system default) at once. Returns
    /// the new spec if the format changed, like [`Self::maintain`].
    fn set_requested(&mut self, _requested: Option<String>) -> Option<StreamSpec> {
        None
    }
    /// What is really playing.
    fn active(&self) -> ActiveOutput {
        ActiveOutput::None
    }
}

/// An output device: cpal `DeviceId` string (`"<host>:<id>"`) and display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

/// The device an output has open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ActiveOutput {
    /// Nothing open (null output, or no device could be opened).
    #[default]
    None,
    /// The system default (nothing requested, or the requested device is unavailable).
    Default(DeviceInfo),
    /// The requested device.
    Device(DeviceInfo),
}

/// Builds the output on the engine thread.
pub type OutputFactory = Box<dyn FnOnce() -> Result<Box<dyn Output>> + Send>;

/// State shared between the engine thread, the output and `Engine` handles.
#[derive(Debug)]
pub(crate) struct Shared {
    /// Target gain as f32 bits.
    pub gain: AtomicU32,
    /// When false the sink outputs silence and consumes nothing.
    pub playing: AtomicBool,
    /// Bumped by the engine to ask the sink to drop everything in the ring.
    pub flush_epoch: AtomicU64,
    /// Last epoch the sink has drained.
    pub acked_epoch: AtomicU64,
    /// Frames consumed since the last acknowledged flush.
    pub frames_played: AtomicU64,
    /// Track position (ms) at the last flush.
    pub base_ms: AtomicU64,
    /// Output sample rate, for position math.
    pub rate: AtomicU32,
}

impl Shared {
    pub fn new(gain: f32) -> Self {
        Self {
            gain: AtomicU32::new(gain.to_bits()),
            playing: AtomicBool::new(false),
            flush_epoch: AtomicU64::new(0),
            acked_epoch: AtomicU64::new(0),
            frames_played: AtomicU64::new(0),
            base_ms: AtomicU64::new(0),
            rate: AtomicU32::new(0),
        }
    }

    pub fn flush_pending(&self) -> bool {
        self.flush_epoch.load(Ordering::Acquire) != self.acked_epoch.load(Ordering::Acquire)
    }

    pub fn position_ms(&self) -> u64 {
        let base = self.base_ms.load(Ordering::Acquire);
        if self.flush_pending() {
            return base;
        }
        let rate = u64::from(self.rate.load(Ordering::Relaxed).max(1));
        base + self.frames_played.load(Ordering::Acquire) * 1000 / rate
    }
}

/// Consumer end of the ring plus the final volume stage.
pub struct Sink {
    consumer: Consumer<f32>,
    /// Pre-gain `[mono, left, right]` copy of what is played, for [`crate::Spectrum`].
    /// Dropped when full.
    tap: Producer<TapFrame>,
    shared: Arc<Shared>,
    seen_epoch: u64,
    gain: f32,
}

impl Sink {
    pub(crate) fn new(
        consumer: Consumer<f32>,
        tap: Producer<TapFrame>,
        shared: Arc<Shared>,
    ) -> Self {
        let gain = f32::from_bits(shared.gain.load(Ordering::Relaxed));
        Self {
            consumer,
            tap,
            shared,
            seen_epoch: 0,
            gain,
        }
    }

    /// Drops everything in the ring without counting it as played.
    pub(crate) fn discard(&mut self) {
        let n = self.consumer.slots();
        if let Ok(chunk) = self.consumer.read_chunk(n) {
            chunk.commit_all();
        }
    }

    /// Fills `out` (interleaved, `channels` wide) from the ring; real-time safe.
    /// Missing samples (underrun, paused) become silence.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let epoch = self.shared.flush_epoch.load(Ordering::Acquire);
        if epoch != self.seen_epoch {
            let n = self.consumer.slots();
            if let Ok(chunk) = self.consumer.read_chunk(n) {
                chunk.commit_all();
            }
            self.shared.frames_played.store(0, Ordering::Release);
            let _ = self.tap.push(crate::spectrum::FLUSH_MARK);
            self.seen_epoch = epoch;
            self.shared.acked_epoch.store(epoch, Ordering::Release);
        }
        if !self.shared.playing.load(Ordering::Acquire) {
            out.fill(0.0);
            return;
        }
        let mut n = self.consumer.slots().min(out.len());
        n -= n % channels;
        if let Ok(chunk) = self.consumer.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            out[..a.len()].copy_from_slice(a);
            out[a.len()..n].copy_from_slice(b);
            chunk.commit_all();
        }
        out[n..].fill(0.0);

        // Pre-gain copy for the analyzer: the mono mix, then the front left and right (a
        // mono device: its one channel twice). Push is wait-free; drop what doesn't fit.
        let room = self.tap.slots();
        for frame in out[..n].chunks_exact(channels).take(room) {
            let mono = frame.iter().sum::<f32>() / channels as f32;
            let right = frame.get(1).copied().unwrap_or(frame[0]);
            let _ = self.tap.push([mono, frame[0], right]);
        }

        // Linear ramp to the target gain over this buffer avoids zipper noise.
        let target = f32::from_bits(self.shared.gain.load(Ordering::Relaxed));
        let frames = out.len() / channels;
        if (target - self.gain).abs() < f32::EPSILON || frames == 0 {
            out.iter_mut().for_each(|s| *s *= target);
        } else {
            let step = (target - self.gain) / frames as f32;
            for frame in out.chunks_exact_mut(channels) {
                self.gain += step;
                frame.iter_mut().for_each(|s| *s *= self.gain);
            }
        }
        self.gain = target;
        self.shared
            .frames_played
            .fetch_add((n / channels) as u64, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(cap: usize) -> (rtrb::Producer<f32>, Sink, Arc<Shared>) {
        let (p, s, shared, _) = sink_tap(cap, 64);
        (p, s, shared)
    }

    fn sink_tap(cap: usize, tap: usize) -> (Producer<f32>, Sink, Arc<Shared>, Consumer<TapFrame>) {
        let (p, c) = rtrb::RingBuffer::new(cap);
        let (tp, tc) = rtrb::RingBuffer::new(tap);
        let shared = Arc::new(Shared::new(1.0));
        shared.rate.store(1000, Ordering::Relaxed);
        (p, Sink::new(c, tp, shared.clone()), shared, tc)
    }

    #[test]
    fn tap_gets_pre_gain_mono_and_channels_and_drops_overflow() {
        let (mut p, mut s, shared, mut tap) = sink_tap(16, 3);
        shared.gain.store(0.0f32.to_bits(), Ordering::Relaxed);
        let mut out = [0.0; 8];
        s.fill(&mut out, 2); // paused: nothing tapped
        assert_eq!(tap.slots(), 0);
        shared.flush_epoch.fetch_add(1, Ordering::AcqRel);
        s.fill(&mut out, 2); // flush ack: one marker
        assert!(tap.pop().unwrap()[0].is_nan());
        shared.playing.store(true, Ordering::Release);
        for v in [1.0, 0.0, 0.5, 0.5, 0.2, 0.4, 0.9, 0.9] {
            p.push(v).unwrap();
        }
        s.fill(&mut out, 2);
        let got: Vec<TapFrame> = std::iter::from_fn(|| tap.pop().ok()).collect();
        assert_eq!(got.len(), 3);
        let near = |a: TapFrame, b: TapFrame| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        assert!(near(got[0], [0.5, 1.0, 0.0]), "{got:?}");
        assert!(near(got[1], [0.5, 0.5, 0.5]), "{got:?}");
        assert!(near(got[2], [0.3, 0.2, 0.4]), "{got:?}");
    }

    #[test]
    fn paused_sink_outputs_silence_and_keeps_samples() {
        let (mut p, mut s, shared) = sink(8);
        p.push(0.5).unwrap();
        p.push(0.5).unwrap();
        let mut out = [1.0; 4];
        s.fill(&mut out, 2);
        assert_eq!(out, [0.0; 4]);
        shared.playing.store(true, Ordering::Release);
        s.fill(&mut out, 2);
        assert_eq!(out, [0.5, 0.5, 0.0, 0.0]);
        assert_eq!(shared.frames_played.load(Ordering::Acquire), 1);
        assert_eq!(shared.position_ms(), 1);
    }

    #[test]
    fn flush_drops_ring_and_acks() {
        let (mut p, mut s, shared) = sink(8);
        shared.playing.store(true, Ordering::Release);
        for _ in 0..4 {
            p.push(0.5).unwrap();
        }
        shared.flush_epoch.fetch_add(1, Ordering::AcqRel);
        shared.base_ms.store(500, Ordering::Release);
        assert!(shared.flush_pending());
        assert_eq!(shared.position_ms(), 500);
        let mut out = [1.0; 4];
        s.fill(&mut out, 2);
        assert_eq!(out, [0.0; 4]);
        assert!(!shared.flush_pending());
        assert_eq!(p.slots(), 8);
    }

    #[test]
    fn gain_ramps_to_target() {
        let (mut p, mut s, shared) = sink(8);
        shared.playing.store(true, Ordering::Release);
        shared.gain.store(0.0f32.to_bits(), Ordering::Relaxed);
        for _ in 0..4 {
            p.push(1.0).unwrap();
        }
        let mut out = [0.0; 4];
        s.fill(&mut out, 1);
        assert!(out[0] > out[3] && out[3].abs() < 1e-6, "{out:?}");
    }
}
