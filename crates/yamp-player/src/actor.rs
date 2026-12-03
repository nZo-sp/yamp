//! The player actor (D3): owns the [`Queue`], the audio [`Engine`] and a library handle.
//!
//! Commands come in over an mpsc channel ([`PlayerHandle`]); state changes go out as
//! [`Event`]s on a broadcast channel. Position ticks fire every 500 ms only while playing,
//! so an idle player wakes up for nothing.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::{Instant, Interval, MissedTickBehavior};
use yamp_audio::{Engine, EngineEvent, Spectrum, StreamSpec};
use yamp_library::{LibraryHandle, SongId, TagExpr};

use crate::plays::PlayClock;
use crate::{Effect, EnqueuePosition, FastRng, Queue, QueueError, Rng, Status};

/// Interval of [`Event::Position`] while playing.
pub const POSITION_TICK: Duration = Duration::from_millis(500);
const EVENT_CAPACITY: usize = 256;
const COMMAND_CAPACITY: usize = 64;

/// Songs to enqueue.
#[derive(Debug, Clone)]
pub enum Source {
    /// Explicit ids, kept in order.
    Songs(Vec<SongId>),
    /// Tag matches, shuffled.
    Tags(TagExpr),
}

/// A player command (one per queue/playback operation of the spec).
#[derive(Debug, Clone)]
pub enum Command {
    Play,
    PlayTags(TagExpr),
    Pause,
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(u64),
    SetVolume(u8),
    /// `None` toggles.
    SetLoop(Option<bool>),
    Clear,
    /// Remove the queue entry at this index (see `Queue::remove`).
    Remove(usize),
    /// Remove these queue entries in one step (see `Queue::remove_many`).
    RemoveMany(Vec<usize>),
    /// Remove every queue entry matching one of these song ids.
    RemoveSongs(Vec<SongId>),
    Move {
        from: usize,
        to: usize,
    },
    /// Shuffle the queue while keeping the current song at its index.
    Shuffle,
    /// Play the queue entry at this index.
    Jump(usize),
    Enqueue {
        source: Source,
        position: EnqueuePosition,
    },
    /// Resolve song paths against a new library folder from now on (the loaded song keeps
    /// playing).
    SetLibraryRoot(PathBuf),
}

/// Something that changed in the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    StatusChanged(Status),
    /// The current song changed or was (re)loaded.
    TrackChanged {
        index: Option<usize>,
        song: Option<SongId>,
        duration_ms: Option<u64>,
    },
    /// Every [`POSITION_TICK`] while playing, and after a seek.
    Position {
        position_ms: u64,
    },
    QueueChanged {
        songs: Vec<SongId>,
        current: Option<usize>,
    },
    VolumeChanged(u8),
    LoopChanged(bool),
    /// A song could not be played, or the audio device failed.
    Error(String),
    /// `song` has played long enough to count as a play (spec 010, P1); once per load or
    /// restart.
    Played {
        song: SongId,
    },
}

/// Full player state (for snapshots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerState {
    pub songs: Vec<SongId>,
    pub current: Option<usize>,
    pub song: Option<SongId>,
    pub status: Status,
    pub loop_on: bool,
    pub volume: u8,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error(transparent)]
    Queue(#[from] QueueError),
    #[error(transparent)]
    Library(#[from] yamp_library::Error),
    #[error("the player is gone")]
    Closed,
}

/// Which audio output the engine uses.
#[derive(Debug, Clone)]
pub enum OutputKind {
    Cpal(Option<String>),
    /// Discards audio in real time (tests, headless).
    Null(StreamSpec),
}

pub struct PlayerConfig {
    /// Songs' `rel_path` is resolved against this.
    pub library_root: PathBuf,
    pub volume: u8,
    pub output: OutputKind,
}

enum Request {
    Command(Command, oneshot::Sender<Result<(), PlayerError>>),
    State(oneshot::Sender<PlayerState>),
}

/// Cloneable handle to the player actor. The actor stops when every handle is dropped.
#[derive(Clone)]
pub struct PlayerHandle {
    tx: mpsc::Sender<Request>,
    events: broadcast::Sender<Event>,
    spectrum: Spectrum,
}

impl PlayerHandle {
    /// Runs a command; returns once its effect on the queue and engine is applied.
    pub async fn send(&self, cmd: Command) -> Result<(), PlayerError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Request::Command(cmd, reply))
            .await
            .map_err(|_| PlayerError::Closed)?;
        rx.await.map_err(|_| PlayerError::Closed)?
    }

    pub async fn state(&self) -> Result<PlayerState, PlayerError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Request::State(reply))
            .await
            .map_err(|_| PlayerError::Closed)?;
        rx.await.map_err(|_| PlayerError::Closed)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Spectrum frames of what the engine plays (see [`Spectrum::bands`]).
    pub fn spectrum(&self) -> &Spectrum {
        &self.spectrum
    }
}

/// Starts the engine and spawns the actor on the current tokio runtime.
pub fn spawn(config: PlayerConfig, library: LibraryHandle) -> yamp_audio::Result<PlayerHandle> {
    let (engine_tx, engine_rx) = mpsc::unbounded_channel();
    let on_event = move |ev| {
        let _ = engine_tx.send(ev);
    };
    let engine = match config.output {
        OutputKind::Cpal(requested) => Engine::with_cpal(requested, config.volume, on_event)?,
        OutputKind::Null(spec) => Engine::with_null(spec, config.volume, on_event)?,
    };
    let spectrum = engine.spectrum();
    let (tx, rx) = mpsc::channel(COMMAND_CAPACITY);
    let (events, _) = broadcast::channel(EVENT_CAPACITY);
    let mut ticker = tokio::time::interval(POSITION_TICK);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let actor = Actor {
        queue: Queue::new(),
        engine: Arc::new(engine),
        engine_rx,
        library,
        root: config.library_root,
        rng: Box::new(FastRng::default()),
        events: events.clone(),
        ticker,
        volume: config.volume.min(100),
        duration_ms: None,
        loads: 0,
        failures: 0,
        track_errored: false,
        clock: PlayClock::default(),
    };
    tokio::spawn(actor.run(rx));
    Ok(PlayerHandle {
        tx,
        events,
        spectrum,
    })
}

struct Actor {
    queue: Queue,
    /// `Arc` so blocking `load` calls can run on the blocking pool.
    engine: Arc<Engine>,
    engine_rx: mpsc::UnboundedReceiver<EngineEvent>,
    library: LibraryHandle,
    root: PathBuf,
    rng: Box<dyn Rng + Send + Sync>,
    events: broadcast::Sender<Event>,
    ticker: Interval,
    volume: u8,
    duration_ms: Option<u64>,
    /// Successful loads so far (detects a reload of the same index).
    loads: u64,
    /// Consecutive songs that failed; capped at the queue length so broken files can't spin.
    failures: usize,
    /// The loaded track reported a decode error.
    track_errored: bool,
    /// Played time of the loaded track, for play counting.
    clock: PlayClock,
}

/// What `emit_changes` compares.
struct Before {
    status: Status,
    current: Option<usize>,
    song: Option<SongId>,
    songs: Vec<SongId>,
    loop_on: bool,
    loads: u64,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::Receiver<Request>) {
        loop {
            let playing = self.queue.status() == Status::Playing;
            tokio::select! {
                req = rx.recv() => match req {
                    Some(Request::Command(cmd, reply)) => {
                        // Count the time played up to this change first.
                        self.count_play();
                        let before = self.before();
                        self.failures = 0;
                        let result = self.command(cmd).await;
                        self.emit_changes(before);
                        let _ = reply.send(result);
                    }
                    Some(Request::State(reply)) => {
                        let _ = reply.send(self.state());
                    }
                    None => break,
                },
                Some(ev) = self.engine_rx.recv() => {
                    self.count_play();
                    let before = self.before();
                    self.engine_event(ev).await;
                    self.emit_changes(before);
                }
                _ = self.ticker.tick(), if playing => {
                    self.emit(Event::Position { position_ms: self.engine.position_ms() });
                    self.count_play();
                }
            }
        }
    }

    fn state(&self) -> PlayerState {
        PlayerState {
            songs: self.queue.songs().to_vec(),
            current: self.queue.current(),
            song: self.queue.current_song(),
            status: self.queue.status(),
            loop_on: self.queue.loop_on(),
            volume: self.volume,
            position_ms: self.engine.position_ms(),
            duration_ms: self.duration_ms,
        }
    }

    async fn command(&mut self, cmd: Command) -> Result<(), PlayerError> {
        let effect = match cmd {
            Command::Play | Command::Toggle => {
                let all = if self.queue.songs().is_empty() {
                    self.library.call(|lib| lib.all_playable_ids()).await?
                } else {
                    Vec::new()
                };
                if matches!(cmd, Command::Play) {
                    self.queue.play(|| all, &mut *self.rng)?
                } else {
                    self.queue.toggle(|| all, &mut *self.rng)?
                }
            }
            Command::PlayTags(expr) => {
                let ids = self
                    .library
                    .call(move |lib| lib.matching_ids(&expr))
                    .await?;
                self.queue.play_tags(ids, &mut *self.rng)?
            }
            Command::Pause => self.queue.pause(),
            Command::Stop => self.queue.stop(),
            Command::Next => self.queue.next(),
            Command::Prev => self.queue.prev(self.engine.position_ms()),
            Command::Seek(ms) => {
                if self.queue.status() != Status::Stopped {
                    let ms = self.duration_ms.map_or(ms, |d| ms.min(d));
                    self.engine_call(self.engine.seek(ms));
                    self.emit(Event::Position { position_ms: ms });
                }
                Effect::None
            }
            Command::SetVolume(v) => {
                let v = v.min(100);
                if v != self.volume {
                    self.volume = v;
                    self.engine.set_volume(v);
                    self.emit(Event::VolumeChanged(v));
                }
                Effect::None
            }
            Command::SetLoop(enabled) => {
                self.queue.set_loop(enabled);
                Effect::None
            }
            Command::Clear => self.queue.clear(),
            Command::Remove(i) => self.queue.remove(i)?,
            Command::RemoveMany(is) => self.queue.remove_many(&is)?,
            Command::RemoveSongs(ids) => self.queue.remove_songs(&ids)?,
            Command::Move { from, to } => self.queue.move_entry(from, to)?,
            Command::Shuffle => self.queue.shuffle(&mut *self.rng),
            Command::Jump(i) => self.queue.jump(i)?,
            Command::SetLibraryRoot(root) => {
                self.root = root;
                Effect::None
            }
            Command::Enqueue { source, position } => match source {
                Source::Songs(ids) => self.queue.enqueue(ids, position)?,
                Source::Tags(expr) => {
                    let ids = self
                        .library
                        .call(move |lib| lib.matching_ids(&expr))
                        .await?;
                    self.queue.enqueue_shuffled(ids, position, &mut *self.rng)?
                }
            },
        };
        self.apply(effect, true).await;
        Ok(())
    }

    async fn engine_event(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::Error(msg) => {
                self.track_errored = true;
                self.failures += 1;
                self.emit(Event::Error(msg));
            }
            EngineEvent::TrackEnded => {
                let status = self.queue.status();
                if status == Status::Stopped {
                    return; // stale: the user stopped meanwhile
                }
                if !self.track_errored {
                    self.failures = 0;
                }
                if self.too_many_failures() {
                    self.give_up();
                    return;
                }
                // A track that ends while paused advances but stays paused.
                let autoplay = status == Status::Playing;
                let effect = self.queue.next();
                self.apply(effect, autoplay).await;
                if !autoplay {
                    self.queue.pause();
                }
            }
        }
    }

    async fn apply(&mut self, effect: Effect, autoplay: bool) {
        match effect {
            Effect::None => {}
            Effect::Load => self.load_current(autoplay).await,
            Effect::Restart => {
                self.clock.restart(self.queue.current_song());
                self.engine_call(self.engine.seek(0));
                self.engine_call(self.engine.play());
                self.emit(Event::Position { position_ms: 0 });
            }
            Effect::Resume => self.engine_call(self.engine.play()),
            Effect::Pause => self.engine_call(self.engine.pause()),
            Effect::Stop => {
                self.engine_call(self.engine.stop());
                self.emit(Event::Position { position_ms: 0 });
            }
        }
        // `clear`/`next` while stopped can drop `current` with `Effect::None`.
        if self.queue.current().is_none() {
            self.duration_ms = None;
        }
    }

    /// Loads `current_song()`, skipping songs that fail (each one emits `Error`).
    async fn load_current(&mut self, autoplay: bool) {
        while let Some(id) = self.queue.current_song() {
            match self.load(id, autoplay).await {
                Ok(duration_ms) => {
                    self.clock.restart(Some(id));
                    self.duration_ms = duration_ms;
                    self.loads += 1;
                    self.track_errored = false;
                    self.drop_stale_track_end();
                    return;
                }
                Err(msg) => {
                    tracing::warn!(song = %id, "cannot play: {msg}");
                    self.emit(Event::Error(format!("cannot play song {id}: {msg}")));
                    self.failures += 1;
                    if self.too_many_failures() {
                        self.give_up();
                        return;
                    }
                    if self.queue.next() != Effect::Load {
                        break; // past the end with loop off
                    }
                }
            }
        }
        self.engine_call(self.engine.stop());
        self.duration_ms = None;
    }

    async fn load(&self, id: SongId, autoplay: bool) -> Result<Option<u64>, String> {
        let song = self
            .library
            .call(move |lib| lib.song(id))
            .await
            .map_err(|e| e.to_string())?;
        if song.missing {
            return Err(format!("{} is missing", song.rel_path));
        }
        let path = self.root.join(&song.rel_path);
        let engine = self.engine.clone();
        tokio::task::spawn_blocking(move || engine.load(&path, autoplay))
            .await
            .map_err(|e| e.to_string())?
            .map(|info| info.duration_ms)
            .map_err(|e| e.to_string())
    }

    /// The engine emits events before it handles the next command, so once `load` has
    /// returned, any `TrackEnded` still queued belongs to the previous track.
    fn drop_stale_track_end(&mut self) {
        while let Ok(ev) = self.engine_rx.try_recv() {
            if let EngineEvent::Error(msg) = ev {
                self.emit(Event::Error(msg));
            }
        }
    }

    fn too_many_failures(&self) -> bool {
        self.failures >= self.queue.songs().len().max(1)
    }

    fn give_up(&mut self) {
        self.emit(Event::Error(
            "no playable song in the queue, stopping".into(),
        ));
        self.queue.stop();
        self.engine_call(self.engine.stop());
        self.duration_ms = None;
        self.failures = 0;
    }

    fn engine_call(&self, result: yamp_audio::Result<()>) {
        if let Err(e) = result {
            tracing::error!("audio engine: {e}");
        }
    }

    fn before(&self) -> Before {
        Before {
            status: self.queue.status(),
            current: self.queue.current(),
            song: self.queue.current_song(),
            songs: self.queue.songs().to_vec(),
            loop_on: self.queue.loop_on(),
            loads: self.loads,
        }
    }

    fn emit_changes(&mut self, b: Before) {
        let q = &self.queue;
        if q.songs() != b.songs.as_slice() {
            self.emit(Event::QueueChanged {
                songs: q.songs().to_vec(),
                current: q.current(),
            });
        }
        let q = &self.queue;
        if q.current() != b.current || q.current_song() != b.song || self.loads != b.loads {
            self.emit(Event::TrackChanged {
                index: q.current(),
                song: q.current_song(),
                duration_ms: self.duration_ms,
            });
        }
        let status = self.queue.status();
        if status != b.status {
            self.emit(Event::StatusChanged(status));
            if status == Status::Playing {
                // First tick one period from now, not at once.
                self.ticker.reset_at(Instant::now() + POSITION_TICK);
            }
        }
        let loop_on = self.queue.loop_on();
        if loop_on != b.loop_on {
            self.emit(Event::LoopChanged(loop_on));
        }
        // Start or stop the play clock with the new state.
        self.count_play();
    }

    /// Brings the play clock up to now (with the current playing state) and emits
    /// `Played` when the loaded track just reached the threshold.
    fn count_play(&mut self) {
        let playing = self.queue.status() == Status::Playing;
        self.clock.advance(Instant::now(), playing);
        if let Some(song) = self.clock.take_count(self.duration_ms) {
            self.emit(Event::Played { song });
        }
    }

    fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast::error::TryRecvError;
    use tokio::time::timeout;
    use yamp_audio::testutil::write_wav;
    use yamp_library::Library;

    struct Fixture {
        _dir: tempfile::TempDir,
        player: PlayerHandle,
        library: LibraryHandle,
        events: broadcast::Receiver<Event>,
    }

    /// A library of WAVs (`name`, length in ms) plus files with garbage content.
    async fn fixture(wavs: &[(&str, u32)], broken: &[&str]) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        for (name, ms) in wavs {
            write_wav(&dir.path().join(name), 44_100, 1, 44_100 * ms / 1000);
        }
        for name in broken {
            std::fs::write(dir.path().join(name), b"not audio").unwrap();
        }
        let mut lib = Library::open_in_memory().unwrap();
        yamp_library::scan(&mut lib, dir.path()).unwrap();
        let library = LibraryHandle::spawn(lib).unwrap();
        let config = PlayerConfig {
            library_root: dir.path().to_path_buf(),
            volume: 50,
            output: OutputKind::Null(StreamSpec::new(48_000, 2)),
        };
        let player = spawn(config, library.clone()).unwrap();
        let events = player.subscribe();
        Fixture {
            _dir: dir,
            player,
            library,
            events,
        }
    }

    impl Fixture {
        async fn id(&self, rel: &'static str) -> SongId {
            self.library
                .call(move |lib| lib.song_by_path(rel))
                .await
                .unwrap()
                .unwrap()
                .id
        }

        /// Collects events until one matches `pred` (panics after `secs`).
        async fn until(&mut self, secs: u64, mut pred: impl FnMut(&Event) -> bool) -> Vec<Event> {
            let mut seen = Vec::new();
            let result = timeout(Duration::from_secs(secs), async {
                loop {
                    let ev = self.events.recv().await.unwrap();
                    let done = pred(&ev);
                    seen.push(ev);
                    if done {
                        return;
                    }
                }
            })
            .await;
            assert!(result.is_ok(), "timed out; events so far: {seen:?}");
            seen
        }

        fn drain(&mut self) -> Vec<Event> {
            let mut seen = Vec::new();
            loop {
                match self.events.try_recv() {
                    Ok(ev) => seen.push(ev),
                    Err(TryRecvError::Empty) => return seen,
                    Err(e) => panic!("{e}"),
                }
            }
        }
    }

    fn loaded_songs(events: &[Event]) -> Vec<SongId> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::TrackChanged { song: Some(s), .. } => Some(*s),
                _ => None,
            })
            .collect()
    }

    fn errors(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, Event::Error(_)))
            .count()
    }

    #[tokio::test]
    async fn play_runs_the_library_and_stops_at_the_end() {
        let mut f = fixture(&[("a.wav", 200), ("b.wav", 200), ("c.wav", 200)], &[]).await;
        f.player.send(Command::Play).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!(state.status, Status::Playing);
        assert_eq!(state.songs.len(), 3);
        assert_eq!(state.current, Some(0));
        assert_eq!(state.duration_ms, Some(200));

        let events = f
            .until(5, |e| *e == Event::StatusChanged(Status::Stopped))
            .await;
        let mut played = loaded_songs(&events);
        assert_eq!(
            events[0],
            Event::QueueChanged {
                songs: state.songs.clone(),
                current: Some(0)
            }
        );
        assert_eq!(played.first(), state.song.as_ref());
        played.sort();
        let mut all = state.songs.clone();
        all.sort();
        assert_eq!(played, all);
        assert_eq!(errors(&events), 0);

        let state = f.player.state().await.unwrap();
        assert_eq!((state.current, state.song), (None, None));
        assert_eq!(state.songs.len(), 3, "the queue is kept");
    }

    fn plays(events: &[Event]) -> Vec<SongId> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Played { song } => Some(*song),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn plays_count_once_per_load_after_half_the_song() {
        let mut f = fixture(&[("a.wav", 600), ("b.wav", 600)], &[]).await;
        let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
        f.player
            .send(Command::Enqueue {
                source: Source::Songs(vec![a, b]),
                position: EnqueuePosition::End,
            })
            .await
            .unwrap();
        let events = f
            .until(5, |e| *e == Event::StatusChanged(Status::Stopped))
            .await;
        assert_eq!(plays(&events), [a, b], "{events:?}");
        // `a` counted before `b` was loaded.
        let played_a = events.iter().position(|e| *e == Event::Played { song: a });
        let loaded_b = events
            .iter()
            .position(|e| matches!(e, Event::TrackChanged { song: Some(s), .. } if *s == b));
        assert!(played_a < loaded_b);

        // Skipped right away: no play.
        f.player.send(Command::Jump(0)).await.unwrap();
        f.player.send(Command::Next).await.unwrap();
        f.player.send(Command::Stop).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(plays(&f.drain()), Vec::<SongId>::new());
    }

    #[tokio::test]
    async fn loop_wraps_around() {
        let mut f = fixture(&[("a.wav", 150), ("b.wav", 150)], &[]).await;
        f.player.send(Command::SetLoop(Some(true))).await.unwrap();
        f.player.send(Command::Play).await.unwrap();
        let mut loads = 0;
        f.until(5, |e| {
            if matches!(e, Event::TrackChanged { song: Some(_), .. }) {
                loads += 1;
            }
            loads >= 4
        })
        .await;
        f.player.send(Command::Stop).await.unwrap();
        assert_eq!(f.player.state().await.unwrap().status, Status::Stopped);
    }

    #[tokio::test]
    async fn broken_songs_are_skipped_with_an_error() {
        let mut f = fixture(&[("ok.wav", 150)], &["bad.mp3"]).await;
        let (bad, ok) = (f.id("bad.mp3").await, f.id("ok.wav").await);
        let songs = Source::Songs(vec![bad, ok]);
        f.player
            .send(Command::Enqueue {
                source: songs,
                position: EnqueuePosition::End,
            })
            .await
            .unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!((state.current, state.song), (Some(1), Some(ok)));
        assert_eq!(state.status, Status::Playing);
        let events = f
            .until(5, |e| *e == Event::StatusChanged(Status::Stopped))
            .await;
        assert_eq!(errors(&events), 1, "{events:?}");
        assert_eq!(loaded_songs(&events), vec![ok]);
    }

    #[tokio::test]
    async fn a_queue_of_broken_songs_stops_instead_of_spinning() {
        let mut f = fixture(&[], &["x.mp3", "y.flac"]).await;
        f.player.send(Command::SetLoop(Some(true))).await.unwrap();
        f.player.send(Command::Play).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!(state.status, Status::Stopped);
        assert_eq!(state.songs.len(), 2);
        let events = f.drain();
        assert_eq!(errors(&events), 3, "two songs + give up: {events:?}");
    }

    #[tokio::test]
    async fn position_ticks_only_while_playing() {
        let mut f = fixture(&[("long.wav", 4_000)], &[]).await;
        f.player.send(Command::Play).await.unwrap();
        f.until(
            2,
            |e| matches!(e, Event::Position { position_ms } if *position_ms > 0),
        )
        .await;

        f.player.send(Command::Pause).await.unwrap();
        f.drain();
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        let idle = f.drain();
        assert!(idle.is_empty(), "events while paused: {idle:?}");

        f.player.send(Command::Toggle).await.unwrap();
        let events = f.until(2, |e| matches!(e, Event::Position { .. })).await;
        assert_eq!(events[0], Event::StatusChanged(Status::Playing));

        f.player.send(Command::Seek(3_500)).await.unwrap();
        let p = f.until(1, |e| matches!(e, Event::Position { .. })).await;
        assert_eq!(p.last(), Some(&Event::Position { position_ms: 3_500 }));
        f.until(3, |e| *e == Event::StatusChanged(Status::Stopped))
            .await;
    }

    #[tokio::test]
    async fn errors_leave_the_state_unchanged() {
        let f = fixture(&[], &[]).await;
        let err = f.player.send(Command::Play).await.unwrap_err();
        assert!(matches!(err, PlayerError::Queue(QueueError::EmptyLibrary)));

        let f = fixture(&[("a.wav", 100)], &[]).await;
        let expr = TagExpr::parse("rock").unwrap();
        let err = f.player.send(Command::PlayTags(expr)).await.unwrap_err();
        assert!(matches!(err, PlayerError::Queue(QueueError::NoMatch)));
        let state = f.player.state().await.unwrap();
        assert!(state.songs.is_empty());
        assert_eq!(state.status, Status::Stopped);
    }

    #[tokio::test]
    async fn tags_volume_and_loop() {
        let mut f = fixture(&[("a.wav", 2_000), ("b.wav", 2_000)], &[]).await;
        let a = f.id("a.wav").await;
        f.library
            .call(move |lib| lib.set_tags(a, &["rock"]))
            .await
            .unwrap();
        f.player
            .send(Command::PlayTags(TagExpr::parse("rock").unwrap()))
            .await
            .unwrap();
        f.player.send(Command::SetVolume(150)).await.unwrap();
        f.player.send(Command::SetLoop(None)).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!(state.songs, vec![a]);
        assert_eq!(state.song, Some(a));
        assert_eq!((state.volume, state.loop_on), (100, true));

        f.player.send(Command::Clear).await.unwrap();
        let events = f.drain();
        assert!(events.contains(&Event::VolumeChanged(100)));
        assert!(events.contains(&Event::LoopChanged(true)));
        assert!(events.contains(&Event::StatusChanged(Status::Stopped)));
        assert!(events.contains(&Event::QueueChanged {
            songs: vec![],
            current: None
        }));
        let state = f.player.state().await.unwrap();
        assert_eq!((state.song, state.duration_ms), (None, None));
    }
    #[tokio::test]
    async fn clear_while_stopped_drops_the_duration() {
        let mut f = fixture(&[("a.wav", 2_000)], &[]).await;
        f.player.send(Command::Play).await.unwrap();
        f.player.send(Command::Stop).await.unwrap();
        assert!(f.player.state().await.unwrap().duration_ms.is_some());
        f.drain();
        f.player.send(Command::Clear).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!((state.song, state.duration_ms), (None, None));
        assert!(f.drain().contains(&Event::TrackChanged {
            index: None,
            song: None,
            duration_ms: None
        }));
    }

    #[tokio::test]
    async fn remove_move_and_jump() {
        let mut f = fixture(&[("a.wav", 5_000), ("b.wav", 5_000), ("c.wav", 5_000)], &[]).await;
        let (a, b, c) = (
            f.id("a.wav").await,
            f.id("b.wav").await,
            f.id("c.wav").await,
        );
        f.player
            .send(Command::Enqueue {
                source: Source::Songs(vec![a, b, c]),
                position: EnqueuePosition::End,
            })
            .await
            .unwrap();
        f.drain();

        f.player.send(Command::Jump(2)).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!((state.current, state.song), (Some(2), Some(c)));
        assert_eq!(loaded_songs(&f.drain()), vec![c]);

        // Moving the playing song doesn't reload it.
        f.player
            .send(Command::Move { from: 2, to: 0 })
            .await
            .unwrap();
        let events = f.drain();
        assert!(loaded_songs(&events).iter().all(|&s| s == c));
        assert!(events.contains(&Event::QueueChanged {
            songs: vec![c, a, b],
            current: Some(0)
        }));

        // Removing it plays its replacement.
        f.player.send(Command::Remove(0)).await.unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!((state.songs.clone(), state.song), (vec![a, b], Some(a)));
        assert_eq!(state.status, Status::Playing);

        // Several at once: one queue change.
        f.drain();
        f.player
            .send(Command::RemoveMany(vec![1, 0]))
            .await
            .unwrap();
        let state = f.player.state().await.unwrap();
        assert_eq!((state.songs.len(), state.status), (0, Status::Stopped));
        let changes = f
            .drain()
            .into_iter()
            .filter(|e| matches!(e, Event::QueueChanged { .. }))
            .count();
        assert_eq!(changes, 1);

        let err = f.player.send(Command::Jump(5)).await.unwrap_err();
        assert!(matches!(
            err,
            PlayerError::Queue(QueueError::OutOfRange { .. })
        ));
    }
}
