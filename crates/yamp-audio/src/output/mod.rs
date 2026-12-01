//! Outputs: the consumer side of the ring buffer.
//!
//! The engine thread pushes samples into an `rtrb` ring. An [`Output`] calls
//! [`Sink::fill`] from its real-time context; the sink is the final node of the pipeline:
//! it drains the ring, applies the atomic volume gain and counts played frames.

mod cpal;
mod null;

pub use self::cpal::CpalOutput;
pub use self::null::NullOutput;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use rtrb::Consumer;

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
    shared: Arc<Shared>,
    seen_epoch: u64,
    gain: f32,
}

impl Sink {
    pub(crate) fn new(consumer: Consumer<f32>, shared: Arc<Shared>) -> Self {
        let gain = f32::from_bits(shared.gain.load(Ordering::Relaxed));
        Self {
            consumer,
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
        let (p, c) = rtrb::RingBuffer::new(cap);
        let shared = Arc::new(Shared::new(1.0));
        shared.rate.store(1000, Ordering::Relaxed);
        (p, Sink::new(c, shared.clone()), shared)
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
