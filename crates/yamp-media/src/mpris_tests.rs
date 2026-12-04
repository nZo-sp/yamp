use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use mpris_server::zbus::fdo::PropertiesProxy;
use mpris_server::zbus::names::InterfaceName;
use mpris_server::zbus::{self, Connection, OwnedVariant};

use super::*;

fn track(id: i64) -> Track {
    Track {
        id,
        title: "Song".into(),
        artist: Some("Artist".into()),
        album: None,
        duration_ms: Some(60_000),
    }
}

fn snap(state: PlaybackState, position_ms: u64) -> Snapshot {
    Snapshot {
        track: Some(track(7)),
        state,
        position_ms,
    }
}

#[test]
fn play_and_pause_only_toggle_when_they_change_something() {
    use PlaybackStatus::*;
    assert_eq!(command_for(Method::Play, Paused), Some(Command::Toggle));
    assert_eq!(command_for(Method::Play, Stopped), Some(Command::Toggle));
    assert_eq!(command_for(Method::Play, Playing), None);
    assert_eq!(command_for(Method::Pause, Playing), Some(Command::Toggle));
    assert_eq!(command_for(Method::Pause, Paused), None);
    assert_eq!(
        command_for(Method::PlayPause, Playing),
        Some(Command::Toggle)
    );
    assert_eq!(
        command_for(Method::PlayPause, Stopped),
        Some(Command::Toggle)
    );
    assert_eq!(command_for(Method::Next, Stopped), Some(Command::Next));
    assert_eq!(
        command_for(Method::Previous, Paused),
        Some(Command::Previous)
    );
    assert_eq!(command_for(Method::Stop, Playing), Some(Command::Stop));
}

#[test]
fn metadata_fields() {
    let m = metadata(Some(&track(7)));
    assert_eq!(m.trackid().unwrap().as_str(), "/org/yamp/track/7");
    assert_eq!(m.title(), Some("Song"));
    assert_eq!(m.artist(), Some(vec!["Artist".to_string()]));
    assert_eq!(m.album(), None);
    assert_eq!(m.length(), Some(Time::from_secs(60)));
    assert_eq!(m.art_url(), None);

    let empty = metadata(None);
    assert_eq!(empty.trackid(), Some(TrackId::NO_TRACK));
    assert_eq!(empty.title(), None);

    assert_eq!(track_id(-3).as_str(), "/org/yamp/track/m3");
}

#[test]
fn seeks_are_jumps_from_the_extrapolated_position() {
    use PlaybackState::*;
    let s = Duration::from_secs;
    // Regular progress while playing.
    assert!(!is_seek(
        &snap(Playing, 10_000),
        s(1),
        &snap(Playing, 11_000)
    ));
    // Jump forward / back, restart of the same track.
    assert!(is_seek(
        &snap(Playing, 10_000),
        s(1),
        &snap(Playing, 30_000)
    ));
    assert!(is_seek(&snap(Playing, 10_000), s(1), &snap(Playing, 0)));
    // Paused: the position doesn't advance.
    assert!(!is_seek(
        &snap(Paused, 10_000),
        s(30),
        &snap(Paused, 10_000)
    ));
    assert!(is_seek(&snap(Paused, 10_000), s(1), &snap(Paused, 20_000)));
    // Extrapolation is clamped to the duration.
    assert!(!is_seek(
        &snap(Playing, 59_000),
        s(10),
        &snap(Playing, 60_000)
    ));
    // Track changes, stops and the first track are not seeks.
    let other = Snapshot {
        track: Some(track(8)),
        ..snap(Playing, 0)
    };
    assert!(!is_seek(&snap(Playing, 30_000), s(1), &other));
    assert!(!is_seek(&snap(Playing, 30_000), s(1), &snap(Stopped, 0)));
    assert!(!is_seek(&Snapshot::empty(), s(1), &snap(Playing, 30_000)));
}

/// Smoke test against the real session bus; skipped when there is none (CI, containers).
#[test]
fn session_bus_round_trip() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("skipped: no session D-Bus");
        return;
    }
    static N: AtomicU32 = AtomicU32::new(0);
    let suffix = format!(
        "yamp.test_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    );
    let (cmd_tx, cmd_rx) = std_mpsc::channel();
    let mut backend = match connect_named(&suffix, Box::new(move |c| cmd_tx.send(c).unwrap())) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("skipped: {e}");
            return;
        }
    };
    let bus_name = format!("org.mpris.MediaPlayer2.{suffix}");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let conn = Connection::session().await.unwrap();
        let props = PropertiesProxy::builder(&conn)
            .destination(bus_name.as_str())
            .path("/org/mpris/MediaPlayer2")
            .build()
            .await
            .unwrap();
        let player_iface = InterfaceName::from_static_str("org.mpris.MediaPlayer2.Player").unwrap();
        // `Err` once the session is gone.
        let try_get = async |name: &str| props.get(player_iface.clone(), name).await;
        let get = async |name: &str| try_get(name).await.unwrap();
        let status = async || String::try_from(get("PlaybackStatus").await).unwrap();
        let title = async || {
            let md: HashMap<String, OwnedVariant> = get("Metadata").await.try_into().unwrap();
            md.get("xesam:title")
                .map(|v| String::try_from(v.try_clone().unwrap()).unwrap())
        };
        // Polls until the backend thread has applied the publish.
        async fn eventually<F: AsyncFn() -> bool>(f: F) {
            for _ in 0..100 {
                if f().await {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("timed out");
        }

        assert_eq!(status().await, "Stopped");
        backend
            .publish(&snap(PlaybackState::Playing, 1_000))
            .unwrap();
        eventually(async || status().await == "Playing").await;
        assert_eq!(title().await.as_deref(), Some("Song"));
        assert_eq!(i64::try_from(get("Position").await).unwrap(), 1_000_000);

        // Pause while playing → toggle; PlayPause → toggle; Play while playing → nothing.
        let player = zbus::Proxy::new(
            &conn,
            bus_name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .await
        .unwrap();
        for method in ["Play", "Pause", "Next", "Previous", "Stop", "PlayPause"] {
            let _: () = player.call(method, &()).await.unwrap();
        }
        let received: Vec<_> = cmd_rx.try_iter().collect();
        assert_eq!(
            received,
            [
                Command::Toggle,
                Command::Next,
                Command::Previous,
                Command::Stop,
                Command::Toggle
            ]
        );

        // Shutdown clears the session, then releases the bus name.
        backend.shutdown().unwrap();
        eventually(async || try_get("PlaybackStatus").await.is_err()).await;
        backend.shutdown().unwrap();
        assert!(backend.publish(&snap(PlaybackState::Playing, 0)).is_err());
    });
}
