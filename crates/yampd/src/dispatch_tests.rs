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
}

async fn fixture(songs: &[&str]) -> Fixture {
    let TestDaemon { dir, d, lrclib } = daemon(songs).await;
    let events = d.subscribe();
    Fixture {
        dir,
        d,
        events,
        lrclib,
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
async fn player_events_are_bridged_with_songs() {
    let mut f = fixture(&["a.wav"]).await;
    let status: Status = f.ok("player.play", Value::Null).await;
    let song = status.song.unwrap();
    let mut seen = Vec::new();
    while seen.len() < 3 {
        match f.next_push().await {
            Push::Event(Event::Position { .. }) => {}
            Push::Event(ev) => seen.push(ev),
            Push::Resync => panic!("unexpected resync"),
        }
    }
    assert!(seen.contains(&Event::StatusChanged {
        state: PlaybackState::Playing
    }));
    assert!(seen.contains(&Event::QueueChanged(Queue {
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
            source: Some("path".into()),
            ffmpeg: Some(false),
            message: Some("note".into()),
            installable: vec!["ffmpeg".into()],
            ..Default::default()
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
        needs: None,
    };
    let root = std::path::Path::new("/m");
    assert_eq!(job_dto(j.clone(), root).path.as_deref(), Some("dl/a b.m4a"));
    assert_eq!(job_dto(j.clone(), root).needs, None);
    j.path = Some(PathBuf::from("/elsewhere/a.m4a"));
    assert_eq!(
        job_dto(j.clone(), root).path.as_deref(),
        Some("/elsewhere/a.m4a")
    );
    j.state = yamp_provider::JobState::Failed;
    j.needs = Some("ffmpeg".into());
    assert_eq!(job_dto(j, root).needs.as_deref(), Some("ffmpeg"));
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
async fn provider_install_methods() {
    let mut f = fixture(&[]).await;
    assert_eq!(
        f.code(
            "providers.install",
            json!({"name": "fake", "component": "nope"})
        )
        .await,
        ErrorCode::InvalidParams
    );
    assert_eq!(
        f.code(
            "providers.install",
            json!({"name": "nope", "component": "ffmpeg"})
        )
        .await,
        ErrorCode::NotFound
    );
    let info: proto::ProviderInfo = f
        .ok(
            "providers.install",
            json!({"name": "fake", "component": "ffmpeg"}),
        )
        .await;
    let install = info.install.unwrap();
    assert!(install.running);
    assert_eq!(install.component, "ffmpeg");
    // Started → … → finished (install cleared).
    loop {
        if let Push::Event(Event::ProviderChanged(p)) = f.next_push().await
            && p.install.is_none()
        {
            assert_eq!(p.name, "fake");
            break;
        }
    }
    let cancelled: proto::ProviderInfo = f
        .ok("providers.install_cancel", json!({"name": "fake"}))
        .await;
    assert_eq!(cancelled.install, None, "nothing was running");
}
