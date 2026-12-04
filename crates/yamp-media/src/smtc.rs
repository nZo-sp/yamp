//! Windows backend: System Media Transport Controls (media keys, the media flyout).
//!
//! The SMTC instance comes from a `MediaPlayer` whose own command manager is disabled: that
//! needs no window handle, message pump or `unsafe`. Everything lives on a `yamp-smtc`
//! thread; [`SmtcBackend`] only queues messages, so `publish` and `shutdown` never block.
//! Button presses arrive on a WinRT thread-pool thread and go straight to the handler.

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::Playback::MediaPlayer;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::core::{HSTRING, Ref};

use crate::shared::{Button, is_seek};
use crate::{Backend, CommandHandler, Error, PlaybackState, Snapshot, Track};

/// How long [`connect`] waits for the session to be set up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// The timeline is re-sent at least this often while nothing else changes; Windows
/// extrapolates the position in between.
const TIMELINE_INTERVAL: Duration = Duration::from_secs(5);

enum Msg {
    Publish(Snapshot),
    Shutdown,
}

/// The SMTC session; a handle to the `yamp-smtc` thread.
pub struct SmtcBackend {
    tx: mpsc::Sender<Msg>,
}

/// Sets up the SMTC session. Waits (bounded) so a platform failure is reported as
/// [`Error::Unavailable`].
pub fn connect(handler: CommandHandler) -> Result<SmtcBackend, Error> {
    let (tx, rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("yamp-smtc".into())
        .spawn(move || serve(handler, rx, ready_tx))
        .map_err(|e| Error::Unavailable(format!("starting the SMTC thread: {e}")))?;
    match ready_rx.recv_timeout(CONNECT_TIMEOUT) {
        Ok(Ok(())) => Ok(SmtcBackend { tx }),
        Ok(Err(e)) => Err(e),
        // Dropping `tx` ends the thread if setup finishes later.
        Err(_) => Err(Error::Unavailable("SMTC setup timed out".into())),
    }
}

impl Backend for SmtcBackend {
    fn publish(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        self.tx
            .send(Msg::Publish(snapshot.clone()))
            .map_err(|_| Error::Backend("the SMTC thread has stopped".into()))
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        // After the first call the thread is gone: later sends fail and are ignored.
        let _ = self.tx.send(Msg::Shutdown);
        Ok(())
    }
}

/// The `yamp-smtc` thread: sets up, reports readiness, applies snapshots until shutdown or
/// until the backend is dropped, then closes the session.
fn serve(
    handler: CommandHandler,
    rx: mpsc::Receiver<Msg>,
    ready: mpsc::SyncSender<Result<(), Error>>,
) {
    let mut session = match Session::new(handler) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(Error::Unavailable(format!("SMTC: {e}"))));
            return;
        }
    };
    if ready.send(Ok(())).is_ok() {
        while let Ok(mut msg) = rx.recv() {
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
            session.apply(&snapshot);
        }
    }
    if let Err(e) = session.close() {
        tracing::warn!("closing the SMTC session: {e}");
    }
}

struct Session {
    /// Owns the SMTC instance; kept alive with it.
    _player: MediaPlayer,
    smtc: SystemMediaTransportControls,
    button_token: i64,
    /// The last snapshot fully applied, and when.
    shown: Option<(Snapshot, Instant)>,
    timeline_at: Option<Instant>,
}

impl Session {
    fn new(handler: CommandHandler) -> windows::core::Result<Self> {
        let player = MediaPlayer::new()?;
        player.CommandManager()?.SetIsEnabled(false)?;
        let smtc = player.SystemMediaTransportControls()?;
        smtc.SetIsPlayEnabled(true)?;
        smtc.SetIsPauseEnabled(true)?;
        smtc.SetIsStopEnabled(true)?;
        smtc.SetIsNextEnabled(true)?;
        smtc.SetIsPreviousEnabled(true)?;
        smtc.SetPlaybackStatus(MediaPlaybackStatus::Stopped)?;
        smtc.SetIsEnabled(true)?;
        let handler = Arc::new(handler);
        let button_token = smtc.ButtonPressed(&TypedEventHandler::new(
            move |sender: Ref<SystemMediaTransportControls>,
                  args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                let Some(button) = button(args.ok()?.Button()?) else {
                    return Ok(());
                };
                let playing = sender.ok()?.PlaybackStatus()? == MediaPlaybackStatus::Playing;
                if let Some(c) = button.command(playing) {
                    handler(c);
                }
                Ok(())
            },
        ))?;
        Ok(Self {
            _player: player,
            smtc,
            button_token,
            shown: None,
            timeline_at: None,
        })
    }

    /// Shows `snapshot`: display properties when the track changed, status when it
    /// changed, the timeline on those changes, on a seek, or every [`TIMELINE_INTERVAL`].
    /// A failure is logged and the next publish re-applies everything.
    fn apply(&mut self, snapshot: &Snapshot) {
        let next = snapshot.normalized();
        let now = Instant::now();
        match self.try_apply(&next, now) {
            Ok(()) => self.shown = Some((next, now)),
            Err(e) => {
                if self.shown.is_some() {
                    tracing::warn!("SMTC update failed: {e}");
                }
                self.shown = None;
                self.timeline_at = None;
            }
        }
    }

    fn try_apply(&mut self, next: &Snapshot, now: Instant) -> windows::core::Result<()> {
        let prev = self.shown.as_ref();
        let track_changed = prev.map(|(s, _)| &s.track) != Some(&next.track);
        let state_changed = prev.map(|(s, _)| s.state) != Some(next.state);
        let seek = prev.is_some_and(|(p, at)| is_seek(p, now.duration_since(*at), next));
        let due = self
            .timeline_at
            .is_none_or(|t| now.duration_since(t) >= TIMELINE_INTERVAL);
        if track_changed {
            self.show_track(next.track.as_ref())?;
        }
        if state_changed {
            self.smtc.SetPlaybackStatus(playback_status(next.state))?;
        }
        if track_changed || state_changed || seek || due {
            self.smtc.UpdateTimelineProperties(&timeline(next)?)?;
            self.timeline_at = Some(now);
        }
        Ok(())
    }

    /// Title, artist and album when present; no track → cleared display. No artwork.
    fn show_track(&self, track: Option<&Track>) -> windows::core::Result<()> {
        let display = self.smtc.DisplayUpdater()?;
        display.ClearAll()?;
        if let Some(t) = track {
            display.SetType(MediaPlaybackType::Music)?;
            let music = display.MusicProperties()?;
            music.SetTitle(&HSTRING::from(t.title.as_str()))?;
            if let Some(artist) = &t.artist {
                music.SetArtist(&HSTRING::from(artist.as_str()))?;
            }
            if let Some(album) = &t.album {
                music.SetAlbumTitle(&HSTRING::from(album.as_str()))?;
            }
        }
        display.Update()
    }

    /// Clears the display and closes the session (the flyout drops it).
    fn close(&mut self) -> windows::core::Result<()> {
        self.smtc.RemoveButtonPressed(self.button_token)?;
        let display = self.smtc.DisplayUpdater()?;
        display.ClearAll()?;
        display.Update()?;
        self.smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
        self.smtc.SetIsEnabled(false)
    }
}

/// The yamp button for an SMTC button; others (record, rewind, channel…) are ignored.
fn button(b: SystemMediaTransportControlsButton) -> Option<Button> {
    match b {
        SystemMediaTransportControlsButton::Play => Some(Button::Play),
        SystemMediaTransportControlsButton::Pause => Some(Button::Pause),
        SystemMediaTransportControlsButton::Next => Some(Button::Next),
        SystemMediaTransportControlsButton::Previous => Some(Button::Previous),
        SystemMediaTransportControlsButton::Stop => Some(Button::Stop),
        _ => None,
    }
}

/// The empty session stays `Stopped` (not `Closed`) so media keys still reach yamp.
fn playback_status(state: PlaybackState) -> MediaPlaybackStatus {
    match state {
        PlaybackState::Stopped => MediaPlaybackStatus::Stopped,
        PlaybackState::Playing => MediaPlaybackStatus::Playing,
        PlaybackState::Paused => MediaPlaybackStatus::Paused,
    }
}

/// `TimeSpan` counts 100 ns ticks.
fn span(ms: u64) -> TimeSpan {
    TimeSpan {
        Duration: i64::try_from(ms.saturating_mul(10_000)).unwrap_or(i64::MAX),
    }
}

/// 0..duration (0 when unknown) at the snapshot's position. Seeking isn't offered, so the
/// seek range is empty.
fn timeline(
    snapshot: &Snapshot,
) -> windows::core::Result<SystemMediaTransportControlsTimelineProperties> {
    let end = snapshot
        .track
        .as_ref()
        .and_then(|t| t.duration_ms)
        .unwrap_or(0);
    let t = SystemMediaTransportControlsTimelineProperties::new()?;
    t.SetStartTime(span(0))?;
    t.SetEndTime(span(end))?;
    t.SetMinSeekTime(span(0))?;
    t.SetMaxSeekTime(span(0))?;
    t.SetPosition(span(snapshot.position_ms))?;
    Ok(t)
}
