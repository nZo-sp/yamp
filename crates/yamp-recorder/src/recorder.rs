//! The recorder service (spec 047 D3/D4): `idle → recording ⇄ paused → stopped`.
//!
//! One recording at a time. The capture thread calls back with sample blocks; the
//! callback writes them to `audio.wav` and `peaks.bin` (nothing while paused) and keeps
//! the level peaks. A ticker thread emits [`RecorderEvent::Level`] at 20 Hz, flushes the
//! peaks (so the live waveform can read them) and stops the recording at the length
//! limit or after a write error.
//!
//! Locks: `Inner::state` before `Live`. The capture callback only takes `Live`, so
//! dropping the capture (which joins its thread) under `state` can't deadlock.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use yamp_audio::capture::{CaptureEvent, CaptureFormat, CaptureSource};

use crate::session::{NewSession, Session, SessionStore};
use crate::{Error, PeaksWriter, Result, WavWriter, wav};

/// Longest recording (spec 047 D4).
pub const DEFAULT_LIMIT: Duration = Duration::from_secs(4 * 3600);
/// Level tick period (20 Hz).
pub const LEVEL_INTERVAL: Duration = Duration::from_millis(50);
const BYTES_PER_SAMPLE: u64 = 3;

/// Receives sample blocks on the capture thread.
pub type CaptureSink = Box<dyn FnMut(CaptureEvent<'_>) + Send + 'static>;

/// A running capture; dropping it stops the capture and joins its thread.
pub trait RunningCapture: Send {
    fn format(&self) -> CaptureFormat;
    fn dropped_frames(&self) -> u64;
}

/// Where captures come from (cpal in the daemon, a fake in tests).
pub trait CaptureBackend: Send + Sync {
    fn sources(&self) -> Result<Vec<CaptureSource>>;
    fn default_source(&self) -> Option<String>;
    fn start(&self, source: &str, sink: CaptureSink) -> Result<Box<dyn RunningCapture>>;
}

/// The real backend: `yamp_audio::capture`.
pub struct CpalBackend;

impl RunningCapture for yamp_audio::capture::Capture {
    fn format(&self) -> CaptureFormat {
        yamp_audio::capture::Capture::format(self)
    }
    fn dropped_frames(&self) -> u64 {
        yamp_audio::capture::Capture::dropped_frames(self)
    }
}

impl CaptureBackend for CpalBackend {
    fn sources(&self) -> Result<Vec<CaptureSource>> {
        yamp_audio::capture::list_sources().map_err(|e| Error::Capture(e.to_string()))
    }
    fn default_source(&self) -> Option<String> {
        yamp_audio::capture::default_source()
    }
    fn start(&self, source: &str, sink: CaptureSink) -> Result<Box<dyn RunningCapture>> {
        let c = yamp_audio::capture::Capture::start(source, sink)
            .map_err(|e| Error::Capture(e.to_string()))?;
        Ok(Box::new(c))
    }
}

/// The recorder's runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecState {
    Idle,
    Recording,
    Paused,
}

/// A snapshot of the recorder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: RecState,
    /// The running session; when idle, the session the last recording stopped into.
    pub session_id: Option<String>,
    pub source: Option<String>,
    pub source_name: Option<String>,
    pub sample_rate: u32,
    pub channels: u16,
    pub elapsed_ms: u64,
    /// Length limit of this recording (4 h, less if the WAV size limit comes first).
    pub limit_ms: u64,
    /// WAV data bytes written.
    pub bytes: u64,
    pub dropped_frames: u64,
    /// Why the recording stopped by itself (limit, write error).
    pub message: Option<String>,
}

impl Status {
    fn idle() -> Self {
        Self {
            state: RecState::Idle,
            session_id: None,
            source: None,
            source_name: None,
            sample_rate: 0,
            channels: 0,
            elapsed_ms: 0,
            limit_ms: 0,
            bytes: 0,
            dropped_frames: 0,
            message: None,
        }
    }
}

/// A level tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Peak magnitude 0..=1 since the last tick (mono: both equal).
    pub left: f32,
    pub right: f32,
    pub elapsed_ms: u64,
    pub bytes: u64,
    pub dropped_frames: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecorderEvent {
    /// The state changed (start, pause, resume, stop).
    State(Status),
    /// About 20 times a second while recording or paused.
    Level(Level),
}

pub type EventSink = Arc<dyn Fn(RecorderEvent) + Send + Sync>;

/// The recorder service. Cheap to clone.
#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Inner>,
}

struct Inner {
    store: SessionStore,
    backend: Box<dyn CaptureBackend>,
    events: EventSink,
    limit: Duration,
    state: Mutex<State>,
    /// Running ticker threads (tests check that a restart leaves only one).
    tickers: AtomicUsize,
    /// Sessions being saved ([`crate::save::SaveJob`]).
    saving: Mutex<std::collections::HashSet<String>>,
}

enum State {
    Idle {
        last: Option<String>,
        message: Option<String>,
    },
    Active(Box<Active>),
}

struct Active {
    session: Session,
    capture: Box<dyn RunningCapture>,
    live: Arc<Mutex<Live>>,
    limit_frames: u64,
}

/// Shared with the capture callback.
struct Live {
    wav: WavWriter,
    peaks: PeaksWriter,
    channels: usize,
    paused: bool,
    /// Set by `stop`; the callback and the ticker do nothing after it.
    stopped: bool,
    limit_frames: u64,
    limit_hit: bool,
    error: Option<String>,
    /// Levels by audio time: the peak of the block being filled, its frames so far, the
    /// block length ([`LEVEL_INTERVAL`] of frames), and the finished blocks the ticker
    /// sends one per tick. Bursty sources (PulseAudio monitors deliver ~170 ms at once)
    /// so still give one level per interval instead of a held value then a jump.
    block_peak: [f32; 2],
    block_frames: usize,
    block_len: usize,
    levels: VecDeque<[f32; 2]>,
    last_level: [f32; 2],
}

/// Finished level blocks kept at most (older ones are dropped so the meters lag the audio
/// by no more than this many intervals).
const LEVEL_BACKLOG: usize = 6;

impl Live {
    fn write(&mut self, samples: &[f32]) {
        if self.stopped || self.paused || self.limit_hit || self.error.is_some() {
            return;
        }
        let room = self.limit_frames.saturating_sub(self.wav.frames());
        let frames = (samples.len() / self.channels) as u64;
        let take = frames.min(room) as usize * self.channels;
        let samples = &samples[..take];
        if frames as usize * self.channels > take {
            self.limit_hit = true;
        }
        if samples.is_empty() {
            return;
        }
        for frame in samples.chunks_exact(self.channels) {
            for (p, s) in self.block_peak.iter_mut().zip(frame) {
                *p = p.max(s.abs());
            }
            self.block_frames += 1;
            if self.block_frames >= self.block_len {
                let mut p = std::mem::take(&mut self.block_peak);
                if self.channels == 1 {
                    p[1] = p[0];
                }
                self.levels.push_back(p);
                while self.levels.len() > LEVEL_BACKLOG {
                    self.levels.pop_front();
                }
                self.block_frames = 0;
            }
        }
        let r = self
            .wav
            .write(samples)
            .and_then(|()| self.peaks.write(samples));
        if let Err(e) = r {
            self.error = Some(e.to_string());
        }
        if self.wav.frames() >= self.limit_frames {
            self.limit_hit = true;
        }
    }
}

impl Recorder {
    pub fn new(store: SessionStore, backend: Box<dyn CaptureBackend>, events: EventSink) -> Self {
        Self::with_limit(store, backend, events, DEFAULT_LIMIT)
    }

    /// Like [`Recorder::new`] with another length limit (tests).
    pub fn with_limit(
        store: SessionStore,
        backend: Box<dyn CaptureBackend>,
        events: EventSink,
        limit: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                backend,
                events,
                limit,
                state: Mutex::new(State::Idle {
                    last: None,
                    message: None,
                }),
                tickers: AtomicUsize::new(0),
                saving: Mutex::default(),
            }),
        }
    }

    pub(crate) fn saving(&self) -> std::sync::MutexGuard<'_, std::collections::HashSet<String>> {
        self.inner.saving.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn store(&self) -> &SessionStore {
        &self.inner.store
    }

    pub fn sources(&self) -> Result<Vec<CaptureSource>> {
        self.inner.backend.sources()
    }

    pub fn default_source(&self) -> Option<String> {
        self.inner.backend.default_source()
    }

    pub fn status(&self) -> Status {
        status_of(&self.inner.state.lock().expect("recorder lock"))
    }

    /// The id of the session being recorded (recording or paused).
    pub fn active_session(&self) -> Option<String> {
        match &*self.inner.state.lock().expect("recorder lock") {
            State::Active(a) => Some(a.session.id.clone()),
            State::Idle { .. } => None,
        }
    }

    /// Starts recording `source` (default: the backend's default source) into a new
    /// session.
    pub fn start(&self, source: Option<&str>) -> Result<Status> {
        let inner = &self.inner;
        let mut state = inner.state.lock().expect("recorder lock");
        if matches!(*state, State::Active(_)) {
            return Err(Error::AlreadyRecording);
        }
        let source_id = match source {
            Some(s) => s.to_owned(),
            None => inner
                .backend
                .default_source()
                .ok_or(Error::NoSuchSource(String::new()))?,
        };
        let sources = inner.backend.sources()?;
        let Some(src) = sources.into_iter().find(|s| s.id == source_id) else {
            return Err(Error::NoSuchSource(source_id));
        };

        // The writers are created once the format is known; until then the callback
        // finds no `Live` and drops the data.
        let slot: Arc<Mutex<Option<Arc<Mutex<Live>>>>> = Arc::new(Mutex::new(None));
        let slot2 = slot.clone();
        let sink: CaptureSink = Box::new(move |ev| match ev {
            CaptureEvent::Data(samples) => {
                let live = slot2.lock().expect("recorder slot").clone();
                if let Some(live) = live {
                    live.lock().expect("recorder live").write(samples);
                }
            }
            CaptureEvent::Error(e) => tracing::warn!("recorder capture: {e}"),
        });
        let capture = inner.backend.start(&src.id, sink)?;
        let format = capture.format();
        let channels = format.channels.clamp(1, 2);

        let session = inner.store.create(NewSession {
            source: src.id.clone(),
            source_name: src.name.clone(),
            sample_rate: format.sample_rate,
            channels,
            created_ms: now_ms(),
        })?;
        let created = (|| -> Result<_> {
            let wav = WavWriter::create(
                &inner.store.wav_path(&session.id),
                format.sample_rate,
                channels,
            )?;
            let peaks = PeaksWriter::create(
                &inner.store.peaks_path(&session.id),
                format.sample_rate,
                channels,
            )?;
            Ok((wav, peaks))
        })();
        let (wav, peaks) = match created {
            Ok(w) => w,
            Err(e) => {
                drop(capture);
                let _ = inner.store.delete(&session.id);
                return Err(e);
            }
        };
        let by_limit = inner.limit.as_millis() as u64 * u64::from(format.sample_rate) / 1000;
        let by_size = wav::MAX_DATA_BYTES / (u64::from(channels) * BYTES_PER_SAMPLE);
        let limit_frames = by_limit.min(by_size);
        let live = Arc::new(Mutex::new(Live {
            wav,
            peaks,
            channels: usize::from(channels),
            paused: false,
            stopped: false,
            limit_frames,
            limit_hit: false,
            error: None,
            block_peak: [0.0; 2],
            block_frames: 0,
            block_len: (u128::from(format.sample_rate) * LEVEL_INTERVAL.as_millis() / 1000).max(1)
                as usize,
            levels: VecDeque::new(),
            last_level: [0.0; 2],
        }));
        *slot.lock().expect("recorder slot") = Some(live.clone());
        // Only the capture callback may keep the slot: `stop` unwraps `live` once the
        // capture is gone, and it can run as soon as `state` is released.
        drop(slot);
        let ticker_live = Arc::downgrade(&live);
        tracing::info!("recording {} from {}", session.id, src.id);
        *state = State::Active(Box::new(Active {
            session,
            capture,
            live,
            limit_frames,
        }));
        let status = status_of(&state);
        drop(state);

        let weak = Arc::downgrade(inner);
        inner.tickers.fetch_add(1, Ordering::Relaxed);
        if let Err(e) = std::thread::Builder::new()
            .name("yamp-recorder".into())
            .spawn(move || ticker(weak, ticker_live))
        {
            inner.tickers.fetch_sub(1, Ordering::Relaxed);
            drop(inner.stop(None));
            return Err(Error::Io(e));
        }
        (inner.events)(RecorderEvent::State(status.clone()));
        Ok(status)
    }

    pub fn pause(&self) -> Result<Status> {
        self.set_paused(true)
    }

    pub fn resume(&self) -> Result<Status> {
        self.set_paused(false)
    }

    fn set_paused(&self, paused: bool) -> Result<Status> {
        let state = self.inner.state.lock().expect("recorder lock");
        let State::Active(a) = &*state else {
            return Err(Error::NotRecording);
        };
        {
            let mut live = a.live.lock().expect("recorder live");
            if live.paused == paused {
                drop(live);
                return Ok(status_of(&state));
            }
            live.paused = paused;
            if paused {
                // Make everything so far readable on disk.
                let _ = live.wav.update_header();
                let _ = live.peaks.flush();
            }
        }
        let status = status_of(&state);
        drop(state);
        (self.inner.events)(RecorderEvent::State(status.clone()));
        Ok(status)
    }

    /// Stops the recording and closes its session. Returns the stopped session.
    pub fn stop(&self) -> Result<Session> {
        self.inner.stop(None)
    }

    /// A session by id (the running one included, with its live duration).
    pub fn session(&self, id: &str) -> Result<Session> {
        let mut s = self.inner.store.load(id)?;
        if let State::Active(a) = &*self.inner.state.lock().expect("recorder lock")
            && a.session.id == s.id
        {
            s.duration_ms = live_elapsed(a);
        }
        Ok(s)
    }

    /// Saves a session's editable fields; refused while it is being recorded.
    pub fn save_session(&self, session: &Session) -> Result<()> {
        self.check_not_busy(&session.id)?;
        self.inner.store.save(session)
    }

    /// Deletes a session; refused while it is being recorded.
    pub fn delete(&self, id: &str) -> Result<()> {
        self.check_not_busy(id)?;
        self.inner.store.delete(id)?;
        if let State::Idle { last, .. } = &mut *self.inner.state.lock().expect("recorder lock")
            && last.as_deref() == Some(id)
        {
            *last = None;
        }
        Ok(())
    }

    /// `Error::SessionBusy` if `id` is being recorded or saved.
    pub fn check_not_busy(&self, id: &str) -> Result<()> {
        if self.active_session().as_deref() == Some(id) || self.saving().contains(id) {
            return Err(Error::SessionBusy(id.to_owned()));
        }
        Ok(())
    }

    /// Flushes the live peaks of `id` if it is being recorded (for a waveform read).
    pub fn flush_live(&self, id: &str) {
        if let State::Active(a) = &*self.inner.state.lock().expect("recorder lock")
            && a.session.id == id
        {
            let _ = a.live.lock().expect("recorder live").peaks.flush();
        }
    }
}

impl Inner {
    fn stop(&self, message: Option<String>) -> Result<Session> {
        let mut state = self.state.lock().expect("recorder lock");
        let State::Active(_) = &*state else {
            return Err(Error::NotRecording);
        };
        let State::Active(a) = std::mem::replace(
            &mut *state,
            State::Idle {
                last: None,
                message: None,
            },
        ) else {
            unreachable!()
        };
        a.live.lock().expect("recorder live").stopped = true;
        drop(a.capture); // joins the capture thread
        let Active {
            mut session, live, ..
        } = *a;
        let live = Arc::try_unwrap(live)
            .ok()
            .expect("capture callback dropped with the capture")
            .into_inner()
            .expect("recorder live");
        let rate = u64::from(session.sample_rate.max(1));
        let frames = live.wav.finish();
        let peaks = live.peaks.finish();
        let mut message = message;
        let frames = match (frames, peaks) {
            (Ok(f), Ok(_)) => f,
            (f, p) => {
                let e = f
                    .as_ref()
                    .err()
                    .map(ToString::to_string)
                    .or(p.err().map(|e| e.to_string()));
                tracing::warn!("recording {}: closing files: {e:?}", session.id);
                message
                    .get_or_insert_with(|| format!("Recording stopped: {}", e.unwrap_or_default()));
                wav::repair(&self.store.wav_path(&session.id), session.channels).unwrap_or(0)
            }
        };
        session.finish(frames * 1000 / rate);
        let saved = self.store.save(&session);
        tracing::info!(
            "recording {} stopped ({} ms)",
            session.id,
            session.duration_ms
        );
        *state = State::Idle {
            last: Some(session.id.clone()),
            message,
        };
        let status = status_of(&state);
        drop(state);
        (self.events)(RecorderEvent::State(status));
        saved?;
        Ok(session)
    }
}

/// Emits levels until the recording whose writers are `own` ends; stops it at the limit
/// or on a write error.
fn ticker(inner: Weak<Inner>, own: Weak<Mutex<Live>>) {
    tick_loop(&inner, &own);
    if let Some(inner) = inner.upgrade() {
        inner.tickers.fetch_sub(1, Ordering::Relaxed);
    }
}

fn tick_loop(inner: &Weak<Inner>, own: &Weak<Mutex<Live>>) {
    loop {
        std::thread::sleep(LEVEL_INTERVAL);
        let Some(inner) = inner.upgrade() else { return };
        let state = inner.state.lock().expect("recorder lock");
        let State::Active(a) = &*state else { return };
        // A stop and a new start within one tick: that recording has its own ticker.
        if !std::ptr::eq(own.as_ptr(), Arc::as_ptr(&a.live)) {
            return;
        }
        let dropped = a.capture.dropped_frames();
        let rate = u64::from(a.session.sample_rate.max(1));
        let mut live = a.live.lock().expect("recorder live");
        if live.stopped {
            return;
        }
        let stop_msg = if let Some(e) = &live.error {
            Some(format!("Recording stopped: write error: {e}"))
        } else if live.limit_hit {
            Some(format!(
                "Recording stopped: {} limit reached",
                fmt_limit(a.limit_frames * 1000 / rate)
            ))
        } else {
            None
        };
        if let Some(msg) = stop_msg {
            drop(live);
            drop(state);
            tracing::warn!("{msg}");
            if let Err(e) = inner.stop(Some(msg)) {
                tracing::warn!("recorder stop: {e}");
            }
            return;
        }
        let _ = live.peaks.flush();
        let level = if live.paused {
            live.levels.clear();
            [0.0; 2]
        } else if let Some(p) = live.levels.pop_front() {
            live.last_level = p;
            p
        } else {
            // No block finished yet (between bursts): hold the last level.
            live.last_level
        };
        let ev = Level {
            left: level[0],
            right: level[1],
            elapsed_ms: live.wav.frames() * 1000 / rate,
            bytes: live.wav.data_bytes(),
            dropped_frames: dropped,
        };
        // Emitted under the lock so no tick follows the stop event.
        (inner.events)(RecorderEvent::Level(ev));
    }
}

fn status_of(state: &State) -> Status {
    match state {
        State::Idle { last, message } => Status {
            session_id: last.clone(),
            message: message.clone(),
            ..Status::idle()
        },
        State::Active(a) => {
            let live = a.live.lock().expect("recorder live");
            let rate = u64::from(a.session.sample_rate.max(1));
            Status {
                state: if live.paused {
                    RecState::Paused
                } else {
                    RecState::Recording
                },
                session_id: Some(a.session.id.clone()),
                source: Some(a.session.source.clone()),
                source_name: Some(a.session.source_name.clone()),
                sample_rate: a.session.sample_rate,
                channels: a.session.channels,
                elapsed_ms: live.wav.frames() * 1000 / rate,
                limit_ms: a.limit_frames * 1000 / rate,
                bytes: live.wav.data_bytes(),
                dropped_frames: a.capture.dropped_frames(),
                message: None,
            }
        }
    }
}

fn live_elapsed(a: &Active) -> u64 {
    let rate = u64::from(a.session.sample_rate.max(1));
    a.live.lock().expect("recorder live").wav.frames() * 1000 / rate
}

fn fmt_limit(ms: u64) -> String {
    let s = ms / 1000;
    if s.is_multiple_of(3600) {
        format!("{} h", s / 3600)
    } else if s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A capture backend for tests (here and in yampd).
pub mod fake {
    use super::*;
    use yamp_audio::capture::SourceKind;

    /// Sources `fake:out.monitor` (loopback, the default) and `fake:mic` (input); format
    /// 1 kHz stereo unless `format` is set. [`FakeBackend::push`] calls the sink.
    #[derive(Clone, Default)]
    pub struct FakeBackend {
        sink: Arc<Mutex<Option<CaptureSink>>>,
        pub format: Arc<Mutex<Option<CaptureFormat>>>,
    }

    struct FakeCapture {
        sink: Arc<Mutex<Option<CaptureSink>>>,
        format: CaptureFormat,
    }

    impl RunningCapture for FakeCapture {
        fn format(&self) -> CaptureFormat {
            self.format
        }
        fn dropped_frames(&self) -> u64 {
            3
        }
    }

    impl Drop for FakeCapture {
        fn drop(&mut self) {
            *self.sink.lock().unwrap() = None;
        }
    }

    impl FakeBackend {
        pub fn push(&self, samples: &[f32]) {
            if let Some(sink) = self.sink.lock().unwrap().as_mut() {
                sink(CaptureEvent::Data(samples));
            }
        }
    }

    impl CaptureBackend for FakeBackend {
        fn sources(&self) -> Result<Vec<CaptureSource>> {
            Ok(vec![
                CaptureSource {
                    id: "fake:out.monitor".into(),
                    name: "Monitor of Out".into(),
                    kind: SourceKind::Loopback,
                },
                CaptureSource {
                    id: "fake:mic".into(),
                    name: "Mic".into(),
                    kind: SourceKind::Input,
                },
            ])
        }
        fn default_source(&self) -> Option<String> {
            Some("fake:out.monitor".into())
        }
        fn start(&self, _source: &str, sink: CaptureSink) -> Result<Box<dyn RunningCapture>> {
            *self.sink.lock().unwrap() = Some(sink);
            let format = self.format.lock().unwrap().unwrap_or(CaptureFormat {
                sample_rate: 1000,
                channels: 2,
            });
            Ok(Box::new(FakeCapture {
                sink: self.sink.clone(),
                format,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeBackend;
    use super::*;
    use crate::SessionState;
    use std::time::Instant;

    struct Rig {
        _dir: tempfile::TempDir,
        rec: Recorder,
        cap: FakeBackend,
        events: Arc<Mutex<Vec<RecorderEvent>>>,
    }

    fn rig(limit: Duration) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let cap = FakeBackend::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let ev = events.clone();
        let rec = Recorder::with_limit(
            SessionStore::new(dir.path()),
            Box::new(cap.clone()),
            Arc::new(move |e| ev.lock().unwrap().push(e)),
            limit,
        );
        Rig {
            _dir: dir,
            rec,
            cap,
            events,
        }
    }

    fn states(r: &Rig) -> Vec<RecState> {
        r.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                RecorderEvent::State(s) => Some(s.state),
                RecorderEvent::Level(_) => None,
            })
            .collect()
    }

    fn wait_for(mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(3), "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn record_pause_resume_stop() {
        let r = rig(DEFAULT_LIMIT);
        let st = r.rec.start(None).unwrap();
        assert_eq!(st.state, RecState::Recording);
        assert_eq!(st.source.as_deref(), Some("fake:out.monitor"));
        assert_eq!(st.limit_ms, 4 * 3600 * 1000);
        let id = st.session_id.clone().unwrap();
        assert!(matches!(r.rec.start(None), Err(Error::AlreadyRecording)));
        assert!(matches!(r.rec.delete(&id), Err(Error::SessionBusy(_))));

        r.cap.push(&[0.5, -0.25].repeat(500)); // 500 ms
        assert_eq!(r.rec.pause().unwrap().state, RecState::Paused);
        assert_eq!(r.rec.pause().unwrap().state, RecState::Paused); // no-op
        r.cap.push(&[0.9, 0.9].repeat(1000)); // dropped while paused
        assert_eq!(r.rec.status().elapsed_ms, 500);
        r.rec.resume().unwrap();
        r.cap.push(&[0.1, 0.1].repeat(250));

        let s = r.rec.stop().unwrap();
        assert_eq!(s.id, id);
        assert_eq!(s.state, SessionState::Stopped);
        assert_eq!(s.duration_ms, 750);
        assert_eq!(s.segments.len(), 1);
        assert_eq!(r.rec.store().load(&id).unwrap(), s);
        assert_eq!(
            std::fs::metadata(r.rec.store().wav_path(&id))
                .unwrap()
                .len(),
            44 + 750 * 2 * 3
        );
        assert_eq!(
            std::fs::metadata(r.rec.store().peaks_path(&id))
                .unwrap()
                .len(),
            75 * 2 * 6
        );
        let st = r.rec.status();
        assert_eq!(st.state, RecState::Idle);
        assert_eq!(st.session_id.as_deref(), Some(id.as_str()));
        assert_eq!(
            states(&r),
            [
                RecState::Recording,
                RecState::Paused,
                RecState::Recording,
                RecState::Idle
            ]
        );
        assert!(matches!(r.rec.stop(), Err(Error::NotRecording)));
        assert!(matches!(r.rec.pause(), Err(Error::NotRecording)));
        r.rec.delete(&id).unwrap();
        assert_eq!(r.rec.status().session_id, None);
    }

    #[test]
    fn unknown_source() {
        let r = rig(DEFAULT_LIMIT);
        assert!(matches!(
            r.rec.start(Some("fake:nope")),
            Err(Error::NoSuchSource(_))
        ));
        assert_eq!(r.rec.status().state, RecState::Idle);
        assert!(r.rec.store().list().unwrap().is_empty());
        let st = r.rec.start(Some("fake:mic")).unwrap();
        assert_eq!(st.source_name.as_deref(), Some("Mic"));
        r.rec.stop().unwrap();
    }

    #[test]
    fn levels_are_ticked() {
        let r = rig(DEFAULT_LIMIT);
        r.rec.start(None).unwrap();
        r.cap.push(&[0.5, -0.75].repeat(100));
        let level = || {
            r.events.lock().unwrap().iter().find_map(|e| match e {
                RecorderEvent::Level(l) => Some(*l),
                RecorderEvent::State(_) => None,
            })
        };
        wait_for(|| level().is_some());
        let l = level().unwrap();
        assert_eq!((l.left, l.right), (0.5, 0.75));
        assert_eq!(l.elapsed_ms, 100);
        assert_eq!(l.bytes, 100 * 2 * 3);
        assert_eq!(l.dropped_frames, 3);
        r.rec.stop().unwrap();
        let n = r.events.lock().unwrap().len();
        std::thread::sleep(LEVEL_INTERVAL * 3);
        // Nothing after the stop event.
        let ev = r.events.lock().unwrap();
        assert_eq!(ev.len(), n);
        assert!(matches!(ev.last(), Some(RecorderEvent::State(s)) if s.state == RecState::Idle));
    }

    #[test]
    fn a_burst_gives_one_level_per_interval() {
        let r = rig(DEFAULT_LIMIT);
        r.rec.start(None).unwrap();
        // 200 ms delivered at once: four 50 ms blocks of rising loudness.
        let block = |v: f32| [v, -v].repeat(50);
        let burst: Vec<f32> = [0.1, 0.2, 0.3, 0.4].into_iter().flat_map(block).collect();
        r.cap.push(&burst);
        let lefts = || -> Vec<f32> {
            r.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|e| match e {
                    RecorderEvent::Level(l) => Some(l.left),
                    RecorderEvent::State(_) => None,
                })
                .collect()
        };
        wait_for(|| lefts().iter().filter(|v| **v > 0.0).count() >= 5);
        r.rec.stop().unwrap();
        // A tick before the push holds the initial 0.
        let l: Vec<f32> = lefts().into_iter().skip_while(|v| *v == 0.0).collect();
        assert_eq!(l[..4], [0.1, 0.2, 0.3, 0.4], "{l:?}");
        assert_eq!(l[4], 0.4, "then held");
    }

    #[test]
    fn quick_restart_leaves_one_ticker() {
        let r = rig(DEFAULT_LIMIT);
        r.rec.start(None).unwrap();
        r.rec.stop().unwrap();
        // Within one tick: the first ticker must not adopt the new recording.
        r.rec.start(None).unwrap();
        std::thread::sleep(LEVEL_INTERVAL * 3);
        assert_eq!(r.rec.inner.tickers.load(Ordering::Relaxed), 1);
        r.rec.stop().unwrap();
        wait_for(|| r.rec.inner.tickers.load(Ordering::Relaxed) == 0);
    }

    #[test]
    fn stops_at_the_limit() {
        let r = rig(Duration::from_secs(1));
        let id = r.rec.start(None).unwrap().session_id.unwrap();
        r.cap.push(&[0.2; 2 * 800]);
        r.cap.push(&[0.2; 2 * 800]); // 1.6 s pushed, 1 s kept
        wait_for(|| r.rec.status().state == RecState::Idle);
        let st = r.rec.status();
        assert_eq!(
            st.message.as_deref(),
            Some("Recording stopped: 1 s limit reached")
        );
        let s = r.rec.store().load(&id).unwrap();
        assert_eq!(s.duration_ms, 1000);
        assert_eq!(s.state, SessionState::Stopped);
    }

    #[test]
    fn mono_keeps_one_channel() {
        let r = rig(DEFAULT_LIMIT);
        *r.cap.format.lock().unwrap() = Some(CaptureFormat {
            sample_rate: 2000,
            channels: 1,
        });
        r.rec.start(None).unwrap();
        r.cap.push(&[0.3; 1000]);
        let s = r.rec.stop().unwrap();
        assert_eq!((s.channels, s.sample_rate, s.duration_ms), (1, 2000, 500));
    }
}
