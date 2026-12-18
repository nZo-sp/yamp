use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use yamp_proto::{ErrorCode, Event, PlaybackState, Queue, Settings, SongDetail, SongPage, Status};

use super::*;
use crate::testutil::{LrclibStub, TestDaemon, daemon, wav};

struct Fixture {
    dir: tempfile::TempDir,
    d: Dispatcher,
    events: broadcast::Receiver<Push>,
    lrclib: LrclibStub,
    capture: yamp_recorder::recorder::fake::FakeBackend,
}

async fn fixture(songs: &[&str]) -> Fixture {
    let TestDaemon {
        dir,
        d,
        lrclib,
        capture,
    } = daemon(songs).await;
    let events = d.subscribe();
    Fixture {
        dir,
        d,
        events,
        lrclib,
        capture,
    }
}

impl Fixture {
    async fn call(&self, name: &str, params: Value) -> Result<Value, ApiError> {
        self.d
            .dispatch(Method::from_parts(name, params).unwrap())
            .await
    }

    async fn ok<T: serde::de::DeserializeOwned>(&self, name: &str, params: Value) -> T {
        let v = self
            .call(name, params)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        serde_json::from_value(v).unwrap()
    }

    async fn code(&self, name: &str, params: Value) -> ErrorCode {
        self.call(name, params).await.unwrap_err().code
    }

    async fn id(&self, path: &str) -> i64 {
        let page: SongPage = self.ok("library.songs", json!({"q": path})).await;
        page.songs.iter().find(|s| s.path == path).unwrap().id
    }

    /// Library events received so far (player events are skipped).
    fn drain(&mut self) -> Vec<proto::Event> {
        std::iter::from_fn(|| self.events.try_recv().ok())
            .filter_map(library_event)
            .collect()
    }

    /// The next library event (player events are skipped).
    async fn next_event(&mut self) -> proto::Event {
        loop {
            let push = tokio::time::timeout(Duration::from_secs(10), self.events.recv())
                .await
                .expect("event")
                .unwrap();
            if let Some(ev) = library_event(push) {
                return ev;
            }
        }
    }

    /// The next push of any kind.
    async fn next_push(&mut self) -> Push {
        tokio::time::timeout(Duration::from_secs(10), self.events.recv())
            .await
            .expect("event")
            .unwrap()
    }

    fn music(&self) -> PathBuf {
        self.dir.path().join("music")
    }
}

fn library_event(p: Push) -> Option<proto::Event> {
    match p {
        Push::Event(ev @ (Event::LibraryChanged {} | Event::SongUpdated(_))) => Some(ev),
        _ => None,
    }
}

#[tokio::test]
async fn delete_song_removes_file_row_and_queue_entry() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let a = f.id("a.wav").await;
    let result: proto::SongDeleteResult = f.ok("library.delete_songs", json!({"ids": [a]})).await;
    assert_eq!(result.deleted, vec![a]);
    assert!(result.failed.is_empty());
    assert!(!f.music().join("a.wav").exists());
    let page: SongPage = f.ok("library.songs", Value::Null).await;
    assert!(page.songs.iter().all(|song| song.id != a));
    assert_eq!(f.next_event().await, Event::LibraryChanged {});
}

#[tokio::test]
async fn bulk_delete_is_best_effort() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let a = f.id("a.wav").await;
    let b = f.id("b.wav").await;
    std::fs::remove_file(f.music().join("a.wav")).unwrap();
    let result: proto::SongDeleteResult =
        f.ok("library.delete_songs", json!({"ids": [a, b]})).await;
    assert_eq!(result.deleted, vec![b]);
    assert_eq!(result.failed[0].id, a);
    assert!(!f.music().join("b.wav").exists());
    assert_eq!(f.next_event().await, Event::LibraryChanged {});
}

#[tokio::test]
async fn delete_without_trash_renames_and_rescan_ignores_it() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    f.d.set_trash(|_| Err("no trash".into()));
    let a = f.id("a.wav").await;
    let result: proto::SongDeleteResult = f.ok("library.delete_songs", json!({"ids": [a]})).await;
    assert_eq!(result.deleted, vec![a]);
    assert!(result.failed.is_empty());
    assert_eq!(
        result.renamed,
        vec![proto::SongDeleteRenamed {
            id: a,
            path: "a.wav.yamp-deleted".into(),
            reason: "no trash".into(),
        }]
    );
    assert!(!f.music().join("a.wav").exists());
    assert!(f.music().join("a.wav.yamp-deleted").exists());
    assert_eq!(f.next_event().await, Event::LibraryChanged {});

    let report: proto::ScanReport = f.ok("library.rescan", Value::Null).await;
    assert_eq!(report.added, 0);
    let page: SongPage = f.ok("library.songs", Value::Null).await;
    assert_eq!(page.songs.len(), 1);
}

#[tokio::test]
async fn player_events_are_bridged_with_songs() {
    let mut f = fixture(&["a.wav"]).await;
    let status: Status = f.ok("player.play", Value::Null).await;
    let song = status.song.unwrap();
    let mut seen = Vec::new();
    while seen.len() < 3 {
        match f.next_push().await {
            Push::Event(Event::Position { .. } | Event::EqChanged(_)) => {}
            Push::Event(ev) => seen.push(ev),
            Push::Resync => panic!("unexpected resync"),
        }
    }
    assert!(seen.contains(&Event::StatusChanged {
        state: PlaybackState::Playing
    }));
    assert!(seen.contains(&Event::QueueChanged(Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song.clone()],
    })));
    assert!(seen.contains(&Event::TrackChanged {
        index: Some(0),
        song: Some(song),
        duration_ms: status.duration_ms,
    }));
    f.ok::<Value>("player.volume", json!({"volume": 9})).await;
    loop {
        if let Push::Event(Event::VolumeChanged { volume }) = f.next_push().await {
            assert_eq!(volume, 9);
            break;
        }
    }
}

#[tokio::test]
async fn player_methods_return_the_status() {
    let f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Stopped);
    assert_eq!((s.current, s.song, s.volume), (None, None, 70));

    let s: Status = f.ok("player.play", json!({})).await;
    assert_eq!(s.state, PlaybackState::Playing);
    assert_eq!(s.current, Some(0));
    assert!(s.song.is_some());
    assert!(s.duration_ms.unwrap() >= 30_000);
    let q: Queue = f.ok("queue.get", Value::Null).await;
    assert_eq!(q.songs.len(), 3);
    assert_eq!(q.songs[0], s.song.unwrap());

    let s: Status = f.ok("player.next", Value::Null).await;
    assert_eq!(s.current, Some(1));
    let s: Status = f.ok("player.pause", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Paused);
    let s: Status = f.ok("player.toggle", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Playing);
    let s: Status = f.ok("player.seek", json!({"position_ms": 10_000})).await;
    assert_eq!(s.position_ms, 10_000);
    // Paused, so the track can't end after seeking to its end.
    f.ok::<Value>("player.pause", Value::Null).await;
    let s: Status = f
        .ok("player.seek", json!({"position_ms": 99_000_000}))
        .await;
    assert_eq!(Some(s.position_ms), s.duration_ms, "clamped");
    f.ok::<Value>("player.seek", json!({"position_ms": 0}))
        .await;
    let s: Status = f.ok("player.toggle", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Playing);
    let s: Status = f.ok("player.loop", Value::Null).await;
    assert!(s.loop_on);
    let s: Status = f.ok("player.loop", json!({"enabled": false})).await;
    assert!(!s.loop_on);

    let s: Status = f.ok("player.volume", json!({"volume": 30})).await;
    assert_eq!(s.volume, 30);
    let st: Settings = f.ok("settings.get", Value::Null).await;
    assert_eq!(st.volume, 30, "settings follow the player volume");

    let s: Status = f.ok("player.stop", Value::Null).await;
    assert_eq!((s.state, s.position_ms), (PlaybackState::Stopped, 0));
    let s: Status = f.ok("player.prev", Value::Null).await;
    assert_eq!((s.state, s.current), (PlaybackState::Playing, Some(0)));

    let q: Queue = f.ok("queue.clear", Value::Null).await;
    assert_eq!(q, Queue::default());
}

#[tokio::test]
async fn queue_remove_move_and_jump() {
    let f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b, c) = (
        f.id("a.wav").await,
        f.id("b.wav").await,
        f.id("c.wav").await,
    );
    let ids = |q: &Queue| q.songs.iter().map(|s| s.id).collect::<Vec<_>>();
    f.ok::<Value>("queue.add", json!({"songs": [a, b, c]}))
        .await;

    let s: Status = f.ok("player.jump", json!({"index": 2})).await;
    assert_eq!((s.current, s.song.unwrap().id), (Some(2), c));
    assert_eq!(s.state, PlaybackState::Playing);

    let q: Queue = f.ok("queue.move", json!({"from": 2, "to": 0})).await;
    assert_eq!((ids(&q), q.current), (vec![c, a, b], Some(0)));

    let q: Queue = f.ok("queue.remove", json!({"index": 0})).await;
    assert_eq!((ids(&q), q.current), (vec![a, b], Some(0)));
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!(s.song.unwrap().id, a);

    // Several at once, the current one among them: the next survivor plays.
    f.ok::<Value>("queue.add", json!({"songs": [c, c]})).await;
    let q: Queue = f.ok("queue.remove", json!({"indices": [3, 0, 0]})).await;
    assert_eq!((ids(&q), q.current), (vec![b, c], Some(0)));
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!((s.song.unwrap().id, s.state), (b, PlaybackState::Playing));

    let q: Queue = f.ok("queue.shuffle", json!({})).await;
    assert_eq!(q.current, Some(0));
    assert_eq!(q.songs[0].id, b);
    let mut shuffled = q.songs.iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(shuffled.remove(0), b);
    shuffled.sort();
    assert_eq!(shuffled, vec![c]);

    for (m, p) in [
        ("player.jump", json!({"index": 2})),
        ("queue.remove", json!({"index": 5})),
        ("queue.remove", json!({"indices": [0, 5]})),
        ("queue.remove", json!({"indices": []})),
        ("queue.remove", json!({})),
        ("queue.remove", json!({"index": 0, "indices": [1]})),
        ("queue.move", json!({"from": 0, "to": 2})),
    ] {
        assert_eq!(
            f.code(m, p.clone()).await,
            ErrorCode::InvalidParams,
            "{m} {p}"
        );
    }
}

#[tokio::test]
async fn play_and_enqueue_by_tags_and_ids() {
    let f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    f.ok::<Value>(
        "library.set_tags",
        json!({"id": a, "tags": ["Rock", "live"]}),
    )
    .await;
    f.ok::<Value>("library.add_tag", json!({"id": b, "tag": "rock"}))
        .await;

    assert_eq!(
        f.code("player.play", json!({"tags": "jazz"})).await,
        ErrorCode::NoMatch
    );
    assert_eq!(
        f.code("player.play", json!({"tags": "rock,"})).await,
        ErrorCode::InvalidParams
    );
    let s: Status = f.ok("player.play", json!({"tags": "rock,live"})).await;
    assert_eq!(s.song.unwrap().id, a);

    let q: Queue = f
        .ok("queue.add", json!({"tags": "rock", "position": "end"}))
        .await;
    assert_eq!(q.songs.len(), 3);
    let q: Queue = f
        .ok("queue.add", json!({"songs": [b], "position": "now"}))
        .await;
    assert_eq!(q.current, Some(1));
    assert_eq!(q.songs[1].id, b);

    for bad in [
        json!({}),
        json!({"songs": [a], "tags": "rock"}),
        json!({"tags": ""}),
    ] {
        assert_eq!(f.code("queue.add", bad).await, ErrorCode::InvalidParams);
    }
    assert_eq!(
        f.code("queue.add", json!({"songs": [999]})).await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("queue.add", json!({"songs": []})).await,
        ErrorCode::NoMatch
    );

    // A song flagged missing can't be enqueued by id.
    std::fs::remove_file(f.music().join("c.wav")).unwrap();
    f.d.rescan().await.unwrap();
    let c = f.id("c.wav").await;
    assert_eq!(
        f.code("queue.add", json!({"songs": [c]})).await,
        ErrorCode::InvalidParams
    );
}

#[tokio::test]
async fn empty_library() {
    let f = fixture(&[]).await;
    assert_eq!(
        f.code("player.play", Value::Null).await,
        ErrorCode::EmptyLibrary
    );
    let page: SongPage = f.ok("library.songs", Value::Null).await;
    assert_eq!((page.songs.len(), page.total), (0, 0));
}

#[tokio::test]
async fn library_queries_and_edits() {
    let mut f = fixture(&["x/a.wav", "x/b.wav", "y/c.wav"]).await;
    let page: SongPage = f.ok("library.songs", json!({"limit": 2})).await;
    assert_eq!((page.songs.len(), page.total), (2, 3));
    let page: SongPage = f
        .ok("library.songs", json!({"limit": 2, "offset": 2}))
        .await;
    assert_eq!((page.songs.len(), page.total), (1, 3));
    let page: SongPage = f.ok("library.songs", json!({"q": "x/"})).await;
    assert_eq!(page.total, 2);

    let a = f.id("x/a.wav").await;
    assert_eq!(
        f.code("library.song", json!({"id": 999})).await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("library.add_tag", json!({"id": 999, "tag": "x"}))
            .await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("library.add_tag", json!({"id": a, "tag": "a|b"}))
            .await,
        ErrorCode::InvalidParams
    );

    let song: proto::Song = f
        .ok(
            "library.set_tags",
            json!({"id": a, "tags": [" Chill ", "rock", "chill"]}),
        )
        .await;
    assert_eq!(song.tags, ["chill", "rock"]);
    assert_eq!(f.next_event().await, Event::SongUpdated(song));
    let song: proto::Song = f
        .ok("library.remove_tag", json!({"id": a, "tag": "ROCK"}))
        .await;
    assert_eq!(song.tags, ["chill"]);
    let page: SongPage = f.ok("library.songs", json!({"tags": "chill"})).await;
    assert_eq!(page.songs.iter().map(|s| s.id).collect::<Vec<_>>(), [a]);

    let detail: SongDetail = f
        .ok(
            "library.set_lyrics",
            json!({"id": a, "text": "[00:01]la", "format": "lrc"}),
        )
        .await;
    assert_eq!(
        detail.lyrics,
        Some(proto::Lyrics {
            text: "[00:01]la".into(),
            format: proto::LyricsFormat::Lrc,
            source: proto::LyricsSource::User,
            needs_sync: false,
        })
    );
    assert_eq!(
        f.ok::<SongDetail>("library.song", json!({"id": a})).await,
        detail
    );
    let detail: SongDetail = f
        .ok("library.set_lyrics", json!({"id": a, "text": "  "}))
        .await;
    assert_eq!(detail.lyrics, None);
    f.drain();

    let tags: Vec<proto::TagCount> = f.ok("library.tags", Value::Null).await;
    assert_eq!(
        tags,
        [proto::TagCount {
            tag: "chill".into(),
            count: 1
        }]
    );
}

#[tokio::test]
async fn update_song_writes_the_file_or_keeps_an_override() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let a = f.id("a.wav").await;
    let b = f.id("b.wav").await;
    f.ok::<proto::Song>("library.add_tag", json!({"id": a, "tag": "rock"}))
        .await;
    f.drain();

    let r: proto::SongEdit = f
        .ok(
            "library.update_song",
            json!({"id": a, "title": " New ", "artist": "Band", "year": 1997, "genre": "Rock"}),
        )
        .await;
    assert!(r.file_written, "{:?}", r.warning);
    assert_eq!(
        (r.song.title.as_str(), r.song.artist.as_deref()),
        ("New", Some("Band"))
    );
    assert_eq!(
        (r.song.year, r.song.genre.as_deref()),
        (Some(1997), Some("Rock"))
    );
    assert_eq!(r.song.tags, ["rock"]);
    assert_eq!(f.next_event().await, Event::SongUpdated(r.song.clone()));
    // The DB matches the rewritten file: a rescan changes nothing.
    let report: proto::ScanReport = f.ok("library.rescan", Value::Null).await;
    assert_eq!((report.updated, report.unchanged), (0, 2));

    // A file that can't be written: the edit is kept as an override.
    std::fs::remove_file(f.dir.path().join("music/b.wav")).unwrap();
    f.ok::<proto::ScanReport>("library.rescan", Value::Null)
        .await;
    let r: proto::SongEdit = f
        .ok("library.update_song", json!({"id": b, "artist": "Kept"}))
        .await;
    assert!(!r.file_written);
    assert!(r.warning.is_some());
    assert_eq!(r.song.artist.as_deref(), Some("Kept"));

    assert_eq!(
        f.code("library.update_song", json!({"id": a})).await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("library.update_song", json!({"id": a, "title": " "}))
            .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("library.update_song", json!({"id": 999, "title": "x"}))
            .await,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn rescan_reports_and_emits_library_changed() {
    let mut f = fixture(&["a.wav"]).await;
    let r: proto::ScanReport = f.ok("library.rescan", Value::Null).await;
    assert_eq!((r.added, r.unchanged), (0, 1));
    assert!(f.drain().is_empty(), "no change, no event");

    wav(&f.music(), "b.wav");
    let r: proto::ScanReport = f.ok("library.rescan", Value::Null).await;
    assert_eq!(r.added, 1);
    assert_eq!(f.drain(), [Event::LibraryChanged {}]);
}

#[tokio::test]
async fn settings_change_library_path_rescans_and_plays_from_it() {
    let mut f = fixture(&["old.wav"]).await;
    let other = f.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    wav(&other, "new.wav");

    assert_eq!(
        f.code("settings.set", json!({"library_path": "/no/such/dir"}))
            .await,
        ErrorCode::InvalidParams
    );
    let st: Settings = f
        .ok(
            "settings.set",
            json!({"library_path": other.display().to_string(), "volume": 10}),
        )
        .await;
    assert_eq!(st.library_path, other.display().to_string());
    assert_eq!(st.volume, 10);
    assert_eq!(f.next_event().await, Event::LibraryChanged {});

    let saved = std::fs::read_to_string(f.dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("other"), "{saved}");

    let page: SongPage = f.ok("library.songs", Value::Null).await;
    let by_path = |p: &str| page.songs.iter().find(|s| s.path == p).unwrap().missing;
    assert!(by_path("old.wav"));
    assert!(!by_path("new.wav"));

    // The player resolves paths against the new folder.
    let s: Status = f.ok("player.play", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Playing);
    assert_eq!(s.song.unwrap().path, "new.wav");
    assert_eq!(s.volume, 10);
}

/// Two openable devices; ids in `keep` are listed too (named after the id).
fn fake_devices(keep: &[&str]) -> yamp_audio::Result<Vec<DeviceInfo>> {
    let info = |id: &str, name: &str| DeviceInfo {
        id: id.into(),
        name: name.into(),
    };
    let mut out = vec![info("x:a", "Speakers"), info("x:b", "USB DAC")];
    for id in keep {
        if !out.iter().any(|d| d.id == *id) {
            out.push(info(id, id));
        }
    }
    Ok(out)
}

/// Audio events received so far.
fn audio_events(f: &mut Fixture) -> Vec<proto::AudioStatus> {
    std::iter::from_fn(|| f.events.try_recv().ok())
        .filter_map(|p| match p {
            Push::Event(Event::AudioDevicesChanged(a)) => Some(a),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn set_device_saves_applies_and_reports() {
    let mut f = fixture(&["a.wav"]).await;
    f.d.set_devices(fake_devices);
    let a: proto::AudioStatus = f.ok("audio.devices", Value::Null).await;
    assert_eq!(a.devices.len(), 2);
    assert_eq!(a.devices[1].id, "x:b");
    assert_eq!(a.devices[1].name, "USB DAC");
    assert_eq!(a.requested, None);
    // The test daemon plays on a null output.
    assert_eq!(a.active, proto::AudioOutput::Null);

    let _: Status = f.ok("player.play", Value::Null).await;
    let _: Status = f.ok("player.pause", Value::Null).await;
    assert_eq!(
        f.code("audio.set_device", json!({"id": "x:nope"})).await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("audio.set_device", json!({"id": "USB DAC"})).await,
        ErrorCode::InvalidParams
    );
    audio_events(&mut f);

    let a: proto::AudioStatus = f.ok("audio.set_device", json!({"id": "x:b"})).await;
    assert_eq!(a.requested.as_deref(), Some("x:b"));
    assert_eq!(audio_events(&mut f), vec![a]);
    let saved = std::fs::read_to_string(f.dir.path().join("config.toml")).unwrap();
    assert!(saved.contains("output_device = \"x:b\""), "{saved}");
    // The switch keeps the track and the pause.
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Paused);
    assert_eq!(s.song.unwrap().path, "a.wav");

    // Same device again: nothing changes, no event.
    let _: proto::AudioStatus = f.ok("audio.set_device", json!({"id": "x:b"})).await;
    assert!(audio_events(&mut f).is_empty());

    // settings.set applies too; a legacy name is stored as is and kept in the list.
    let _: Settings = f
        .ok("settings.set", json!({"output_device": "Old Name"}))
        .await;
    let events = audio_events(&mut f);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].requested.as_deref(), Some("Old Name"));
    assert!(events[0].devices.iter().any(|d| d.id == "Old Name"));

    let a: proto::AudioStatus = f.ok("audio.set_device", json!({"id": null})).await;
    assert_eq!(a.requested, None);
    assert_eq!(a.devices.len(), 2);
}

#[tokio::test]
async fn finished_download_lands_in_the_library() {
    let mut f = fixture(&["a.wav"]).await;
    assert_eq!(f.d.providers().dest_dir(), f.music().join("downloads"));
    f.d.providers().download("fake", "song").unwrap();
    assert_eq!(f.next_event().await, Event::LibraryChanged {});
    let page: SongPage = f.ok("library.songs", Value::Null).await;
    assert!(page.songs.iter().any(|s| s.path == "downloads/song.wav"));
}

#[tokio::test]
async fn settings_changes_move_the_download_folder() {
    let f = fixture(&[]).await;
    let _: Settings = f
        .ok("settings.set", json!({"downloads_subdir": "yt"}))
        .await;
    assert_eq!(f.d.providers().dest_dir(), f.music().join("yt"));
    let other = f.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let _: Settings = f
        .ok(
            "settings.set",
            json!({"library_path": other.display().to_string()}),
        )
        .await;
    assert_eq!(f.d.providers().dest_dir(), other.join("yt"));
}

#[tokio::test]
async fn settings_set_providers_saves_for_the_next_start() {
    let f = fixture(&[]).await;
    let st: Settings = f
        .ok(
            "settings.set",
            json!({"providers": [{"name": "local", "command": "/opt/p", "args": ["-v"]}]}),
        )
        .await;
    assert!(st.providers_editable && st.providers_restart);
    assert_eq!(st.providers[0].name, "local");
    assert!(st.providers[0].auto_update, "default");
    assert!(st.providers_started.is_empty());
    let saved = &f.d.settings().config().providers;
    assert_eq!(saved[0].command, PathBuf::from("/opt/p"));
    // The running providers don't change until a restart.
    let list: Vec<proto::ProviderInfo> = f.ok("providers.list", Value::Null).await;
    let names: Vec<_> = list.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["fake"]);

    let bad = json!({"providers": [{"name": "a b", "command": "x"}]});
    assert_eq!(f.code("settings.set", bad).await, ErrorCode::InvalidParams);
    let st: Settings = f.ok("settings.get", Value::Null).await;
    assert_eq!(st.providers.len(), 1, "unchanged after an error");
}

/// The next download event (other events are skipped).
async fn next_download_event(f: &mut Fixture) -> proto::Event {
    loop {
        if let Push::Event(
            ev @ (Event::DownloadProgress(_)
            | Event::DownloadFinished { .. }
            | Event::DownloadFailed(_)),
        ) = f.next_push().await
        {
            return ev;
        }
    }
}

#[tokio::test]
async fn provider_methods() {
    let f = fixture(&[]).await;
    let list: Vec<proto::ProviderInfo> = f.ok("providers.list", Value::Null).await;
    assert_eq!(
        list,
        vec![proto::ProviderInfo {
            name: "fake".into(),
            available: true,
            version: Some("1.0".into()),
            message: Some("note".into()),
            update: None,
        }]
    );
    let tracks: Vec<proto::RemoteTrack> = f
        .ok(
            "providers.search",
            json!({"name": "fake", "q": "x", "limit": 3}),
        )
        .await;
    assert_eq!(
        tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["x0", "x1", "x2"]
    );
    let tracks: Vec<proto::RemoteTrack> = f
        .ok("providers.search", json!({"name": "fake", "q": "x"}))
        .await;
    assert_eq!(tracks.len(), DEFAULT_SEARCH as usize);
    assert_eq!(
        f.code("providers.search", json!({"name": "nope", "q": "x"}))
            .await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("providers.search", json!({"name": "fake", "q": "fail"}))
            .await,
        ErrorCode::ProviderFailed
    );
    assert_eq!(
        f.code("providers.search", json!({"name": "fake", "q": "  "}))
            .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("downloads.add", json!({"provider": "nope", "id": "a"}))
            .await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("downloads.add", json!({"provider": "fake", "id": " "}))
            .await,
        ErrorCode::InvalidParams
    );
    f.d.providers().shutdown();
    assert_eq!(
        f.code("downloads.add", json!({"provider": "fake", "id": "a"}))
            .await,
        ErrorCode::Unavailable
    );
}

#[tokio::test]
async fn download_events_and_list() {
    let mut f = fixture(&["a.wav"]).await;
    let job: proto::DownloadJob = f
        .ok("downloads.add", json!({"provider": "fake", "id": "song"}))
        .await;
    assert_eq!(job.state, proto::DownloadState::Queued);
    assert_eq!(job.track.id, "song");
    let Event::DownloadProgress(first) = next_download_event(&mut f).await else {
        panic!("expected download_progress first");
    };
    assert_eq!(
        (first.id, first.state),
        (job.id, proto::DownloadState::Queued)
    );

    // `library_changed` (from the rescan) comes before `download_finished`.
    let mut library_changed = false;
    let (done, song) = loop {
        match f.next_push().await {
            Push::Event(Event::LibraryChanged {}) => library_changed = true,
            Push::Event(Event::DownloadFinished { job, song }) => break (*job, song),
            Push::Event(Event::DownloadFailed(j)) => panic!("failed: {j:?}"),
            _ => {}
        }
    };
    assert!(library_changed);
    assert_eq!(done.state, proto::DownloadState::Done);
    assert_eq!(done.path.as_deref(), Some("downloads/song.wav"));
    let song = song.expect("the download is in the library");
    assert_eq!(song.path, "downloads/song.wav");
    assert_eq!(song.id, f.id("downloads/song.wav").await);

    let _: proto::DownloadJob = f
        .ok("downloads.add", json!({"provider": "fake", "id": "fail"}))
        .await;
    let failed = loop {
        if let Event::DownloadFailed(j) = next_download_event(&mut f).await {
            break *j;
        }
    };
    assert_eq!(failed.state, proto::DownloadState::Failed);
    assert_eq!(failed.error.as_deref(), Some("fake failure"));

    let jobs: Vec<proto::DownloadJob> = f.ok("downloads.list", Value::Null).await;
    assert_eq!(jobs, vec![done, failed]);
}

/// Queues `id` on `fake` and returns its `download_finished` job and song.
async fn download_and_wait(f: &mut Fixture, id: &str) -> (proto::DownloadJob, Option<proto::Song>) {
    let _: proto::DownloadJob = f
        .ok("downloads.add", json!({"provider": "fake", "id": id}))
        .await;
    loop {
        match next_download_event(f).await {
            Event::DownloadFinished { job, song } => return (*job, song),
            Event::DownloadFailed(j) => panic!("failed: {j:?}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn finished_download_gets_the_resolved_tags() {
    let mut f = fixture(&[]).await;
    let (_, song) = download_and_wait(&mut f, "tagged").await;
    let song = song.expect("in the library");
    assert_eq!(song.path, "downloads/tagged.wav");
    assert_eq!(
        (
            song.title.as_str(),
            song.artist.as_deref(),
            song.album.as_deref(),
            song.year
        ),
        (
            "Fresh Title",
            Some("Fresh Artist"),
            Some("Fresh Album"),
            Some(2001)
        )
    );
}

#[tokio::test]
async fn unwritable_download_still_lands_in_the_library() {
    let mut f = fixture(&[]).await;
    let (job, song) = download_and_wait(&mut f, "tagged-ro").await;
    assert_eq!(job.state, proto::DownloadState::Done);
    let song = song.expect("in the library");
    assert_eq!((song.title.as_str(), song.artist), ("tagged-ro", None));
}

#[tokio::test]
async fn adding_a_done_download_again_returns_it() {
    let mut f = fixture(&[]).await;
    let (done, _) = download_and_wait(&mut f, "song").await;
    let again: proto::DownloadJob = f
        .ok("downloads.add", json!({"provider": "fake", "id": "song"}))
        .await;
    assert_eq!(again, done);
    let jobs: Vec<proto::DownloadJob> = f.ok("downloads.list", Value::Null).await;
    assert_eq!(jobs.len(), 1);
}

#[tokio::test]
async fn download_with_enqueue_queues_the_song() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let a = f.id("a.wav").await;
    f.ok::<Value>("queue.add", json!({"songs": [a]})).await;
    let paths = |q: &Queue| q.songs.iter().map(|s| s.path.clone()).collect::<Vec<_>>();

    // Finished later: queued when the song is known (before `download_finished`).
    let _: proto::DownloadJob = f
        .ok(
            "downloads.add",
            json!({"provider": "fake", "id": "late", "enqueue": "end"}),
        )
        .await;
    loop {
        if let Event::DownloadFinished { song, .. } = next_download_event(&mut f).await {
            assert!(song.is_some());
            break;
        }
    }
    let q: Queue = f.ok("queue.get", Value::Null).await;
    assert_eq!(paths(&q), ["a.wav", "downloads/late.wav"]);
    assert!(f.d.pending().is_empty());

    // Done job: queued at once, playing (`now`).
    let job: proto::DownloadJob = f
        .ok(
            "downloads.add",
            json!({"provider": "fake", "id": "late", "enqueue": "now"}),
        )
        .await;
    assert_eq!(job.state, proto::DownloadState::Done);
    let q: Queue = f.ok("queue.get", Value::Null).await;
    assert_eq!(
        paths(&q),
        ["a.wav", "downloads/late.wav", "downloads/late.wav"]
    );
    assert_eq!(q.current, Some(1));

    // Failed: nothing queued, nothing left pending.
    let _: proto::DownloadJob = f
        .ok(
            "downloads.add",
            json!({"provider": "fake", "id": "fail", "enqueue": "next"}),
        )
        .await;
    loop {
        if let Event::DownloadFailed(_) = next_download_event(&mut f).await {
            break;
        }
    }
    assert!(f.d.pending().is_empty());
    let q: Queue = f.ok("queue.get", Value::Null).await;
    assert_eq!(q.songs.len(), 3);
}

#[test]
fn job_paths_are_library_relative() {
    let mut j = yamp_provider::DownloadJob {
        id: 1,
        provider: "p".into(),
        track: yamp_provider::RemoteTrack::from_id("x"),
        state: yamp_provider::JobState::Done,
        progress: Default::default(),
        path: Some(PathBuf::from("/m/dl/a b.m4a")),
        meta: None,
        error: None,
    };
    let root = std::path::Path::new("/m");
    assert_eq!(job_dto(j.clone(), root).path.as_deref(), Some("dl/a b.m4a"));
    j.path = Some(PathBuf::from("/elsewhere/a.m4a"));
    assert_eq!(job_dto(j, root).path.as_deref(), Some("/elsewhere/a.m4a"));
}

#[tokio::test]
async fn daemon_info_and_shutdown() {
    let f = fixture(&[]).await;
    let info: proto::DaemonInfo = f.ok("daemon.info", Value::Null).await;
    assert_eq!(info.name, proto::DAEMON_NAME);
    assert_eq!(info.pid, std::process::id());
    let waiter = tokio::time::timeout(Duration::from_secs(1), f.d.shutdown_requested());
    assert_eq!(
        f.call("daemon.shutdown", Value::Null).await.unwrap(),
        json!({})
    );
    waiter.await.expect("shutdown notified");
}

// ---- lyrics (spec 005) ----

impl Fixture {
    async fn check(&self, id: i64) -> Option<yamp_library::LyricsCheck> {
        self.d
            .0
            .library
            .call(move |lib| lib.lyrics_check(SongId(id)))
            .await
            .unwrap()
    }

    async fn fetch(&self, id: i64) -> proto::LyricsFetch {
        self.ok("library.fetch_lyrics", json!({"id": id})).await
    }
}

/// An LRCLIB record matching the 30 s test WAVs.
fn record(plain: Option<&str>, synced: Option<&str>) -> Value {
    json!({"duration": 30.0, "plainLyrics": plain, "syncedLyrics": synced, "instrumental": false})
}

#[tokio::test]
async fn fetch_lyrics_stores_synced_lyrics() {
    let mut f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    f.lrclib
        .reply(200, record(Some("la"), Some("[00:01.00]la")));
    let r = f.fetch(a).await;
    assert_eq!(r.result, proto::FetchResult::Found);
    assert_eq!(
        r.detail.lyrics,
        Some(proto::Lyrics {
            text: "[00:01.00]la".into(),
            format: proto::LyricsFormat::Lrc,
            source: proto::LyricsSource::Lrclib,
            needs_sync: false,
        })
    );
    assert_eq!(
        f.next_event().await,
        Event::SongUpdated(r.detail.song.clone())
    );
    assert_eq!(f.check(a).await, Some(yamp_library::LyricsCheck::Found));
}

#[tokio::test]
async fn fetch_lyrics_not_found_and_instrumental_store_only_the_check() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    f.lrclib.reply(404, json!({}));
    let r = f.fetch(a).await;
    assert_eq!(
        (r.result, r.detail.lyrics),
        (proto::FetchResult::NotFound, None)
    );
    assert_eq!(f.check(a).await, Some(yamp_library::LyricsCheck::NotFound));

    f.lrclib
        .reply(200, json!({"duration": 30.0, "instrumental": true}));
    let r = f.fetch(b).await;
    assert_eq!(
        (r.result, r.detail.lyrics),
        (proto::FetchResult::Instrumental, None)
    );
    assert_eq!(
        f.check(b).await,
        Some(yamp_library::LyricsCheck::Instrumental)
    );
    assert!(f.drain().is_empty(), "no song_updated without new lyrics");
}

#[tokio::test]
async fn fetch_lyrics_keeps_user_lyrics() {
    let mut f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    let _: SongDetail = f
        .ok("library.set_lyrics", json!({"id": a, "text": "mine"}))
        .await;
    f.drain();
    f.lrclib.reply(200, record(None, Some("[00:01.00]theirs")));
    let r = f.fetch(a).await;
    assert_eq!(r.result, proto::FetchResult::Kept);
    assert_eq!(r.detail.lyrics.unwrap().text, "mine");
    assert_eq!(f.lrclib.hits(), 0, "no request");
    assert_eq!(f.check(a).await, None);
    assert!(f.drain().is_empty());
}

#[tokio::test]
async fn fetch_lyrics_replaces_fetched_plain_with_synced() {
    let f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    f.lrclib.reply(200, record(Some("plain words"), None));
    let r = f.fetch(a).await;
    let l = r.detail.lyrics.unwrap();
    assert_eq!(
        (l.format, l.source),
        (proto::LyricsFormat::Plain, proto::LyricsSource::Lrclib)
    );

    f.lrclib
        .reply(200, record(Some("plain words"), Some("[00:02.00]timed")));
    let r = f.fetch(a).await;
    let l = r.detail.lyrics.unwrap();
    assert_eq!(
        (l.text.as_str(), l.format),
        ("[00:02.00]timed", proto::LyricsFormat::Lrc)
    );

    // a later miss keeps what was fetched before
    f.lrclib.reply(404, json!({}));
    let r = f.fetch(a).await;
    assert_eq!(r.result, proto::FetchResult::NotFound);
    assert_eq!(r.detail.lyrics.unwrap().text, "[00:02.00]timed");
}

#[tokio::test]
async fn fetch_lyrics_other_duration_needs_sync_until_marked() {
    let mut f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    // the fallback needs a known artist (S1)
    let _: proto::SongEdit = f
        .ok("library.update_song", json!({"id": a, "artist": "Band"}))
        .await;
    // `get` misses; search only has a synced hit for a longer (video) version
    f.lrclib.reply_search_only(
        json!({"duration": 95.0, "syncedLyrics": "[00:20.00]la", "instrumental": false}),
    );
    let r = f.fetch(a).await;
    assert_eq!(r.result, proto::FetchResult::Found);
    let l = r.detail.lyrics.unwrap();
    assert!(l.needs_sync);
    assert_eq!(l.format, proto::LyricsFormat::Lrc);
    f.drain();

    let d: SongDetail = f.ok("library.mark_lyrics_synced", json!({"id": a})).await;
    let l = d.lyrics.unwrap();
    assert_eq!(
        (l.needs_sync, l.source),
        (false, proto::LyricsSource::Lrclib)
    );
    assert_eq!(f.next_event().await, Event::SongUpdated(d.song.clone()));
    // already synced: same reply, no event
    let _: SongDetail = f.ok("library.mark_lyrics_synced", json!({"id": a})).await;
    assert!(f.drain().is_empty());
}

#[tokio::test]
async fn play_stats_sort_filter_and_reset() {
    let mut f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b, c) = (
        f.id("a.wav").await,
        f.id("b.wav").await,
        f.id("c.wav").await,
    );
    // A counted play from the player becomes `song_updated` with the new counts.
    let song =
        f.d.lib(move |lib| record_play(lib, SongId(b)))
            .await
            .unwrap();
    assert_eq!(song.play_count, 1);
    assert!(song.last_played.is_some());
    f.d.lib(move |lib| {
        lib.record_play_at(SongId(a), 100)?;
        lib.record_play_at(SongId(c), 50)?;
        lib.record_play_at(SongId(c), 60)
    })
    .await
    .unwrap();

    let ids = |p: SongPage| p.songs.iter().map(|s| s.id).collect::<Vec<_>>();
    let page: SongPage = f.ok("library.songs", json!({"sort": "recent"})).await;
    assert_eq!(ids(page), [b, a, c]);
    let page: SongPage = f.ok("library.songs", json!({"sort": "most_played"})).await;
    assert_eq!(page.songs[0].play_count, 2);
    assert_eq!(ids(page), [c, b, a]);
    assert_eq!(
        Method::from_parts("library.songs", json!({"sort": "loudest"}))
            .unwrap_err()
            .code,
        ErrorCode::InvalidParams
    );

    let s: proto::Song = f.ok("library.reset_plays", json!({"id": c})).await;
    assert_eq!((s.play_count, s.last_played), (0, None));
    assert_eq!(f.next_event().await, Event::SongUpdated(s.clone()));
    // nothing to reset: same reply, no event
    let again: proto::Song = f.ok("library.reset_plays", json!({"id": c})).await;
    assert_eq!(again, s);
    assert!(f.drain().is_empty());
    let page: SongPage = f.ok("library.songs", json!({"played": false})).await;
    assert_eq!(ids(page), [c]);
    let page: SongPage = f.ok("library.songs", json!({"played": true})).await;
    assert_eq!(page.total, 2);
    assert_eq!(
        f.code("library.reset_plays", json!({"id": 999})).await,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn mark_lyrics_synced_errors() {
    let f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    assert_eq!(
        f.code("library.mark_lyrics_synced", json!({"id": a})).await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code("library.mark_lyrics_synced", json!({"id": 999}))
            .await,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn fetch_lyrics_failure_stores_nothing() {
    let f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    for status in [500, 429] {
        f.lrclib.reply(status, json!({}));
        assert_eq!(
            f.code("library.fetch_lyrics", json!({"id": a})).await,
            ErrorCode::ProviderFailed
        );
    }
    assert_eq!(f.check(a).await, None);
    assert_eq!(
        f.code("library.fetch_lyrics", json!({"id": 999})).await,
        ErrorCode::NotFound
    );
}

// ---- lyrics auto-fetch (L5) ----

impl Fixture {
    /// Makes `id` the current song (`track_changed`).
    async fn play_now(&self, id: i64) {
        let _: Queue = self
            .ok("queue.add", json!({"songs": [id], "position": "now"}))
            .await;
    }

    /// Waits until `id` has a check row. The worker is serial, so every song requested
    /// before `id` is done too.
    async fn wait_check(&self, id: i64) -> yamp_library::LyricsCheck {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(c) = self.check(id).await {
                return c;
            }
            assert!(tokio::time::Instant::now() < deadline, "no check for {id}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn wait_hits(&self, n: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while self.lrclib.hits() < n {
            assert!(tokio::time::Instant::now() < deadline, "no request");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn auto_fetch_runs_once_on_first_play() {
    let mut f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b, c) = (
        f.id("a.wav").await,
        f.id("b.wav").await,
        f.id("c.wav").await,
    );
    let _: SongDetail = f
        .ok("library.set_lyrics", json!({"id": b, "text": "mine"}))
        .await;
    f.drain();
    f.lrclib.reply(200, record(None, Some("[00:01.00]la")));
    f.play_now(a).await;
    match f.next_event().await {
        Event::SongUpdated(s) => assert_eq!(s.id, a),
        ev => panic!("unexpected {ev:?}"),
    }
    assert_eq!(f.wait_check(a).await, yamp_library::LyricsCheck::Found);
    let detail: SongDetail = f.ok("library.song", json!({"id": a})).await;
    assert_eq!(detail.lyrics.unwrap().source, proto::LyricsSource::Lrclib);
    let hits = f.lrclib.hits();

    // a again (lyrics + check) and b (user lyrics): no request
    f.play_now(a).await;
    f.play_now(b).await;
    f.lrclib.reply(404, json!({}));
    f.play_now(c).await;
    assert_eq!(f.wait_check(c).await, yamp_library::LyricsCheck::NotFound);
    assert_eq!(
        f.lrclib.hits(),
        hits + 1,
        "only c's search (no artist: search only)"
    );
    assert_eq!(f.check(b).await, None);
    assert!(f.drain().is_empty(), "no song_updated for a miss");
}

#[tokio::test]
async fn auto_fetch_error_is_retried_on_next_play() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    f.lrclib.reply(500, json!({}));
    f.play_now(a).await;
    f.wait_hits(1).await;
    // b's answer proves a's failed lookup is finished
    f.lrclib.reply(404, json!({}));
    f.play_now(b).await;
    f.wait_check(b).await;
    assert_eq!(f.check(a).await, None, "nothing stored on failure");

    f.drain();
    f.lrclib.reply(200, record(Some("words"), None));
    f.play_now(a).await;
    assert_eq!(f.wait_check(a).await, yamp_library::LyricsCheck::Found);
    match f.next_event().await {
        Event::SongUpdated(s) => assert_eq!(s.id, a),
        ev => panic!("unexpected {ev:?}"),
    }
}

#[tokio::test]
async fn auto_fetch_off_sends_nothing() {
    let f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    let s: Settings = f
        .ok("settings.set", json!({"lyrics_auto_fetch": false}))
        .await;
    assert!(!s.lyrics_auto_fetch);
    f.lrclib.reply(200, record(None, Some("[00:01.00]la")));
    f.play_now(a).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.lrclib.hits(), 0);
    assert_eq!(f.check(a).await, None);
    // manual fetch still works
    assert_eq!(f.fetch(a).await.result, proto::FetchResult::Found);
}

#[tokio::test]
async fn provider_update_method() {
    let mut f = fixture(&[]).await;
    assert_eq!(
        f.code("providers.update", json!({"name": "nope"})).await,
        ErrorCode::NotFound
    );
    let info: proto::ProviderInfo = f.ok("providers.update", json!({"name": "fake"})).await;
    assert!(info.update.unwrap().running);
    // Started → … → finished (update cleared).
    loop {
        if let Push::Event(Event::ProviderChanged(p)) = f.next_push().await
            && p.update.is_none()
        {
            assert_eq!(p.name, "fake");
            break;
        }
    }
}

// ---- equalizer ----

fn eq_curve(gain: f32) -> Value {
    let mut c = proto::EqCurve::default();
    c.bands[0].gain_db = gain;
    serde_json::to_value(c).unwrap()
}

impl Fixture {
    /// The next `eq_changed` event.
    async fn eq_event(&mut self) -> proto::EqState {
        loop {
            if let Push::Event(Event::EqChanged(state)) = self.next_push().await {
                return *state;
            }
        }
    }

    /// Waits for an `eq_changed` event matching `pred`.
    async fn eq_until(&mut self, pred: impl Fn(&proto::EqState) -> bool) -> proto::EqState {
        loop {
            let state = self.eq_event().await;
            if pred(&state) {
                return state;
            }
        }
    }
}

fn targets(state: &proto::EqState) -> Vec<proto::EqTarget> {
    state.profiles.iter().map(|p| p.target.clone()).collect()
}

fn tag(t: &str) -> proto::EqTarget {
    proto::EqTarget::Tag { tag: t.into() }
}

#[tokio::test]
async fn eq_methods_store_validate_and_report() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let a = f.id("a.wav").await;
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.presets.len(), yamp_library::EQ_PRESETS.len());
    assert!(state.presets.iter().all(|p| !p.overridden));
    assert_eq!(
        proto::EqState {
            presets: vec![],
            ..state.clone()
        },
        proto::EqState {
            // The default `[audio] reserve_db` (spec 045).
            headroom_db: -6.0,
            ..proto::EqState::default()
        }
    );
    let snap = f.d.snapshot().await.unwrap();
    assert_eq!(snap.eq, state);

    let state: proto::EqState = f
        .ok(
            "eq.save",
            json!({"target": {"kind": "tag", "tag": " Dance "}, "curve": eq_curve(3.0)}),
        )
        .await;
    assert_eq!(targets(&state), [proto::EqTarget::Default, tag("dance")]);
    assert_eq!(state.profiles[1].curve.bands[0].gain_db, 3.0);
    assert_eq!(f.eq_until(|s| s.profiles.len() == 2).await, state);

    f.ok::<Value>(
        "eq.save",
        json!({"target": {"kind": "tag", "tag": "rock"}, "curve": eq_curve(1.0)}),
    )
    .await;
    let state: proto::EqState = f
        .ok(
            "eq.save",
            json!({"target": {"kind": "song", "id": a}, "curve": eq_curve(-2.0)}),
        )
        .await;
    assert_eq!(
        targets(&state),
        [
            proto::EqTarget::Default,
            tag("dance"),
            tag("rock"),
            proto::EqTarget::Song { id: a }
        ]
    );
    assert_eq!(state.profiles[3].song.as_ref().unwrap().id, a);
    assert!(state.profiles[..3].iter().all(|p| p.song.is_none()));

    let state: proto::EqState = f.ok("eq.reorder", json!({"tags": ["rock", "Dance"]})).await;
    assert_eq!(targets(&state)[1..3], [tag("rock"), tag("dance")]);
    let state: proto::EqState = f.ok("eq.set", json!({"enabled": false})).await;
    assert_eq!((state.enabled, state.loudness), (false, false));
    let state: proto::EqState = f.ok("eq.set", json!({"loudness": true})).await;
    assert_eq!((state.enabled, state.loudness), (false, true));
    let state: proto::EqState = f
        .ok("eq.delete", json!({"target": {"kind": "song", "id": a}}))
        .await;
    assert_eq!(state.profiles.len(), 3);

    // Errors.
    let bad = |c: Value| json!({"target": {"kind": "default"}, "curve": c});
    let mut loud = eq_curve(0.0);
    loud["bands"][2]["gain_db"] = json!(12.5);
    let mut odd = eq_curve(0.0);
    odd["preamp_db"] = json!(0.3);
    let mut low_q = eq_curve(0.0);
    low_q["bands"][9]["q"] = json!(0.1);
    for c in [loud, odd, low_q] {
        assert_eq!(f.code("eq.save", bad(c)).await, ErrorCode::InvalidParams);
    }
    let mut short = eq_curve(0.0);
    short["bands"].as_array_mut().unwrap().pop();
    assert!(Method::from_parts("eq.save", bad(short)).is_err());
    assert_eq!(
        f.code(
            "eq.save",
            json!({"target": {"kind": "song", "id": 999}, "curve": eq_curve(0.0)})
        )
        .await,
        ErrorCode::NotFound
    );
    assert_eq!(
        f.code(
            "eq.save",
            json!({"target": {"kind": "tag", "tag": "a,b"}, "curve": eq_curve(0.0)})
        )
        .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("eq.delete", json!({"target": {"kind": "default"}}))
            .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code(
            "eq.delete",
            json!({"target": {"kind": "tag", "tag": "none"}})
        )
        .await,
        ErrorCode::NotFound
    );
    for tags in [
        json!(["rock"]),
        json!(["rock", "rock"]),
        json!(["rock", "dance", "x"]),
    ] {
        assert_eq!(
            f.code("eq.reorder", json!({"tags": tags})).await,
            ErrorCode::InvalidParams
        );
    }
    // Over REST (no connection) a preview is refused, a bad curve first.
    assert_eq!(
        f.code("eq.preview", json!({"curve": eq_curve(0.0)})).await,
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        f.code("eq.preview", json!({"curve": bad(json!(null))["curve"]}))
            .await,
        ErrorCode::InvalidRequest
    );
}

#[tokio::test]
async fn eq_active_follows_tracks_tags_and_deletes() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    f.ok::<Value>("library.set_tags", json!({"id": b, "tags": ["rock"]}))
        .await;
    f.ok::<Value>(
        "eq.save",
        json!({"target": {"kind": "tag", "tag": "rock"}, "curve": eq_curve(2.0)}),
    )
    .await;
    f.ok::<Value>(
        "eq.save",
        json!({"target": {"kind": "tag", "tag": "dance"}, "curve": eq_curve(4.0)}),
    )
    .await;
    f.ok::<Value>("queue.add", json!({"songs": [a, b]})).await;
    // `a` has no tag profile: the default.
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.active, proto::EqTarget::Default);

    f.ok::<Value>("player.next", Value::Null).await;
    f.eq_until(|s| s.active == tag("rock")).await;

    // Tagging the playing song with a higher-priority profile switches to it.
    f.ok::<Value>("eq.reorder", json!({"tags": ["dance", "rock"]}))
        .await;
    f.ok::<Value>("library.add_tag", json!({"id": b, "tag": "dance"}))
        .await;
    f.eq_until(|s| s.active == tag("dance")).await;

    // A song profile wins; deleting the song's profile falls back.
    f.ok::<Value>(
        "eq.save",
        json!({"target": {"kind": "song", "id": b}, "curve": eq_curve(1.0)}),
    )
    .await;
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.active, proto::EqTarget::Song { id: b });
    f.ok::<Value>("eq.delete", json!({"target": {"kind": "song", "id": b}}))
        .await;
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.active, tag("dance"));

    // Stopping unloads: default again.
    f.ok::<Value>("player.stop", Value::Null).await;
    f.eq_until(|s| s.active == proto::EqTarget::Default).await;

    // Deleting a song with a profile updates the list.
    f.ok::<Value>(
        "eq.save",
        json!({"target": {"kind": "song", "id": a}, "curve": eq_curve(1.0)}),
    )
    .await;
    f.ok::<Value>("library.delete_songs", json!({"ids": [a]}))
        .await;
    let state = f.eq_until(|s| s.profiles.len() == 3).await;
    assert!(!targets(&state).contains(&proto::EqTarget::Song { id: a }));
}

#[tokio::test]
async fn eq_genre_presets_follow_genre_overrides_and_switch() {
    let mut f = fixture(&["a.wav"]).await;
    let a = f.id("a.wav").await;
    let dance = proto::EqTarget::Genre {
        genre: "dance".into(),
    };
    f.ok::<Value>("queue.add", json!({"songs": [a]})).await;
    f.eq_until(|s| s.active == proto::EqTarget::Default).await;

    // A genre edit of the loaded song picks the preset.
    f.ok::<Value>(
        "library.update_song",
        json!({"id": a, "genre": "Italo Dance"}),
    )
    .await;
    f.eq_until(|s| s.active == dance).await;

    // A tag profile named like the preset replaces it.
    let state: proto::EqState = f
        .ok(
            "eq.save",
            json!({"target": {"kind": "tag", "tag": "dance"}, "curve": eq_curve(2.0)}),
        )
        .await;
    assert_eq!(state.active, tag("dance"));
    let p = state.presets.iter().find(|p| p.genre == "dance").unwrap();
    assert!(p.overridden);
    f.ok::<Value>(
        "eq.delete",
        json!({"target": {"kind": "tag", "tag": "dance"}}),
    )
    .await;
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.active, dance);

    // The switch.
    let state: proto::EqState = f.ok("eq.set", json!({"genre_presets": false})).await;
    assert!(!state.genre_presets);
    assert_eq!(state.active, proto::EqTarget::Default);

    // Presets are read-only.
    let genre = json!({"kind": "genre", "genre": "dance"});
    assert_eq!(
        f.code("eq.save", json!({"target": genre, "curve": eq_curve(0.0)}))
            .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("eq.delete", json!({"target": genre})).await,
        ErrorCode::InvalidParams
    );
}

#[tokio::test]
async fn eq_loudness_headroom_follows_the_volume() {
    let mut f = fixture(&["a.wav"]).await;
    f.ok::<Value>("player.volume", json!({"volume": 100})).await;
    f.ok::<Value>("eq.set", json!({"loudness": true})).await;
    // Flat at 100 %: just the default 6 dB reserve (spec 045).
    let state: proto::EqState = f.ok("eq.get", Value::Null).await;
    assert_eq!(state.headroom_db, -6.0);
    // At 20 % the loudness shelves boost more than the reserve holds.
    f.ok::<Value>("player.volume", json!({"volume": 20})).await;
    let state = f.eq_until(|s| s.headroom_db < -6.0).await;
    assert!(state.loudness);
    f.ok::<Value>("player.volume", json!({"volume": 100})).await;
    f.eq_until(|s| s.headroom_db == -6.0).await;
}

#[tokio::test]
async fn eq_preview_lifetime() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    let curve = || serde_json::from_value::<proto::EqCurve>(eq_curve(6.0)).unwrap();
    f.ok::<Value>("queue.add", json!({"songs": [a, b]})).await;

    // Connection 1 starts it, connection 2 takes it over: 1 closing doesn't end it.
    assert!(f.d.eq_preview(1, Some(curve())).await.unwrap().preview);
    assert!(f.d.eq_preview(2, Some(curve())).await.unwrap().preview);
    f.d.eq_connection_closed(1).await;
    assert!(f.ok::<proto::EqState>("eq.get", Value::Null).await.preview);
    f.d.eq_connection_closed(2).await;
    assert!(!f.ok::<proto::EqState>("eq.get", Value::Null).await.preview);

    // `null` ends it.
    f.d.eq_preview(1, Some(curve())).await.unwrap();
    assert!(!f.d.eq_preview(3, None).await.unwrap().preview);

    // A save ends it.
    f.d.eq_preview(1, Some(curve())).await.unwrap();
    let state: proto::EqState = f
        .ok(
            "eq.save",
            json!({"target": {"kind": "default"}, "curve": eq_curve(1.0)}),
        )
        .await;
    assert!(!state.preview);

    // A track change ends it, with an event.
    f.d.eq_preview(1, Some(curve())).await.unwrap();
    f.eq_until(|s| s.preview).await;
    f.ok::<Value>("player.next", Value::Null).await;
    f.eq_until(|s| !s.preview).await;

    // A bad curve is refused and changes nothing.
    let mut bad = curve();
    bad.bands[0].q = 9.0;
    assert_eq!(
        f.d.eq_preview(1, Some(bad)).await.unwrap_err().code,
        ErrorCode::InvalidParams
    );
    assert!(!f.ok::<proto::EqState>("eq.get", Value::Null).await.preview);
}

// ---- recorder (spec 047) ----

impl Fixture {
    /// The next recorder event (others skipped).
    async fn recorder_event(&mut self) -> proto::Event {
        loop {
            if let Push::Event(
                ev @ (proto::Event::RecorderState(_) | proto::Event::RecorderLevel { .. }),
            ) = self.next_push().await
            {
                return ev;
            }
        }
    }
}

#[tokio::test]
async fn recorder_record_edit_delete() {
    let mut f = fixture(&[]).await;
    let sources: Vec<proto::RecorderSource> = f.ok("recorder.sources", Value::Null).await;
    assert_eq!(sources.len(), 2);
    assert!(sources[0].default && sources[0].kind == proto::RecorderSourceKind::Loopback);
    assert!(!sources[1].default);
    let snap = f.d.snapshot().await.unwrap();
    assert_eq!(snap.recorder.state, proto::RecorderState::Idle);

    assert_eq!(
        f.code("recorder.start", json!({"source": "nope"})).await,
        ErrorCode::NoSuchSource
    );
    assert_eq!(
        f.code("recorder.stop", Value::Null).await,
        ErrorCode::NotRecording
    );

    // Recording from the mic remembers it as the default.
    let st: proto::RecorderStatus = f.ok("recorder.start", json!({"source": "fake:mic"})).await;
    assert_eq!(st.state, proto::RecorderState::Recording);
    let id = st.session_id.clone().unwrap();
    match f.recorder_event().await {
        proto::Event::RecorderState(s) => assert_eq!(s.state, proto::RecorderState::Recording),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        f.d.settings().config().recorder.source.as_deref(),
        Some("fake:mic")
    );
    assert_eq!(
        f.code("recorder.start", Value::Null).await,
        ErrorCode::AlreadyRecording
    );
    assert_eq!(
        f.code("recorder.delete", json!({"id": id})).await,
        ErrorCode::SessionBusy
    );
    assert_eq!(
        f.code("recorder.update", json!({"id": id, "name": "x"}))
            .await,
        ErrorCode::SessionBusy
    );
    assert_eq!(
        f.code("recorder.detect_gaps", json!({"id": id})).await,
        ErrorCode::SessionBusy
    );

    // 2 s at 1 kHz stereo, full scale on the left.
    f.capture.push(&[1.0, 0.1].repeat(2000));
    let level = loop {
        if let proto::Event::RecorderLevel { left, right, .. } = f.recorder_event().await {
            break (left, right);
        }
    };
    assert_eq!(level.0, 255);
    assert!(level.1 > 100 && level.1 < 255, "{level:?}");
    let snap = f.d.snapshot().await.unwrap();
    assert_eq!(snap.recorder.state, proto::RecorderState::Recording);
    assert_eq!(snap.recorder.elapsed_ms, 2000);

    // The live waveform and session.
    let w: proto::Waveform = f
        .ok("recorder.waveform", json!({"id": id, "buckets": 4}))
        .await;
    assert_eq!((w.duration_ms, w.channels.len()), (2000, 2));
    assert_eq!(w.channels[0].max, [255; 4]);
    let list: Vec<proto::RecordingSession> = f.ok("recorder.sessions", Value::Null).await;
    assert_eq!(list[0].duration_ms, 2000);
    assert_eq!(list[0].state, proto::RecordingState::Recording);

    let p: proto::RecorderStatus = f.ok("recorder.pause", Value::Null).await;
    assert_eq!(p.state, proto::RecorderState::Paused);
    let p: proto::RecorderStatus = f.ok("recorder.resume", Value::Null).await;
    assert_eq!(p.state, proto::RecorderState::Recording);

    let s: proto::RecordingSession = f.ok("recorder.stop", Value::Null).await;
    assert_eq!(s.id, id);
    assert_eq!(s.state, proto::RecordingState::Stopped);
    assert_eq!(s.duration_ms, 2000);
    assert_eq!(s.source_name, "Mic");
    assert_eq!(s.segments.len(), 1);
    let st: proto::RecorderStatus = f.ok("recorder.status", Value::Null).await;
    assert_eq!(st.state, proto::RecorderState::Idle);
    assert_eq!(st.session_id.as_deref(), Some(id.as_str()));

    // The default is now the saved mic.
    let sources: Vec<proto::RecorderSource> = f.ok("recorder.sources", Value::Null).await;
    assert!(sources.iter().find(|s| s.id == "fake:mic").unwrap().default);

    // Edit.
    let s: proto::RecordingSession = f
        .ok(
            "recorder.update",
            json!({"id": id, "name": " Radio ", "shared": {"artist": "DJ", "album": " "},
                   "segments": [{"start_ms": 0, "end_ms": 900, "title": "A"},
                                {"start_ms": 1200, "end_ms": 2000,
                                 "overrides": {"tags": ["live", ""]}}]}),
        )
        .await;
    assert_eq!(s.name, "Radio");
    assert_eq!(s.shared.artist.as_deref(), Some("DJ"));
    assert_eq!(s.shared.album, None);
    assert_eq!(s.segments.len(), 2);
    assert_eq!(s.segments[1].overrides.tags, ["live"]);
    let again: proto::RecordingSession = f.ok("recorder.session", json!({"id": id})).await;
    assert_eq!(again, s);
    for bad in [
        json!([{"start_ms": 5, "end_ms": 5}]),
        json!([{"start_ms": 0, "end_ms": 2001}]),
        json!([{"start_ms": 0, "end_ms": 900}, {"start_ms": 800, "end_ms": 1000}]),
    ] {
        assert_eq!(
            f.code("recorder.update", json!({"id": id, "segments": bad}))
                .await,
            ErrorCode::InvalidParams
        );
    }
    assert_eq!(
        f.code("recorder.update", json!({"id": id, "name": " "}))
            .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("recorder.waveform", json!({"id": id, "buckets": 0}))
            .await,
        ErrorCode::InvalidParams
    );
    // Gaps: 2 s of a steady tone, no gap; bad params.
    let gaps: Vec<proto::Segment> = f.ok("recorder.detect_gaps", json!({"id": id})).await;
    assert_eq!(
        gaps.iter()
            .map(|g| (g.start_ms, g.end_ms))
            .collect::<Vec<_>>(),
        [(0, 2000)]
    );
    for bad in [
        json!({"id": id, "threshold_db": 3.0}),
        json!({"id": id, "min_gap_ms": 0}),
    ] {
        assert_eq!(
            f.code("recorder.detect_gaps", bad).await,
            ErrorCode::InvalidParams
        );
    }
    assert_eq!(
        f.code("recorder.session", json!({"id": "../x"})).await,
        ErrorCode::NotFound
    );

    f.ok::<Value>("recorder.delete", json!({"id": id})).await;
    let list: Vec<proto::RecordingSession> = f.ok("recorder.sessions", Value::Null).await;
    assert!(list.is_empty());
    assert_eq!(
        f.code("recorder.delete", json!({"id": id})).await,
        ErrorCode::NotFound
    );
}

impl Fixture {
    /// Save events until `recorder_saved`: the progress `(done, total)` seen, then the end.
    async fn save_events(&mut self) -> (Vec<(u32, u32)>, Vec<i64>, Option<String>) {
        let mut progress = Vec::new();
        loop {
            match self.next_push().await {
                Push::Event(proto::Event::RecorderSaveProgress { done, total, .. }) => {
                    progress.push((done, total));
                }
                Push::Event(proto::Event::RecorderSaved {
                    song_ids, error, ..
                }) => return (progress, song_ids, error),
                _ => {}
            }
        }
    }

    /// Records `ms` of a 1 kHz-rate tone from the fake mic and stops; returns the id.
    async fn record(&mut self, ms: usize) -> String {
        let st: proto::RecorderStatus = self.ok("recorder.start", json!({})).await;
        self.capture.push(&[0.5, -0.5].repeat(ms));
        let s: proto::RecordingSession = self.ok("recorder.stop", Value::Null).await;
        assert_eq!(s.duration_ms, ms as u64);
        st.session_id.unwrap()
    }
}

#[tokio::test]
async fn recorder_save_to_the_library() {
    let mut f = fixture(&[]).await;
    let id = f.record(2000).await;
    f.ok::<Value>(
        "recorder.update",
        json!({"id": id, "shared": {"artist": "DJ", "album": "Show", "tags": ["radio"]},
               "segments": [{"start_ms": 0, "end_ms": 900},
                            {"start_ms": 1000, "end_ms": 2000, "title": "Two",
                             "overrides": {"tags": ["live"]}}]}),
    )
    .await;

    f.ok::<Value>("recorder.save", json!({"id": id})).await;
    let (progress, song_ids, error) = f.save_events().await;
    assert_eq!(error, None);
    assert_eq!(progress, [(0, 2), (1, 2), (2, 2)]);
    assert_eq!(song_ids.len(), 2);
    let dir = f.music().join("recordings/DJ/Show");
    assert!(dir.join("01 Track 1.flac").is_file());
    assert!(dir.join("02 Two.flac").is_file());
    let two: proto::SongDetail = f.ok("library.song", json!({"id": song_ids[1]})).await;
    assert_eq!(two.song.title, "Two");
    assert_eq!(two.song.artist.as_deref(), Some("DJ"));
    assert_eq!(two.song.tags, ["live", "radio"]);
    assert_eq!(two.song.path, "recordings/DJ/Show/02 Two.flac");
    let s: proto::RecordingSession = f.ok("recorder.session", json!({"id": id})).await;
    assert!(s.saved);

    // Saving again writes new files next to the first ones.
    f.ok::<Value>("recorder.save", json!({"id": id})).await;
    let (_, again, error) = f.save_events().await;
    assert_eq!((again.len(), error), (2, None));
    assert!(dir.join("02 Two (2).flac").is_file());
}

#[tokio::test]
async fn recorder_save_errors() {
    let mut f = fixture(&[]).await;
    let st: proto::RecorderStatus = f.ok("recorder.start", json!({})).await;
    let busy = st.session_id.unwrap();
    assert_eq!(
        f.code("recorder.save", json!({"id": busy})).await,
        ErrorCode::SessionBusy
    );
    f.capture.push(&[0.5, -0.5].repeat(1000));
    f.ok::<Value>("recorder.stop", Value::Null).await;
    assert_eq!(
        f.code("recorder.save", json!({"id": "nope"})).await,
        ErrorCode::NotFound
    );
    f.ok::<Value>("recorder.update", json!({"id": busy, "segments": []}))
        .await;
    assert_eq!(
        f.code("recorder.save", json!({"id": busy})).await,
        ErrorCode::InvalidParams
    );

    // The second segment fails (its audio is gone): the first file stays and is added.
    let id = f.record(2000).await;
    f.ok::<Value>(
        "recorder.update",
        json!({"id": id, "segments": [{"start_ms": 0, "end_ms": 900, "title": "A"},
                                      {"start_ms": 1000, "end_ms": 2000, "title": "B"}]}),
    )
    .await;
    let wav = f.dir.path().join("recordings").join(&id).join("audio.wav");
    let len = std::fs::metadata(&wav).unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&wav)
        .unwrap()
        .set_len(len / 3)
        .unwrap();
    f.ok::<Value>("recorder.save", json!({"id": id})).await;
    let (progress, song_ids, error) = f.save_events().await;
    let error = error.unwrap();
    assert!(error.starts_with("segment 2 \"B\""), "{error}");
    assert_eq!(progress, [(0, 2), (1, 2)]);
    assert_eq!(song_ids.len(), 1);
    let s: proto::RecordingSession = f.ok("recorder.session", json!({"id": id})).await;
    assert!(!s.saved);
    // Not busy any more.
    f.ok::<Value>("recorder.delete", json!({"id": id})).await;
}

impl Fixture {
    /// `recorder_preview` positions until the `null` that ends it.
    async fn preview_events(&mut self) -> Vec<Option<u64>> {
        let mut seen = Vec::new();
        loop {
            if let Push::Event(Event::RecorderPreview { position_ms }) = self.next_push().await {
                seen.push(position_ms);
                if position_ms.is_none() {
                    return seen;
                }
            }
        }
    }
}

#[tokio::test]
async fn recorder_preview_pauses_and_restores_the_queue_track() {
    let mut f = fixture(&["a.wav"]).await;
    let id = f.record(2000).await;
    f.ok::<Status>("player.play", json!({})).await;
    f.ok::<Status>("player.seek", json!({"position_ms": 5000}))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    f.ok::<Value>(
        "recorder.preview",
        json!({"id": id, "from_ms": 500, "to_ms": 900}),
    )
    .await;
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Paused);
    let resume = s.position_ms;
    let seen = f.preview_events().await;
    assert_eq!(seen.first(), Some(&Some(500)));
    // The engine applies the seek back on its own thread.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!((s.state, s.position_ms), (PlaybackState::Paused, resume));

    // Stopped by preview_stop, then by any player command.
    f.ok::<Value>("recorder.preview", json!({"id": id})).await;
    f.ok::<Value>("recorder.preview_stop", json!({})).await;
    assert_eq!(f.preview_events().await.last(), Some(&None));
    f.ok::<Value>("recorder.preview", json!({"id": id})).await;
    let s: Status = f.ok("player.play", json!({})).await;
    assert_eq!(s.state, PlaybackState::Playing);
    assert_eq!(f.preview_events().await.last(), Some(&None));

    // Deleting the session ends its preview.
    f.ok::<Value>("recorder.preview", json!({"id": id})).await;
    f.ok::<Value>("recorder.delete", json!({"id": id})).await;
    assert_eq!(f.preview_events().await.last(), Some(&None));
}

#[tokio::test]
async fn recorder_preview_errors() {
    let mut f = fixture(&[]).await;
    let id = f.record(1000).await;
    for (params, code) in [
        (json!({"id": "nope"}), ErrorCode::NotFound),
        (json!({"id": id, "from_ms": 1000}), ErrorCode::InvalidParams),
        (
            json!({"id": id, "from_ms": 500, "to_ms": 500}),
            ErrorCode::InvalidParams,
        ),
    ] {
        assert_eq!(f.code("recorder.preview", params).await, code);
    }

    // Starting a recording ends the preview; previewing while recording is refused.
    f.ok::<Value>("recorder.preview", json!({"id": id})).await;
    let st: proto::RecorderStatus = f.ok("recorder.start", json!({})).await;
    assert_eq!(f.preview_events().await.last(), Some(&None));
    assert_eq!(
        f.code("recorder.preview", json!({"id": id})).await,
        ErrorCode::AlreadyRecording
    );
    let busy = st.session_id.unwrap();
    f.capture.push(&[0.5, -0.5].repeat(100));
    f.ok::<Value>("recorder.stop", Value::Null).await;
    f.ok::<Value>("recorder.preview_stop", json!({})).await;
    f.ok::<Value>("recorder.preview", json!({"id": busy})).await;
}

// ---- playlists (spec 050) ----

impl Fixture {
    /// Skips pushes until one matches `pred`.
    async fn wait_for(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        loop {
            if let Push::Event(ev) = self.next_push().await
                && pred(&ev)
            {
                return ev;
            }
        }
    }

    async fn link(&self) -> Option<proto::QueueLink> {
        self.ok::<Queue>("queue.get", Value::Null).await.playlist
    }
}

fn queue_ids(q: &Queue) -> Vec<i64> {
    q.songs.iter().map(|s| s.id).collect()
}

fn link(id: i64, name: &str, dirty: bool) -> Option<proto::QueueLink> {
    Some(proto::QueueLink {
        id,
        name: name.into(),
        dirty,
    })
}

#[tokio::test]
async fn playlist_methods_and_errors() {
    let f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    // Empty queue; unlinked save.
    assert_eq!(
        f.code("playlists.save", json!({"name": "x"})).await,
        ErrorCode::InvalidParams
    );
    f.ok::<Value>("queue.add", json!({"songs": [a, b, a]}))
        .await;
    assert_eq!(
        f.code("playlists.save", json!({})).await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code("playlists.save", json!({"name": "  "})).await,
        ErrorCode::InvalidParams
    );

    let mix: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": " Mix "})).await;
    assert_eq!((mix.name.as_str(), mix.songs), ("Mix", 3));
    assert!(mix.updated_ms > 0);
    let other: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "Alpha"})).await;
    assert_eq!(
        f.code("playlists.save", json!({"name": "mix"})).await,
        ErrorCode::NameTaken
    );

    let list: Vec<proto::PlaylistInfo> = f.ok("playlists.list", Value::Null).await;
    assert_eq!(
        list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Alpha", "Mix"]
    );
    let p: proto::Playlist = f.ok("playlists.get", json!({"id": mix.id})).await;
    assert_eq!(p.info, mix);
    assert_eq!(
        p.songs.iter().map(|s| s.id).collect::<Vec<_>>(),
        vec![a, b, a]
    );

    let renamed: proto::PlaylistInfo = f
        .ok("playlists.rename", json!({"id": mix.id, "name": "Party"}))
        .await;
    assert_eq!(renamed.name, "Party");
    assert_eq!(
        f.code("playlists.rename", json!({"id": mix.id, "name": "ALPHA"}))
            .await,
        ErrorCode::NameTaken
    );
    f.ok::<Value>("playlists.delete", json!({"id": other.id}))
        .await;
    let list: Vec<proto::PlaylistInfo> = f.ok("playlists.list", Value::Null).await;
    assert_eq!(list, vec![renamed]);

    let gone = other.id;
    for (m, p) in [
        ("playlists.get", json!({"id": gone})),
        ("playlists.open", json!({"id": gone})),
        ("playlists.append", json!({"id": gone})),
        ("playlists.rename", json!({"id": gone, "name": "z"})),
        ("playlists.delete", json!({"id": gone})),
    ] {
        assert_eq!(f.code(m, p.clone()).await, ErrorCode::NotFound, "{m} {p}");
    }
}

#[tokio::test]
async fn queue_link_lifetime_and_dirty() {
    let f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b, c) = (
        f.id("a.wav").await,
        f.id("b.wav").await,
        f.id("c.wav").await,
    );
    f.ok::<Value>("queue.add", json!({"songs": [a, b]})).await;
    let ab: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "AB"})).await;
    // Save as links the queue.
    assert_eq!(f.link().await, link(ab.id, "AB", false));
    f.ok::<Value>("queue.clear", Value::Null).await;
    assert_eq!(f.link().await, None);
    f.ok::<Value>("queue.add", json!({"songs": [c]})).await;
    let cc: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "C"})).await;

    // Open replaces, links and plays.
    let q: Queue = f.ok("playlists.open", json!({"id": ab.id})).await;
    assert_eq!(queue_ids(&q), vec![a, b]);
    assert_eq!(q.current, Some(0));
    assert_eq!(q.playlist, link(ab.id, "AB", false));
    let s: Status = f.ok("status", Value::Null).await;
    assert_eq!(s.state, PlaybackState::Playing);

    // Edits keep the link; undoing them makes it clean again.
    let q: Queue = f.ok("queue.move", json!({"from": 1, "to": 0})).await;
    assert_eq!(q.playlist, link(ab.id, "AB", true));
    let q: Queue = f.ok("queue.move", json!({"from": 1, "to": 0})).await;
    assert_eq!(q.playlist, link(ab.id, "AB", false));

    // Append keeps the link (now dirty); save overwrites and cleans it.
    let q: Queue = f.ok("playlists.append", json!({"id": cc.id})).await;
    assert_eq!(queue_ids(&q), vec![a, b, c]);
    assert_eq!(q.playlist, link(ab.id, "AB", true));
    let saved: proto::PlaylistInfo = f.ok("playlists.save", json!({})).await;
    assert_eq!((saved.id, saved.songs), (ab.id, 3));
    assert_eq!(f.link().await, link(ab.id, "AB", false));

    // Rename follows; save as re-links.
    f.ok::<Value>("playlists.rename", json!({"id": ab.id, "name": "ABC"}))
        .await;
    assert_eq!(f.link().await, link(ab.id, "ABC", false));
    let copy: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "Copy"})).await;
    assert_eq!(f.link().await, link(copy.id, "Copy", false));

    // Deleting another playlist keeps the link; deleting the linked one drops it.
    f.ok::<Value>("playlists.delete", json!({"id": ab.id}))
        .await;
    assert_eq!(f.link().await, link(copy.id, "Copy", false));
    f.ok::<Value>("playlists.delete", json!({"id": copy.id}))
        .await;
    assert_eq!(f.link().await, None);

    // Opening another playlist moves the link.
    let q: Queue = f.ok("playlists.open", json!({"id": cc.id})).await;
    assert_eq!(q.playlist, link(cc.id, "C", false));
}

#[tokio::test]
async fn playlist_events() {
    let mut f = fixture(&["a.wav", "b.wav"]).await;
    let (a, b) = (f.id("a.wav").await, f.id("b.wav").await);
    f.ok::<Value>("queue.add", json!({"songs": [a, b]})).await;
    let p: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "P"})).await;
    let ev = f
        .wait_for(|e| matches!(e, Event::PlaylistsChanged(_)))
        .await;
    assert_eq!(ev, Event::PlaylistsChanged(vec![p.clone()]));
    f.wait_for(|e| matches!(e, Event::QueueChanged(q) if q.playlist == link(p.id, "P", false)))
        .await;

    // Same songs: the player is silent, the daemon sends the link itself.
    f.ok::<Value>("queue.clear", Value::Null).await;
    f.wait_for(
        |e| matches!(e, Event::QueueChanged(q) if q.songs.is_empty() && q.playlist.is_none()),
    )
    .await;
    f.ok::<Value>("queue.add", json!({"songs": [a, b]})).await;
    f.ok::<Queue>("playlists.open", json!({"id": p.id})).await;
    f.wait_for(|e| matches!(e, Event::QueueChanged(q) if q.playlist == link(p.id, "P", false)))
        .await;

    // An edit is bridged with the dirty link.
    f.ok::<Value>("queue.move", json!({"from": 1, "to": 0}))
        .await;
    f.wait_for(|e| matches!(e, Event::QueueChanged(q) if q.playlist == link(p.id, "P", true)))
        .await;

    let snap = f.d.snapshot().await.unwrap();
    assert_eq!(snap.queue.playlist, link(p.id, "P", true));
    assert_eq!(snap.playlists.len(), 1);

    // Clearing an empty linked queue still announces the unlink.
    f.ok::<Value>("queue.remove", json!({"indices": [0, 1]}))
        .await;
    f.ok::<Value>("queue.clear", Value::Null).await;
    f.wait_for(|e| matches!(e, Event::QueueChanged(q) if q.playlist.is_none()))
        .await;
}

#[tokio::test]
async fn deleting_a_song_updates_playlists_and_the_link() {
    let mut f = fixture(&["a.wav", "b.wav", "c.wav"]).await;
    let (a, b, c) = (
        f.id("a.wav").await,
        f.id("b.wav").await,
        f.id("c.wav").await,
    );
    f.ok::<Value>("queue.add", json!({"songs": [a, b, a]}))
        .await;
    let p: proto::PlaylistInfo = f.ok("playlists.save", json!({"name": "P"})).await;
    f.wait_for(|e| matches!(e, Event::PlaylistsChanged(_)))
        .await;

    f.ok::<Value>("library.delete_songs", json!({"ids": [a]}))
        .await;
    let ev = f
        .wait_for(|e| matches!(e, Event::PlaylistsChanged(_)))
        .await;
    let Event::PlaylistsChanged(list) = ev else {
        unreachable!()
    };
    assert_eq!(list[0].songs, 1);
    // The queue lost the song too, so it still matches the playlist.
    let q: Queue = f.ok("queue.get", Value::Null).await;
    assert_eq!(queue_ids(&q), vec![b]);
    assert_eq!(q.playlist, link(p.id, "P", false));

    // A song in no playlist: no `playlists_changed`.
    f.ok::<Value>("library.delete_songs", json!({"ids": [c]}))
        .await;
    f.wait_for(|e| matches!(e, Event::LibraryChanged {})).await;
    f.ok::<Value>("status", Value::Null).await;
    let rest: Vec<_> = std::iter::from_fn(|| f.events.try_recv().ok()).collect();
    assert!(
        !rest
            .iter()
            .any(|p| matches!(p, Push::Event(Event::PlaylistsChanged(_)))),
        "{rest:?}"
    );
}
