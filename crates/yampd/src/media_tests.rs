use std::time::Duration;

use yamp_media::fake::{self, FakeControl};

use super::*;
use crate::testutil::{TestDaemon, daemon};

struct Fixture {
    _daemon: TestDaemon,
    player: PlayerHandle,
    control: FakeControl,
    session: MediaSession,
}

async fn fixture(songs: &[&str]) -> Fixture {
    let daemon = daemon(songs).await;
    let player = daemon.d.player().clone();
    let mut control = None;
    let session = start_with(player.clone(), daemon.d.library().clone(), |handler| {
        let (backend, c) = fake::connect(handler);
        control = Some(c);
        Ok(Box::new(backend))
    })
    .expect("fake backend connects");
    Fixture {
        _daemon: daemon,
        player,
        control: control.unwrap(),
        session,
    }
}

impl Fixture {
    /// Waits (≤ 5 s) until the last published snapshot satisfies `f`.
    async fn until(&self, what: &str, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(s) = self.control.last().filter(|s| f(s)) {
                return s;
            }
            if tokio::time::Instant::now() > deadline {
                panic!(
                    "timed out waiting for {what}; published: {:#?}",
                    self.control.published()
                );
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn send(&self, c: Command) {
        self.player.send(c).await.unwrap();
    }

    async fn playing(&self) -> Snapshot {
        self.until("playing", |s| {
            s.state == PlaybackState::Playing && s.track.is_some()
        })
        .await
    }
}

#[tokio::test]
async fn starts_with_the_empty_session() {
    let f = fixture(&["a.wav"]).await;
    let s = f.until("first snapshot", |_| true).await;
    assert_eq!(s, Snapshot::empty());
}

#[tokio::test]
async fn publishes_track_state_and_position() {
    let f = fixture(&["a.wav", "b.wav"]).await;
    f.send(Command::Play).await;
    let s = f.playing().await;
    let state = f.player.state().await.unwrap();
    let track = s.track.unwrap();
    assert_eq!(Some(SongId(track.id)), state.song);
    assert!(track.title == "a" || track.title == "b", "{}", track.title);
    assert_eq!(track.album, None);
    assert!(track.duration_ms.is_some());

    // Position ticks while playing.
    f.until("position", |s| s.position_ms > 0).await;

    f.send(Command::Pause).await;
    f.until("paused", |s| s.state == PlaybackState::Paused)
        .await;

    f.send(Command::Stop).await;
    let s = f
        .until("stopped", |s| s.state == PlaybackState::Stopped)
        .await;
    assert_eq!(s.position_ms, 0);
    assert!(s.track.is_some(), "stop keeps the current song");
}

#[tokio::test]
async fn clearing_the_queue_empties_the_session() {
    let f = fixture(&["a.wav"]).await;
    f.send(Command::Play).await;
    f.playing().await;
    f.send(Command::Clear).await;
    f.until("empty", |s| *s == Snapshot::empty()).await;
}

#[tokio::test]
async fn track_change_publishes_the_new_track() {
    let f = fixture(&["a.wav", "b.wav"]).await;
    f.send(Command::Play).await;
    let first = f.playing().await.track.unwrap().id;
    f.send(Command::Next).await;
    let s = f
        .until("next track", |s| {
            s.track.as_ref().is_some_and(|t| t.id != first)
        })
        .await;
    assert!(
        s.position_ms < 2_000,
        "position restarts: {}",
        s.position_ms
    );
}

#[tokio::test]
async fn os_commands_drive_the_player() {
    let f = fixture(&["a.wav", "b.wav"]).await;
    f.send(Command::Play).await;
    let first = f.playing().await.track.unwrap().id;

    f.control.press(yamp_media::Command::Toggle);
    f.until("paused", |s| s.state == PlaybackState::Paused)
        .await;
    f.control.press(yamp_media::Command::Toggle);
    f.playing().await;

    f.control.press(yamp_media::Command::Next);
    let second = f
        .until("next", |s| s.track.as_ref().is_some_and(|t| t.id != first))
        .await
        .track
        .unwrap()
        .id;
    f.control.press(yamp_media::Command::Previous);
    f.until("previous", |s| {
        s.track.as_ref().is_some_and(|t| t.id != second)
    })
    .await;

    f.control.press(yamp_media::Command::Stop);
    f.until("stopped", |s| s.state == PlaybackState::Stopped)
        .await;
}

#[tokio::test]
async fn commands_without_a_track_are_noops() {
    let f = fixture(&["a.wav"]).await;
    f.until("first snapshot", |_| true).await;
    for c in [
        yamp_media::Command::Next,
        yamp_media::Command::Previous,
        yamp_media::Command::Stop,
        // With nothing loaded, toggle plays the library (player semantics).
        yamp_media::Command::Toggle,
    ] {
        f.control.press(c);
    }
    f.playing().await;
    let published = f.control.published();
    let first_track = published.iter().position(|s| s.track.is_some()).unwrap();
    assert!(
        published[..first_track]
            .iter()
            .all(|s| *s == Snapshot::empty()),
        "{published:#?}"
    );
}

#[tokio::test]
async fn publish_failures_are_not_fatal() {
    let f = fixture(&["a.wav"]).await;
    f.until("first snapshot", |_| true).await;
    f.control.fail_publish(true);
    f.send(Command::Play).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        f.control.published().len(),
        1,
        "nothing recorded while failing"
    );
    f.control.fail_publish(false);
    // The next event (position tick) publishes the whole current state.
    f.playing().await;
    assert_eq!(
        f.player.state().await.unwrap().status,
        Status::Playing,
        "playback unaffected"
    );
}

#[tokio::test]
async fn shutdown_clears_the_session() {
    let f = fixture(&["a.wav"]).await;
    f.until("first snapshot", |_| true).await;
    let control = f.control.clone();
    f.session.shutdown().await;
    assert!(control.is_shut_down());
}

#[tokio::test]
async fn unavailable_backend_is_skipped() {
    let d = daemon(&["a.wav"]).await;
    let session = start_with(d.d.player().clone(), d.d.library().clone(), |_| {
        Err(yamp_media::Error::Unavailable("test".into()))
    });
    assert!(session.is_none());
    // Playback is unaffected.
    d.d.player().send(Command::Play).await.unwrap();
}

#[test]
fn command_mapping() {
    use yamp_media::Command as Os;
    let map = |c| format!("{:?}", player_command(c));
    assert_eq!(map(Os::Toggle), "Toggle");
    assert_eq!(map(Os::Next), "Next");
    assert_eq!(map(Os::Previous), "Prev");
    assert_eq!(map(Os::Stop), "Stop");
}
