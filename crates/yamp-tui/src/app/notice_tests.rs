//! `App` tests: Toasts, the log pane and the notice texts of replies.
use super::test_support::*;
use super::*;
use std::time::Duration;

#[tokio::test]
async fn toasts_expire_and_replace() {
    let (mut app, _rx) = owning_app();
    let now = tokio::time::Instant::now();
    app.error("boom".into());
    assert!(!app.expire_notice(now));
    assert!(app.expire_notice(now + crate::notice::ERROR_TTL + Duration::from_millis(10)));
    assert_eq!(app.notice, None);

    // A newer toast replaces an older one; info lasts 3 s.
    app.error("boom".into());
    app.info("hello".into());
    assert_eq!(app.notice.as_ref().map(|n| n.text.as_str()), Some("hello"));
    assert!(!app.expire_notice(now + Duration::from_secs(2)));
    assert!(app.expire_notice(now + crate::notice::INFO_TTL + Duration::from_millis(10)));
    // A command clears an info toast, but not an error.
    app.info("hello".into());
    app.command(Method::Next {});
    assert_eq!(app.notice, None);
    app.error("boom".into());
    app.command(Method::Next {});
    assert!(app.notice.is_some());
}

#[tokio::test]
async fn connect_toasts() {
    // Started the daemon: no toast on the first connect, `reconnected` after a drop.
    let (mut app, _rx) = owning_app();
    app.on_client(ClientMsg::Connected);
    assert_eq!(app.notice, None);
    assert_eq!(app.logs.texts().last(), Some(&"connected"));
    app.on_client(ClientMsg::Disconnected {
        error: "gone".into(),
        retry_in: Duration::from_secs(1),
    });
    assert_eq!(app.notice, None, "the nav pane shows it");
    app.on_client(ClientMsg::Connected);
    assert_eq!(app.notice.as_ref().unwrap().text, "reconnected");
    // Attached to a running daemon: `connected`.
    let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
    let mut app = App::new(client, None);
    app.on_client(ClientMsg::Connected);
    assert_eq!(app.notice.as_ref().unwrap().text, "connected");
}

#[tokio::test]
async fn playback_and_edits_are_logged() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    let ev = |app: &mut App, e| app.on_client(ClientMsg::Event(e));
    let track = |i: usize, id: i64| Event::TrackChanged {
        index: Some(i),
        song: Some(song(id)),
        duration_ms: None,
    };
    let status = |state| Event::StatusChanged { state };
    app.command(Method::Next {});
    ev(&mut app, track(1, 2));
    // A reload of the same entry isn't logged.
    ev(&mut app, track(1, 2));
    ev(&mut app, status(S::Paused));
    ev(&mut app, status(S::Playing));
    ev(&mut app, status(S::Stopped));
    // Play again from stopped: the same entry reloads, then the status starts it.
    ev(&mut app, track(1, 2));
    ev(&mut app, status(S::Playing));
    app.command(Method::AddTag {
        id: 2,
        tag: "live".into(),
    });
    app.command(Method::RemoveTag {
        id: 9,
        tag: "live".into(),
    });
    app.command(Method::SetLyrics {
        id: 2,
        text: "la".into(),
        format: yamp_proto::LyricsFormat::Plain,
    });
    app.command(Method::SetLyrics {
        id: 2,
        text: " ".into(),
        format: yamp_proto::LyricsFormat::Plain,
    });
    assert_eq!(
        app.logs.texts(),
        [
            "skip \"song 1\"",
            "playing \"song 2\"",
            "paused \"song 2\"",
            "resumed \"song 2\"",
            "stopped",
            "playing \"song 2\"",
            "tags: add `live` to \"song 2\"",
            "tags: remove `live` from song #9",
            "lyrics: saved for \"song 2\"",
            "lyrics: cleared for \"song 2\"",
        ]
    );
}

#[tokio::test]
async fn logs_notices_queue_edits_and_connection_changes() {
    let (mut app, _rx) = owning_app();
    app.error("boom".into());
    app.command(Method::QueueClear {});
    app.command(Method::Next {});
    app.command(Method::QueueRemove {
        index: Some(2),
        indices: None,
    });
    let gone = || ClientMsg::Disconnected {
        error: "refused".into(),
        retry_in: Duration::from_secs(1),
    };
    app.on_client(gone());
    app.on_client(gone());
    app.on_client(ClientMsg::Connected);
    app.on_client(ClientMsg::Event(Event::LibraryChanged {}));
    assert_eq!(
        app.logs.texts(),
        [
            "boom",
            "queue: cleared",
            "queue: remove #3",
            "disconnected: refused",
            "connected",
            "library changed",
        ]
    );
}

#[test]
fn delete_messages() {
    use yamp_proto::{SongDeleteFailure, SongDeleteRenamed, SongDeleteResult};
    let result = |deleted: Vec<i64>, failed: Vec<i64>, renamed: Vec<i64>| SongDeleteResult {
        deleted,
        failed: failed
            .into_iter()
            .map(|id| SongDeleteFailure {
                id,
                error: "e".into(),
            })
            .collect(),
        renamed: renamed
            .into_iter()
            .map(|id| SongDeleteRenamed {
                id,
                path: "x.yamp-deleted".into(),
                reason: "r".into(),
            })
            .collect(),
    };
    assert_eq!(
        delete_message(&result(vec![1, 2], vec![], vec![])),
        Ok("moved 2 song(s) to trash".into())
    );
    assert_eq!(
        delete_message(&result(vec![1, 2], vec![], vec![2])),
        Err("no trash: 1 file(s) renamed to *.yamp-deleted".into())
    );
    assert_eq!(
        delete_message(&result(vec![1, 2], vec![3], vec![1, 2])),
        Err("no trash: 2 file(s) renamed to *.yamp-deleted, failed 1".into())
    );
    assert_eq!(
        delete_message(&result(vec![1], vec![3], vec![])),
        Err("deleted 1, failed 1".into())
    );
}

#[test]
fn fetch_messages() {
    use yamp_proto::{FetchResult as R, LyricsFormat as F};
    let msg = |result, format: Option<F>| {
        let mut d = detail(1);
        d.lyrics = format.map(|format| yamp_proto::Lyrics {
            text: "x".into(),
            format,
            source: yamp_proto::LyricsSource::Lrclib,
            needs_sync: false,
        });
        fetch_message(&yamp_proto::LyricsFetch { result, detail: d })
    };
    assert_eq!(msg(R::Found, Some(F::Lrc)), "lyrics found (timed)");
    let mut d = detail(1);
    d.lyrics = Some(yamp_proto::Lyrics {
        text: "x".into(),
        format: F::Lrc,
        source: yamp_proto::LyricsSource::Lrclib,
        needs_sync: true,
    });
    assert_eq!(
        fetch_message(&yamp_proto::LyricsFetch {
            result: R::Found,
            detail: d
        }),
        "lyrics found (timed, needs sync)"
    );
    assert_eq!(msg(R::Found, Some(F::Plain)), "lyrics found (plain)");
    assert_eq!(msg(R::NotFound, None), "no lyrics found");
    assert_eq!(msg(R::Instrumental, None), "instrumental");
    assert_eq!(msg(R::Kept, Some(F::Plain)), "kept your lyrics");
}

#[tokio::test]
async fn provider_update_end_is_announced() {
    let (mut app, _rx) = owning_app();
    let info = |running: bool, error: Option<&str>| yamp_proto::ProviderInfo {
        name: "example".into(),
        available: true,
        update: (running || error.is_some()).then(|| yamp_proto::ProviderUpdate {
            running,
            error: error.map(Into::into),
            ..Default::default()
        }),
        ..Default::default()
    };
    let ev =
        |app: &mut App, p| app.on_client(ClientMsg::Event(Event::ProviderChanged(Box::new(p))));
    // A finished update not seen running (e.g. at connect) says nothing.
    ev(&mut app, info(false, None));
    assert_eq!(app.notice, None);
    ev(&mut app, info(true, None));
    assert_eq!(app.notice, None);
    ev(&mut app, info(false, None));
    assert_eq!(app.notice.as_ref().unwrap().text, "example updated");
    ev(&mut app, info(true, None));
    ev(&mut app, info(false, Some("offline")));
    assert_eq!(
        app.notice.as_ref().unwrap().text,
        "example update failed: offline"
    );
}
