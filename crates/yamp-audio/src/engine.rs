//! The engine: a handle plus a dedicated decode thread.
//!
//! Thread loop: handle commands → decode → convert → pipeline → push into the ring until it
//! is full, then sleep. While nothing plays the thread blocks on its command channel and the
//! output device is paused after a short grace period, so idle costs no CPU.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rtrb::{Producer, RingBuffer};

use crate::eq::{EqNode, EqParams};
use crate::node::AudioNode;
use crate::output::{ActiveOutput, CpalOutput, NullOutput, Shared, Sink};
use crate::spectrum::Spectrum;
use crate::{Converter, Decoder, Error, Output, OutputFactory, Pipeline, Result, StreamSpec};

/// Ring buffer length.
const RING_MS: u64 = 500;
/// Spectrum tap capacity (frames, ~170 ms at 48 kHz).
const TAP_CAPACITY: usize = 8192;
/// Sleep while the ring is full.
const REFILL_WAIT: Duration = Duration::from_millis(RING_MS / 4);
/// Poll interval while waiting for the output to acknowledge a flush.
const FLUSH_WAIT: Duration = Duration::from_millis(5);
/// How long the device keeps running after playback stops (avoids churn between tracks).
const DEVICE_GRACE: Duration = Duration::from_millis(500);

/// Something the engine reports on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    /// The current track played to its end; the engine is now idle.
    TrackEnded,
    /// A decode or device error. A decode error mid-track is followed by `TrackEnded`.
    Error(String),
    /// The output opened another device (user switch, fallback or recovery).
    OutputChanged(ActiveOutput),
    /// The EQ node's auto headroom changed; read it with [`Engine::eq_headroom_db`].
    EqHeadroomChanged,
}

/// What `load` learned about a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackInfo {
    pub duration_ms: Option<u64>,
    pub source: StreamSpec,
}

enum Cmd {
    Load {
        path: PathBuf,
        autoplay: bool,
        reply: SyncSender<Result<TrackInfo>>,
    },
    Play,
    Pause,
    Stop,
    Seek(u64),
    SetVolume(u8),
    SetEq(EqParams),
    SetReserve(f32),
    SetDevice {
        requested: Option<String>,
        reply: SyncSender<()>,
    },
    Shutdown,
}

/// Handle to the audio thread. Dropping it stops playback and joins the thread.
pub struct Engine {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
    output_spec: StreamSpec,
    spectrum: Spectrum,
    active: Arc<Mutex<ActiveOutput>>,
    /// Automatic level change of the EQ node, f32 bits (dB, spec 045).
    eq_headroom: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

/// Maps a 0..=100 volume to a gain with a cubic (perceptual) curve.
pub fn volume_to_gain(volume: u8) -> f32 {
    let v = f32::from(volume.min(100)) / 100.0;
    v * v * v
}

impl Engine {
    /// Starts the engine thread. `reserve_db` is the EQ's hidden level reserve (spec 045).
    /// `on_event` runs on that thread; keep it cheap.
    pub fn new(
        factory: OutputFactory,
        pipeline: Pipeline,
        volume: u8,
        reserve_db: f32,
        on_event: impl FnMut(EngineEvent) + Send + 'static,
    ) -> Result<Self> {
        let shared = Arc::new(Shared::new(volume_to_gain(volume)));
        let (tx, rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let (tap, tap_rx) = RingBuffer::new(TAP_CAPACITY);
        let spectrum = Spectrum::new(tap_rx, shared.clone());
        let thread_shared = shared.clone();
        let active = Arc::new(Mutex::new(ActiveOutput::None));
        let thread_active = active.clone();
        let eq_headroom = Arc::new(AtomicU32::new(0f32.to_bits()));
        let thread_headroom = eq_headroom.clone();
        let thread = std::thread::Builder::new()
            .name("yamp-audio".into())
            .spawn(move || {
                let worker = Worker::start(
                    factory,
                    pipeline,
                    volume,
                    reserve_db,
                    thread_shared,
                    tap,
                    rx,
                    thread_active,
                    thread_headroom,
                    Box::new(on_event),
                );
                match worker {
                    Ok(mut w) => {
                        let _ = init_tx.send(Ok(w.spec));
                        w.run();
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| Error::Output(e.to_string()))?;
        let output_spec = init_rx.recv().map_err(|_| Error::EngineGone)??;
        Ok(Self {
            tx,
            shared,
            output_spec,
            spectrum,
            active,
            eq_headroom,
            thread: Some(thread),
        })
    }

    /// Engine playing through the default sound device.
    pub fn with_cpal(
        requested: Option<String>,
        volume: u8,
        reserve_db: f32,
        on_event: impl FnMut(EngineEvent) + Send + 'static,
    ) -> Result<Self> {
        let factory: OutputFactory = Box::new(move || Ok(Box::new(CpalOutput::open(requested)?)));
        Self::new(factory, Pipeline::new(), volume, reserve_db, on_event)
    }

    /// Engine that discards audio in real time (tests, headless).
    pub fn with_null(
        spec: StreamSpec,
        volume: u8,
        reserve_db: f32,
        on_event: impl FnMut(EngineEvent) + Send + 'static,
    ) -> Result<Self> {
        let factory: OutputFactory = Box::new(move || Ok(Box::new(NullOutput::new(spec))));
        Self::new(factory, Pipeline::new(), volume, reserve_db, on_event)
    }

    /// Output format chosen at start.
    pub fn output_spec(&self) -> StreamSpec {
        self.output_spec
    }

    /// Replaces the current track. Blocks until the file is opened and its first packet
    /// decoded, so unplayable files fail here. With `autoplay` false the track waits paused.
    pub fn load(&self, path: &Path, autoplay: bool) -> Result<TrackInfo> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Cmd::Load {
            path: path.to_path_buf(),
            autoplay,
            reply,
        })?;
        rx.recv().map_err(|_| Error::EngineGone)?
    }

    pub fn play(&self) -> Result<()> {
        self.send(Cmd::Play)
    }

    pub fn pause(&self) -> Result<()> {
        self.send(Cmd::Pause)
    }

    /// Unloads the track; the position goes back to 0.
    pub fn stop(&self) -> Result<()> {
        self.send(Cmd::Stop)
    }

    /// Seeks within the current track (clamped to its duration).
    pub fn seek(&self, ms: u64) -> Result<()> {
        self.send(Cmd::Seek(ms))
    }

    /// Switches the output to `requested` (a device id; `None` = system default) and
    /// returns once the device is re-opened. Track, position and play state are kept.
    pub fn set_device(&self, requested: Option<String>) -> Result<()> {
        let (reply, rx) = mpsc::sync_channel(1);
        self.send(Cmd::SetDevice { requested, reply })?;
        rx.recv().map_err(|_| Error::EngineGone)
    }

    /// The device the output really has open.
    pub fn active_output(&self) -> ActiveOutput {
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Takes effect at the next output buffer. The EQ node's loudness contour and
    /// headroom follow it (after the samples already in the ring).
    pub fn set_volume(&self, volume: u8) {
        self.shared
            .gain
            .store(volume_to_gain(volume).to_bits(), Ordering::Relaxed);
        let _ = self.send(Cmd::SetVolume(volume));
    }

    /// Sets the EQ curve (`None` = EQ off) and loudness. Crossfaded; heard after the
    /// samples already in the ring.
    pub fn set_eq(&self, params: EqParams) -> Result<()> {
        self.send(Cmd::SetEq(params))
    }

    /// Sets the EQ level reserve in dB (spec 045 `R`). Crossfaded like [`Self::set_eq`].
    pub fn set_reserve(&self, reserve_db: f32) -> Result<()> {
        self.send(Cmd::SetReserve(reserve_db))
    }

    /// The EQ node's automatic level change in dB (`gain − pre`, spec 045), as of the last
    /// processed change.
    pub fn eq_headroom_db(&self) -> f32 {
        f32::from_bits(self.eq_headroom.load(Ordering::Relaxed))
    }

    /// Handle for spectrum frames of what is being played (pre-volume).
    pub fn spectrum(&self) -> Spectrum {
        self.spectrum.clone()
    }

    /// Position of what is being heard, in ms.
    pub fn position_ms(&self) -> u64 {
        self.shared.position_ms()
    }

    fn send(&self, cmd: Cmd) -> Result<()> {
        self.tx.send(cmd).map_err(|_| Error::EngineGone)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Track {
    decoder: Decoder,
    converter: Converter,
    duration_ms: Option<u64>,
    /// Last decoded chunk (reused allocation).
    chunk: Vec<f32>,
    /// Converted samples not yet in the ring.
    pending: Vec<f32>,
    pending_pos: usize,
    /// Decoder exhausted and converter flushed.
    eof: bool,
    /// Frames pushed since the last flush.
    pushed: u64,
}

struct Worker {
    rx: Receiver<Cmd>,
    on_event: Box<dyn FnMut(EngineEvent) + Send>,
    shared: Arc<Shared>,
    output: Box<dyn Output>,
    spec: StreamSpec,
    pipeline: Pipeline,
    /// Always run after `pipeline`.
    eq: EqNode,
    eq_headroom: Arc<AtomicU32>,
    producer: Producer<f32>,
    track: Option<Track>,
    /// Last published `output.active()`.
    active: Arc<Mutex<ActiveOutput>>,
    playing: bool,
    device_running: bool,
    /// When playback last stopped while the device was running.
    idle_since: Option<Instant>,
}

impl Worker {
    #[allow(clippy::too_many_arguments)]
    fn start(
        factory: OutputFactory,
        mut pipeline: Pipeline,
        volume: u8,
        reserve_db: f32,
        shared: Arc<Shared>,
        tap: Producer<crate::spectrum::TapFrame>,
        rx: Receiver<Cmd>,
        active: Arc<Mutex<ActiveOutput>>,
        eq_headroom: Arc<AtomicU32>,
        on_event: Box<dyn FnMut(EngineEvent) + Send>,
    ) -> Result<Self> {
        let mut output = factory()?;
        let spec = output.spec();
        if spec.sample_rate == 0 || spec.channels == 0 {
            return Err(Error::Output(format!("bad output format {spec:?}")));
        }
        let capacity =
            (u64::from(spec.sample_rate) * RING_MS / 1000) as usize * usize::from(spec.channels);
        let (producer, consumer) = RingBuffer::new(capacity);
        shared.rate.store(spec.sample_rate, Ordering::Relaxed);
        output.start(Sink::new(consumer, tap, shared.clone()))?;
        pipeline.configure(spec);
        let mut eq = EqNode::new(reserve_db);
        eq.set_volume(volume);
        eq.configure(spec);
        eq_headroom.store(eq.headroom_db().to_bits(), Ordering::Relaxed);
        *active.lock().unwrap_or_else(|e| e.into_inner()) = output.active();
        Ok(Self {
            rx,
            on_event,
            shared,
            output,
            spec,
            pipeline,
            eq,
            eq_headroom,
            producer,
            track: None,
            active,
            playing: false,
            device_running: false,
            idle_since: None,
        })
    }

    fn run(&mut self) {
        loop {
            let cmd = match self.wait_time() {
                None => match self.rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => return,
                },
                Some(d) if d.is_zero() => match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                },
                Some(d) => match self.rx.recv_timeout(d) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };
            if let Some(cmd) = cmd {
                if !self.handle(cmd) {
                    return;
                }
                while let Ok(cmd) = self.rx.try_recv() {
                    if !self.handle(cmd) {
                        return;
                    }
                }
            }
            self.work();
            self.sync_device();
        }
    }

    /// How long the loop may sleep; `None` = until the next command.
    fn wait_time(&self) -> Option<Duration> {
        if !self.playing || self.track.is_none() {
            return match (self.device_running, self.idle_since) {
                (true, Some(t)) => Some(DEVICE_GRACE.saturating_sub(t.elapsed())),
                _ => None,
            };
        }
        if self.shared.flush_pending() {
            return Some(FLUSH_WAIT);
        }
        let track = self.track.as_ref()?;
        if track.pending_pos < track.pending.len() {
            return Some(REFILL_WAIT);
        }
        if track.eof {
            let played = self.shared.frames_played.load(Ordering::Acquire);
            let left = self.spec.frames_to_ms(track.pushed.saturating_sub(played));
            return Some(Duration::from_millis(left.clamp(5, RING_MS / 4)));
        }
        Some(Duration::ZERO)
    }

    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Load {
                path,
                autoplay,
                reply,
            } => {
                self.track = None;
                self.flush(0);
                let result = self.open_track(&path);
                let ok = result.is_ok();
                let _ = reply.send(result.map(|t| {
                    let info = TrackInfo {
                        duration_ms: t.duration_ms,
                        source: t.converter.input(),
                    };
                    self.track = Some(t);
                    info
                }));
                self.set_playing(ok && autoplay);
            }
            Cmd::Play => self.set_playing(self.track.is_some()),
            Cmd::Pause => self.set_playing(false),
            Cmd::Stop => {
                self.track = None;
                self.set_playing(false);
                self.flush(0);
            }
            Cmd::Seek(ms) => self.seek(ms),
            Cmd::SetVolume(volume) => {
                self.eq.set_volume(volume);
                self.publish_headroom();
            }
            Cmd::SetEq(params) => {
                self.eq.set_params(params);
                self.publish_headroom();
            }
            Cmd::SetReserve(reserve_db) => {
                self.eq.set_reserve(reserve_db);
                self.publish_headroom();
            }
            Cmd::SetDevice { requested, reply } => {
                if let Some(spec) = self.output.set_requested(requested) {
                    self.reconfigure(spec);
                }
                self.publish_active();
                let _ = reply.send(());
            }
            Cmd::Shutdown => return false,
        }
        true
    }

    fn open_track(&mut self, path: &Path) -> Result<Track> {
        let decoder = Decoder::open(path)?;
        let converter = Converter::new(decoder.spec(), self.spec)?;
        self.pipeline.reset();
        self.eq.reset();
        Ok(Track {
            duration_ms: decoder.duration_ms(),
            decoder,
            converter,
            chunk: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            eof: false,
            pushed: 0,
        })
    }

    fn seek(&mut self, ms: u64) {
        let Some(track) = self.track.as_mut() else {
            return;
        };
        let ms = track.duration_ms.map_or(ms, |d| ms.min(d));
        track.pending.clear();
        track.pending_pos = 0;
        track.pushed = 0;
        track.converter.reset();
        self.pipeline.reset();
        self.eq.reset();
        match track.decoder.seek(ms) {
            Ok(actual) => {
                track.eof = false;
                self.flush(actual);
            }
            Err(e) => {
                // Usually a seek past the last packet: just end the track.
                tracing::debug!("seek to {ms} ms failed: {e}");
                track.eof = true;
                self.flush(ms);
            }
        }
    }

    /// Asks the sink to drop the ring; nothing is pushed until it acknowledges.
    fn flush(&mut self, base_ms: u64) {
        self.shared.base_ms.store(base_ms, Ordering::Release);
        self.shared.flush_epoch.fetch_add(1, Ordering::AcqRel);
    }

    fn set_playing(&mut self, playing: bool) {
        if self.playing && !playing {
            self.idle_since = Some(Instant::now());
        }
        self.playing = playing;
        self.shared.playing.store(playing, Ordering::Release);
    }

    fn emit(&mut self, event: EngineEvent) {
        (self.on_event)(event);
    }

    /// Fills the ring as far as possible.
    fn work(&mut self) {
        if let Some(spec) = self.output.maintain() {
            self.reconfigure(spec);
        }
        self.publish_active();
        if !self.playing || self.track.is_none() {
            return;
        }
        if self.shared.flush_pending() {
            return;
        }
        let ch = usize::from(self.spec.channels);
        let mut errors = Vec::new();
        let mut ended = false;
        let Self {
            track: Some(track),
            producer,
            shared,
            pipeline,
            eq,
            spec,
            ..
        } = self
        else {
            return;
        };
        loop {
            if track.pending_pos < track.pending.len() {
                let left = track.pending.len() - track.pending_pos;
                let mut n = producer.slots().min(left);
                n -= n % ch;
                if n > 0 {
                    let from = track.pending_pos;
                    if let Ok(chunk) = producer.write_chunk_uninit(n) {
                        chunk.fill_from_iter(track.pending[from..from + n].iter().copied());
                        track.pending_pos += n;
                        track.pushed += (n / ch) as u64;
                    }
                }
                if track.pending_pos < track.pending.len() {
                    break; // ring full
                }
            }
            if track.eof {
                ended = shared.frames_played.load(Ordering::Acquire) >= track.pushed;
                break;
            }
            track.pending.clear();
            track.pending_pos = 0;
            match track.decoder.next_chunk(&mut track.chunk) {
                Ok(true) => {
                    if track.decoder.spec() != track.converter.input() {
                        track.converter.flush(&mut track.pending);
                        match Converter::new(track.decoder.spec(), *spec) {
                            Ok(c) => track.converter = c,
                            Err(e) => {
                                errors.push(e.to_string());
                                track.eof = true;
                            }
                        }
                    }
                    if !track.eof {
                        track.converter.process(&track.chunk, &mut track.pending);
                    }
                }
                Ok(false) => {
                    track.converter.flush(&mut track.pending);
                    track.eof = true;
                }
                Err(e) => {
                    errors.push(e.to_string());
                    track.converter.flush(&mut track.pending);
                    track.eof = true;
                }
            }
            let whole = track.pending.len() - track.pending.len() % ch;
            pipeline.process(&mut track.pending[..whole]);
            eq.process(&mut track.pending[..whole]);
        }
        for e in errors {
            self.emit(EngineEvent::Error(e));
        }
        if ended {
            self.track = None;
            self.set_playing(false);
            self.flush(0);
            self.emit(EngineEvent::TrackEnded);
        }
    }

    /// Stores the EQ headroom and reports a change.
    fn publish_headroom(&mut self) {
        let db = self.eq.headroom_db();
        let old = f32::from_bits(self.eq_headroom.swap(db.to_bits(), Ordering::Relaxed));
        // By value: a recomputed 0 dB may be -0.0.
        if old != db {
            self.emit(EngineEvent::EqHeadroomChanged);
        }
    }

    /// Stores the output's open device and reports a change.
    fn publish_active(&mut self) {
        let now = self.output.active();
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active == now {
            return;
        }
        *active = now.clone();
        drop(active);
        self.emit(EngineEvent::OutputChanged(now));
    }

    /// The device came back with another format: rebuild the conversion and resume where
    /// the listener was.
    fn reconfigure(&mut self, spec: StreamSpec) {
        tracing::info!("output format changed to {spec:?}");
        let position = self.shared.position_ms();
        self.spec = spec;
        self.shared.rate.store(spec.sample_rate, Ordering::Relaxed);
        self.pipeline.configure(spec);
        self.eq.configure(spec);
        self.publish_headroom();
        if let Some(track) = self.track.as_mut() {
            match Converter::new(track.decoder.spec(), spec) {
                Ok(c) => track.converter = c,
                Err(e) => {
                    self.track = None;
                    self.set_playing(false);
                    self.flush(0);
                    self.emit(EngineEvent::Error(e.to_string()));
                    self.emit(EngineEvent::TrackEnded);
                    return;
                }
            }
        }
        self.seek(position);
    }

    /// Runs the device while playing; pauses it after a grace period of silence.
    fn sync_device(&mut self) {
        let want = self.playing
            || (self.device_running && self.idle_since.is_some_and(|t| t.elapsed() < DEVICE_GRACE));
        if want == self.device_running {
            return;
        }
        let result = if want {
            self.output.play()
        } else {
            self.output.pause()
        };
        self.device_running = want;
        if want {
            self.idle_since = None;
        }
        if let Err(e) = result {
            tracing::warn!("audio output: {e}");
            self.emit(EngineEvent::Error(e.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum::{BANDS, band_edge};
    use crate::testutil::write_wav;
    use std::sync::mpsc::Receiver;

    fn engine() -> (Engine, Receiver<EngineEvent>) {
        let (tx, rx) = mpsc::channel();
        let e = Engine::with_null(StreamSpec::new(48_000, 2), 70, 0.0, move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        (e, rx)
    }

    fn wav(dir: &tempfile::TempDir, name: &str, ms: u32) -> PathBuf {
        let path = dir.path().join(name);
        write_wav(&path, 44_100, 1, 44_100 * ms / 1000);
        path
    }

    #[test]
    fn volume_curve() {
        assert_eq!(volume_to_gain(0), 0.0);
        assert_eq!(volume_to_gain(100), 1.0);
        assert_eq!(volume_to_gain(200), 1.0);
        assert!((volume_to_gain(50) - 0.125).abs() < 1e-6);
    }

    #[test]
    fn track_end_fires_after_real_time_playback() {
        let dir = tempfile::tempdir().unwrap();
        let (e, rx) = engine();
        let info = e.load(&wav(&dir, "a.wav", 300), true).unwrap();
        assert_eq!(info.duration_ms, Some(300));
        assert_eq!(info.source, StreamSpec::new(44_100, 1));
        let start = Instant::now();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(EngineEvent::TrackEnded)
        );
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(250),
            "ended too early: {took:?}"
        );
        assert_eq!(e.position_ms(), 0);
    }

    #[test]
    fn pause_freezes_position_and_play_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let (e, rx) = engine();
        e.load(&wav(&dir, "a.wav", 400), true).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        e.pause().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let p = e.position_ms();
        assert!(p > 50 && p < 300, "position {p}");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(e.position_ms(), p);
        assert!(rx.try_recv().is_err());
        e.play().unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(EngineEvent::TrackEnded)
        );
    }

    #[test]
    fn seek_moves_position() {
        let dir = tempfile::tempdir().unwrap();
        let (e, rx) = engine();
        e.load(&wav(&dir, "a.wav", 2_000), false).unwrap();
        e.seek(1_700).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(e.position_ms(), 1_700);
        e.play().unwrap();
        let start = Instant::now();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(EngineEvent::TrackEnded)
        );
        assert!(start.elapsed() < Duration::from_millis(1_000));
    }

    #[test]
    fn stop_resets_and_never_ends() {
        let dir = tempfile::tempdir().unwrap();
        let (e, rx) = engine();
        e.load(&wav(&dir, "a.wav", 300), true).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        e.stop().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(e.position_ms(), 0);
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        e.play().unwrap(); // nothing loaded: no-op
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn spectrum_frames_follow_playback() {
        let dir = tempfile::tempdir().unwrap();
        let (e, _rx) = engine();
        let sp = e.spectrum();
        let mut seen = 0;
        assert!(sp.frame(&mut seen).is_none(), "nothing played yet");
        e.load(&wav(&dir, "a.wav", 2_000), true).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let f = sp.frame(&mut seen).expect("frame while playing");
        let b = f.bands;
        // The test tone is 440 Hz.
        let k = (0..BANDS)
            .find(|&i| band_edge(i) <= 440.0 && 440.0 < band_edge(i + 1))
            .unwrap();
        assert_eq!(b[k], *b.iter().max().unwrap(), "{b:?}");
        assert!(b[k] > 100, "{b:?}");
        // A mono source plays on both channels: equal peaks, about as high as the tone.
        assert_eq!(f.peaks[0], f.peaks[1]);
        assert!(f.peaks[0] >= b[k], "{f:?}");
        e.pause().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let _ = sp.frame(&mut seen);
        assert!(sp.frame(&mut seen).is_none(), "no new audio while paused");
        e.seek(0).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        // The flush cleared the window: a frame now would be silence, and none is new.
        assert!(sp.frame(&mut seen).is_none());
    }

    fn band_of(freq: f32) -> usize {
        (0..BANDS)
            .find(|&i| band_edge(i) <= freq && freq < band_edge(i + 1))
            .unwrap()
    }

    #[test]
    fn set_eq_changes_the_output() {
        use crate::eq::{EqBand, EqBandType, EqCurve};
        let dir = tempfile::tempdir().unwrap();
        let (e, _rx) = engine();
        let sp = e.spectrum();
        let mut seen = 0;
        e.load(&wav(&dir, "a.wav", 3_000), true).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let k = band_of(440.0);
        let before = sp.frame(&mut seen).unwrap().bands[k];
        // Cut around the 440 Hz test tone.
        let mut curve = EqCurve::flat();
        for i in [3, 4] {
            curve.bands[i] = EqBand {
                kind: EqBandType::Peaking,
                gain_db: -12.0,
                q: 1.41,
            };
        }
        e.set_eq(EqParams {
            curve: Some(curve),
            loudness: false,
        })
        .unwrap();
        // The ring still holds up to 500 ms of uncut audio. Keep draining the tap: it
        // drops new samples when full.
        for _ in 0..16 {
            std::thread::sleep(Duration::from_millis(50));
            let _ = sp.frame(&mut seen);
        }
        std::thread::sleep(Duration::from_millis(50));
        let after = sp.frame(&mut seen).unwrap().bands[k];
        assert!(
            i32::from(before) - i32::from(after) > 20,
            "before {before}, after {after}"
        );
        assert!(e.eq_headroom_db().abs() < 1e-3, "a cut needs no headroom");
    }

    fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn reserve_is_published_at_start() {
        let e = Engine::with_null(StreamSpec::new(48_000, 2), 70, 6.0, |_| {}).unwrap();
        assert_eq!(e.eq_headroom_db(), -6.0);
    }

    #[test]
    fn volume_moves_loudness_headroom() {
        let (e, rx) = engine(); // volume 70
        assert_eq!(e.eq_headroom_db(), 0.0);
        e.set_eq(EqParams {
            curve: None,
            loudness: true,
        })
        .unwrap();
        assert!(
            wait_for(|| e.eq_headroom_db() < -3.0),
            "{}",
            e.eq_headroom_db()
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(EngineEvent::EqHeadroomChanged)
        );
        let at_70 = e.eq_headroom_db();
        e.set_volume(30);
        assert!(wait_for(|| e.eq_headroom_db() < at_70 - 1.0));
        e.set_volume(100);
        assert!(wait_for(|| e.eq_headroom_db() == 0.0));
        // One event per change; none when the headroom stays the same.
        e.set_volume(100);
        e.set_eq(EqParams::default()).unwrap();
        let events: Vec<_> =
            std::iter::from_fn(|| rx.recv_timeout(Duration::from_millis(200)).ok()).collect();
        assert_eq!(
            events,
            [
                EngineEvent::EqHeadroomChanged,
                EngineEvent::EqHeadroomChanged
            ]
        );
    }

    #[test]
    fn bad_file_fails_load_and_next_load_works() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.mp3");
        std::fs::write(&bad, b"nope").unwrap();
        let (e, rx) = engine();
        assert!(e.load(&bad, true).is_err());
        assert!(e.load(&dir.path().join("missing.flac"), true).is_err());
        e.load(&wav(&dir, "ok.wav", 100), true).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(EngineEvent::TrackEnded)
        );
    }

    /// Null output whose device switch is scripted: `"slow"` changes the format.
    struct FakeOutput {
        inner: NullOutput,
        spec: StreamSpec,
        active: ActiveOutput,
    }

    impl Output for FakeOutput {
        fn spec(&self) -> StreamSpec {
            self.spec
        }
        fn start(&mut self, sink: Sink) -> Result<()> {
            self.inner.start(sink)
        }
        fn play(&mut self) -> Result<()> {
            self.inner.play()
        }
        fn pause(&mut self) -> Result<()> {
            self.inner.pause()
        }
        fn set_requested(&mut self, requested: Option<String>) -> Option<StreamSpec> {
            let info = |id: &str| crate::DeviceInfo {
                id: id.into(),
                name: id.to_uppercase(),
            };
            self.active = match &requested {
                Some(id) => ActiveOutput::Device(info(id)),
                None => ActiveOutput::Default(info("def")),
            };
            if requested.as_deref() == Some("slow") {
                self.spec = StreamSpec::new(44_100, 2);
                return Some(self.spec);
            }
            None
        }
        fn active(&self) -> ActiveOutput {
            self.active.clone()
        }
    }

    #[test]
    fn set_device_keeps_position_and_pause_and_reports_output() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let spec = StreamSpec::new(48_000, 2);
        let factory: OutputFactory = Box::new(move || {
            Ok(Box::new(FakeOutput {
                inner: NullOutput::new(spec),
                spec,
                active: ActiveOutput::Default(crate::DeviceInfo {
                    id: "def".into(),
                    name: "DEF".into(),
                }),
            }))
        });
        let e = Engine::new(factory, Pipeline::new(), 70, 0.0, move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        assert!(matches!(e.active_output(), ActiveOutput::Default(_)));
        e.load(&wav(&dir, "a.wav", 1_000), false).unwrap();
        e.seek(500).unwrap();

        e.set_device(Some("dev".into())).unwrap();
        let ev = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let EngineEvent::OutputChanged(ActiveOutput::Device(d)) = ev else {
            panic!("{ev:?}");
        };
        assert_eq!(d.id, "dev");
        assert_eq!(e.active_output(), ActiveOutput::Device(d));

        // Format change: re-seeks to the same place and stays paused.
        e.set_device(Some("slow".into())).unwrap();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(EngineEvent::OutputChanged(ActiveOutput::Device(_)))
        ));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(e.position_ms(), 500);
        assert!(rx.try_recv().is_err());

        // Same device again: no event.
        e.set_device(Some("slow".into())).unwrap();
        assert!(rx.try_recv().is_err());

        e.play().unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)),
            Ok(EngineEvent::TrackEnded)
        );
    }
}
