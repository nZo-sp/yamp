//! OS media session bridge (spec 028): player events → [`Snapshot`]s for the OS backend,
//! OS transport commands → player commands. Failures never affect playback.

use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot};
use yamp_library::{LibraryHandle, SongId};
use yamp_media::{Backend, CommandHandler, PlaybackState, Snapshot, Track};
use yamp_player::{Command, Event, PlayerHandle, Status};

/// How long [`MediaSession::shutdown`] waits for the bridge to clear the OS session.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

/// The running bridge. Dropping it without [`MediaSession::shutdown`] ends the bridge
/// without clearing the OS session.
pub struct MediaSession {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

/// Registers the OS session and starts the bridge. `None` (logged) when the OS session is
/// unavailable; the daemon runs on without it.
pub fn start(player: PlayerHandle, library: LibraryHandle) -> Option<MediaSession> {
    start_with(player, library, yamp_media::connect)
}

/// [`start`] with a custom backend factory (tests use the fake).
pub fn start_with(
    player: PlayerHandle,
    library: LibraryHandle,
    connect: impl FnOnce(CommandHandler) -> Result<Box<dyn Backend>, yamp_media::Error>,
) -> Option<MediaSession> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    // Runs on a backend thread: only queue the command.
    let handler: CommandHandler = Box::new(move |c| {
        let _ = cmd_tx.send(c);
    });
    let backend = match connect(handler) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("no OS media session: {e}");
            return None;
        }
    };
    // Subscribe before the first state read so no event is missed in between.
    let events = player.subscribe();
    let (stop, stopped) = oneshot::channel();
    let bridge = Bridge {
        backend,
        library,
        current: Snapshot::empty(),
        published: None,
        failing: false,
    };
    tokio::spawn(forward_commands(player.clone(), cmd_rx));
    let task = tokio::spawn(bridge.run(player, events, stopped));
    Some(MediaSession { stop, task })
}

impl MediaSession {
    /// Clears and unregisters the OS session (bounded wait).
    pub async fn shutdown(self) {
        let _ = self.stop.send(());
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, self.task)
            .await
            .is_err()
        {
            tracing::warn!("media session did not shut down in time");
        }
    }
}

/// Sends OS commands to the player one at a time, in order. Ends when the backend (and
/// with it the handler) is dropped.
async fn forward_commands(
    player: PlayerHandle,
    mut commands: mpsc::UnboundedReceiver<yamp_media::Command>,
) {
    while let Some(c) = commands.recv().await {
        tracing::debug!(?c, "media command");
        if let Err(e) = player.send(player_command(c)).await {
            tracing::warn!(?c, "media command: {e}");
        }
    }
}

/// The player command for an OS command (M3).
pub fn player_command(c: yamp_media::Command) -> Command {
    match c {
        yamp_media::Command::Toggle => Command::Toggle,
        yamp_media::Command::Next => Command::Next,
        yamp_media::Command::Previous => Command::Prev,
        yamp_media::Command::Stop => Command::Stop,
    }
}

struct Bridge {
    backend: Box<dyn Backend>,
    library: LibraryHandle,
    /// The session as the player events describe it.
    current: Snapshot,
    /// The last normalized snapshot handed to the backend successfully.
    published: Option<Snapshot>,
    /// The last publish failed (warn once until it works again).
    failing: bool,
}

impl Bridge {
    async fn run(
        mut self,
        player: PlayerHandle,
        mut events: broadcast::Receiver<Event>,
        mut stopped: oneshot::Receiver<()>,
    ) {
        self.resync(&player).await;
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                ev = events.recv() => match ev {
                    Ok(ev) => self.apply(ev).await,
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!("media session lagged {n} player events; resyncing");
                        self.resync(&player).await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        if let Err(e) = self.backend.shutdown() {
            tracing::warn!("media session shutdown: {e}");
        }
    }

    /// Rebuilds the session from the full player state.
    async fn resync(&mut self, player: &PlayerHandle) {
        let state = match player.state().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("media session: player state: {e}");
                return;
            }
        };
        self.current = Snapshot {
            track: track(&self.library, state.song, state.duration_ms).await,
            state: playback_state(state.status),
            position_ms: state.position_ms,
        };
        self.publish();
    }

    async fn apply(&mut self, ev: Event) {
        match ev {
            Event::TrackChanged {
                song, duration_ms, ..
            } => {
                self.current.track = track(&self.library, song, duration_ms).await;
                self.current.position_ms = 0;
            }
            Event::StatusChanged(s) => self.current.state = playback_state(s),
            Event::Position { position_ms } => self.current.position_ms = position_ms,
            Event::QueueChanged { current: None, .. } => {
                self.current.track = None;
                self.current.position_ms = 0;
            }
            _ => return,
        }
        self.publish();
    }

    /// Hands the current snapshot to the backend if it changed. Errors are logged only.
    fn publish(&mut self) {
        let snap = self.current.normalized();
        if self.published.as_ref() == Some(&snap) {
            return;
        }
        match self.backend.publish(&snap) {
            Ok(()) => {
                if self.failing {
                    tracing::info!("media session updates work again");
                    self.failing = false;
                }
                self.published = Some(snap);
            }
            Err(e) => {
                if !self.failing {
                    tracing::warn!("media session update failed: {e}");
                    self.failing = true;
                }
            }
        }
    }
}

/// The track for `song`, with its metadata from the library. A lookup failure keeps
/// the track (playback goes on) with a placeholder title.
async fn track(
    library: &LibraryHandle,
    song: Option<SongId>,
    duration_ms: Option<u64>,
) -> Option<Track> {
    let id = song?;
    match library.call(move |lib| lib.song(id)).await {
        Ok(s) => Some(Track {
            id: id.0,
            title: s.title,
            artist: s.artist,
            album: s.album,
            duration_ms: duration_ms.or(s.duration_ms),
        }),
        Err(e) => {
            tracing::warn!("media session: song {id}: {e}");
            Some(Track {
                id: id.0,
                title: format!("Song {id}"),
                artist: None,
                album: None,
                duration_ms,
            })
        }
    }
}

fn playback_state(s: Status) -> PlaybackState {
    match s {
        Status::Playing => PlaybackState::Playing,
        Status::Paused => PlaybackState::Paused,
        Status::Stopped => PlaybackState::Stopped,
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
