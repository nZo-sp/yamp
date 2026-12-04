//! Linux backend: MPRIS (`org.mpris.MediaPlayer2.yamp`) on the session D-Bus.
//!
//! `mpris_server::Player` is `!Send`, so it lives on its own thread (`yamp-mpris`) with a
//! current-thread tokio runtime. [`MprisBackend`] only queues messages for that thread:
//! `publish` and `shutdown` never block. The thread coalesces queued snapshots and applies
//! the latest one.

use std::sync::{Arc, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use mpris_server::zbus;
use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId};
use tokio::sync::mpsc;

use crate::{Backend, Command, CommandHandler, Error, PlaybackState, Snapshot, Track};

/// Bus name: `org.mpris.MediaPlayer2.<suffix>`.
const BUS_NAME_SUFFIX: &str = "yamp";
/// How long [`connect`] waits for the bus name registration.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// A position further than this from the extrapolated one is reported as a seek
/// (`Seeked` signal), so MPRIS clients resync their position.
const SEEK_TOLERANCE_MS: u64 = 1_500;

enum Msg {
    Publish(Snapshot),
    Shutdown,
}

/// The registered MPRIS session; a handle to the `yamp-mpris` thread.
pub struct MprisBackend {
    tx: mpsc::UnboundedSender<Msg>,
}

/// Registers `org.mpris.MediaPlayer2.yamp`. Waits (bounded) for the registration so a
/// missing session bus or a taken name is reported as [`Error::Unavailable`].
pub fn connect(handler: CommandHandler) -> Result<MprisBackend, Error> {
    connect_named(BUS_NAME_SUFFIX, handler)
}

pub(crate) fn connect_named(suffix: &str, handler: CommandHandler) -> Result<MprisBackend, Error> {
    let (tx, rx) = mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = std_mpsc::sync_channel(1);
    let suffix = suffix.to_owned();
    thread::Builder::new()
        .name("yamp-mpris".into())
        .spawn(move || serve(&suffix, handler, rx, ready_tx))
        .map_err(|e| Error::Unavailable(format!("starting the MPRIS thread: {e}")))?;
    match ready_rx.recv_timeout(CONNECT_TIMEOUT) {
        Ok(Ok(())) => Ok(MprisBackend { tx }),
        Ok(Err(e)) => Err(e),
        // Dropping `tx` ends the thread if it registers later.
        Err(_) => Err(Error::Unavailable("MPRIS registration timed out".into())),
    }
}

impl Backend for MprisBackend {
    fn publish(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        self.tx
            .send(Msg::Publish(snapshot.clone()))
            .map_err(|_| Error::Backend("the MPRIS thread has stopped".into()))
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        // After the first call the thread is gone: later sends fail and are ignored.
        let _ = self.tx.send(Msg::Shutdown);
        Ok(())
    }
}

/// The `yamp-mpris` thread: registers, reports readiness, then applies snapshots until
/// shutdown or until the backend is dropped. Clears the session before returning; the bus
/// name is released when the connection drops.
fn serve(
    suffix: &str,
    handler: CommandHandler,
    mut rx: mpsc::UnboundedReceiver<Msg>,
    ready: std_mpsc::SyncSender<Result<(), Error>>,
) {
    let rt = match tokio::runtime::Builder::new_current_thread().build() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(Error::Unavailable(format!("MPRIS runtime: {e}"))));
            return;
        }
    };
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async move {
        let player = match build(suffix, handler).await {
            Ok(p) => p,
            Err(e) => {
                let _ = ready.send(Err(Error::Unavailable(format!("MPRIS: {e}"))));
                return;
            }
        };
        if ready.send(Ok(())).is_err() {
            return; // `connect` timed out and gave up.
        }
        tokio::task::spawn_local(player.run());

        let mut shown = None;
        while let Some(mut msg) = rx.recv().await {
            // Coalesce: only the latest queued snapshot matters; shutdown wins.
            let snapshot = loop {
                let Msg::Publish(snapshot) = msg else {
                    break None;
                };
                match rx.try_recv() {
                    Ok(next) => msg = next,
                    Err(_) => break Some(snapshot),
                }
            };
            let Some(snapshot) = snapshot else { break };
            apply(&player, &mut shown, &snapshot).await;
        }
        apply(&player, &mut shown, &Snapshot::empty()).await;
    });
}

async fn build(suffix: &str, handler: CommandHandler) -> zbus::Result<Player> {
    let player = Player::builder(suffix)
        .identity("yamp")
        .can_play(true)
        .can_pause(true)
        .can_go_next(true)
        .can_go_previous(true)
        .can_seek(false)
        .can_control(true)
        .build()
        .await?;
    let handler = Arc::new(handler);
    let on = |method: Method| {
        let handler = handler.clone();
        move |p: &Player| {
            if let Some(c) = command_for(method, p.playback_status()) {
                handler(c);
            }
        }
    };
    player.connect_play_pause(on(Method::PlayPause));
    player.connect_play(on(Method::Play));
    player.connect_pause(on(Method::Pause));
    player.connect_next(on(Method::Next));
    player.connect_previous(on(Method::Previous));
    player.connect_stop(on(Method::Stop));
    Ok(player)
}

/// The MPRIS transport methods yamp supports.
#[derive(Debug, Clone, Copy)]
enum Method {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

/// The command for an MPRIS method call, given the shown status. `Play` and `Pause` map to
/// the player's toggle only when they change something.
fn command_for(method: Method, status: PlaybackStatus) -> Option<Command> {
    let playing = status == PlaybackStatus::Playing;
    match method {
        Method::PlayPause => Some(Command::Toggle),
        Method::Play => (!playing).then_some(Command::Toggle),
        Method::Pause => playing.then_some(Command::Toggle),
        Method::Next => Some(Command::Next),
        Method::Previous => Some(Command::Previous),
        Method::Stop => Some(Command::Stop),
    }
}

/// Shows `snapshot`: metadata when the track changed, status when it changed, the position
/// always (MPRIS clients poll it), and `Seeked` on a jump. `shown` is the last snapshot
/// fully applied; a failure resets it so the next publish re-applies everything.
async fn apply(player: &Player, shown: &mut Option<(Snapshot, Instant)>, snapshot: &Snapshot) {
    let next = snapshot.normalized();
    let now = Instant::now();
    let result: zbus::Result<()> = async {
        let prev = shown.as_ref();
        if prev.map(|(s, _)| &s.track) != Some(&next.track) {
            player.set_metadata(metadata(next.track.as_ref())).await?;
        }
        let status = playback_status(next.state);
        if player.playback_status() != status {
            player.set_playback_status(status).await?;
        }
        let position = time(next.position_ms);
        player.set_position(position);
        if let Some((prev, at)) = prev
            && is_seek(prev, now.duration_since(*at), &next)
        {
            player.seeked(position).await?;
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => *shown = Some((next, now)),
        Err(e) => {
            if shown.is_some() {
                tracing::warn!("MPRIS update failed: {e}");
            }
            *shown = None;
        }
    }
}

fn playback_status(state: PlaybackState) -> PlaybackStatus {
    match state {
        PlaybackState::Stopped => PlaybackStatus::Stopped,
        PlaybackState::Playing => PlaybackStatus::Playing,
        PlaybackState::Paused => PlaybackStatus::Paused,
    }
}

fn time(ms: u64) -> Time {
    Time::from_millis(i64::try_from(ms).unwrap_or(i64::MAX))
}

/// `mpris:trackid` for a song: stable per song id.
fn track_id(id: i64) -> TrackId {
    let path = if id < 0 {
        format!("/org/yamp/track/m{}", id.unsigned_abs())
    } else {
        format!("/org/yamp/track/{id}")
    };
    TrackId::try_from(path).unwrap_or(TrackId::NO_TRACK)
}

/// MPRIS metadata for the track; no track → only the `NoTrack` id. Album and length are
/// omitted when unknown; no artwork.
fn metadata(track: Option<&Track>) -> Metadata {
    let mut m = Metadata::new();
    let Some(t) = track else {
        m.set_trackid(Some(TrackId::NO_TRACK));
        return m;
    };
    m.set_trackid(Some(track_id(t.id)));
    m.set_title(Some(t.title.clone()));
    m.set_artist(t.artist.clone().map(|a| [a]));
    m.set_album(t.album.clone());
    m.set_length(t.duration_ms.map(time));
    m
}

/// True when `next` jumped away from where `prev` would be after `elapsed` (seek, restart
/// of the same track). Track changes and stops are not seeks.
fn is_seek(prev: &Snapshot, elapsed: Duration, next: &Snapshot) -> bool {
    if prev.track.is_none() || prev.track != next.track || next.state == PlaybackState::Stopped {
        return false;
    }
    let advanced = match prev.state {
        PlaybackState::Playing => u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        _ => 0,
    };
    let mut expected = prev.position_ms.saturating_add(advanced);
    if let Some(d) = next.track.as_ref().and_then(|t| t.duration_ms) {
        expected = expected.min(d);
    }
    next.position_ms.abs_diff(expected) > SEEK_TOLERANCE_MS
}

#[cfg(test)]
#[path = "mpris_tests.rs"]
mod tests;
