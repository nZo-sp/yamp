use serde_json::{Value, json};

use crate::*;

fn song(id: SongId) -> Song {
    Song {
        id,
        path: format!("a/{id}.mp3"),
        title: format!("t{id}"),
        artist: Some("ar".into()),
        album: None,
        duration_ms: Some(1000),
        year: None,
        genre: None,
        missing: false,
        tags: vec!["rock".into()],
        play_count: 0,
        last_played: None,
    }
}

fn job(state: DownloadState) -> DownloadJob {
    DownloadJob {
        id: 4,
        provider: "example".into(),
        track: RemoteTrack {
            id: "abc".into(),
            title: "Song".into(),
            uploader: None,
            duration_ms: Some(2000),
            url: None,
        },
        state,
        progress: DownloadProgress {
            percent: Some(50.0),
            ..Default::default()
        },
        path: None,
        error: None,
    }
}

fn status() -> Status {
    Status {
        state: PlaybackState::Playing,
        current: Some(0),
        song: Some(song(1)),
        position_ms: 1500,
        duration_ms: Some(1000),
        volume: 70,
        loop_on: true,
    }
}

/// One sample of every method, in `METHOD_NAMES` order.
fn all_methods() -> Vec<Method> {
    vec![
        Method::Status {},
        Method::Play {
            tags: Some("rock,live".into()),
        },
        Method::PlaySongs { songs: vec![2, 1] },
        Method::Pause {},
        Method::Toggle {},
        Method::Stop {},
        Method::Next {},
        Method::Prev {},
        Method::Seek { position_ms: 5000 },
        Method::Volume { volume: 40 },
        Method::Loop { enabled: None },
        Method::Jump { index: 2 },
        Method::QueueGet {},
        Method::QueueAdd {
            songs: Some(vec![1, 2]),
            tags: None,
            position: EnqueuePosition::Now,
        },
        Method::QueueClear {},
        Method::QueueRemove {
            index: None,
            indices: Some(vec![0, 2]),
        },
        Method::QueueMove { from: 0, to: 3 },
        Method::QueueShuffle {},
        Method::PlaylistsList {},
        Method::PlaylistsGet { id: 3 },
        Method::PlaylistsOpen { id: 3 },
        Method::PlaylistsAppend { id: 3 },
        Method::PlaylistsSave {
            name: Some("Road trip".into()),
        },
        Method::PlaylistsRename {
            id: 3,
            name: "Trip".into(),
        },
        Method::PlaylistsDelete { id: 3 },
        Method::Songs {
            q: Some("x".into()),
            tags: None,
            sort: SongSort::MostPlayed,
            played: Some(false),
            limit: Some(10),
            offset: None,
        },
        Method::Song { id: 3 },
        Method::SetTags {
            id: 3,
            tags: vec!["a".into(), "b".into()],
        },
        Method::AddTag {
            id: 3,
            tag: "a".into(),
        },
        Method::RemoveTag {
            id: 3,
            tag: "a".into(),
        },
        Method::SetLyrics {
            id: 3,
            text: "la".into(),
            format: LyricsFormat::Lrc,
        },
        Method::FetchLyrics { id: 3 },
        Method::MarkLyricsSynced { id: 3 },
        Method::UpdateSong {
            id: 3,
            title: Some("T".into()),
            artist: None,
            album: Some(String::new()),
            year: Some(1997),
            genre: None,
        },
        Method::DeleteSong { id: 3 },
        Method::DeleteSongs { ids: vec![3, 4] },
        Method::ResetPlays { id: 3 },
        Method::Tags {},
        Method::Rescan {},
        Method::SettingsGet {},
        Method::SettingsSet {
            library_path: Some("/m".into()),
            downloads_subdir: None,
            volume: Some(5),
            lyrics_auto_fetch: Some(false),
            output_device: None,
            agent_instruction: None,
            reserve_db: Some(3.0),
            providers: None,
        },
        Method::AudioDevices {},
        Method::AudioSetDevice {
            id: Some("alsa:pipewire".into()),
        },
        Method::Providers {},
        Method::ProviderSearch {
            name: "example".into(),
            q: "song".into(),
            limit: Some(5),
        },
        Method::ProviderUpdate {
            name: "example".into(),
        },
        Method::Downloads {},
        Method::DownloadAdd {
            provider: "example".into(),
            id: "abc".into(),
            enqueue: Some(EnqueuePosition::Next),
        },
        Method::DaemonInfo {},
        Method::DaemonShutdown {},
        Method::SpectrumSubscribe { fps: 20 },
        Method::EqGet {},
        Method::EqSave {
            target: EqTarget::Tag {
                tag: "dance".into(),
            },
            curve: eq_curve(),
        },
        Method::EqDelete {
            target: EqTarget::Song { id: 4 },
        },
        Method::EqReorder {
            tags: vec!["b".into(), "a".into()],
        },
        Method::EqSet {
            enabled: None,
            loudness: Some(true),
            genre_presets: Some(false),
        },
        Method::EqPreview {
            curve: Some(eq_curve()),
        },
        Method::RecorderSources {},
        Method::RecorderStatus {},
        Method::RecorderStart {
            source: Some("pulseaudio:x.monitor".into()),
        },
        Method::RecorderPause {},
        Method::RecorderResume {},
        Method::RecorderStop {},
        Method::RecorderSessions {},
        Method::RecorderSession { id: "a".into() },
        Method::RecorderUpdate {
            id: "a".into(),
            name: Some("Radio".into()),
            segments: Some(vec![segment()]),
            shared: None,
        },
        Method::RecorderWaveform {
            id: "a".into(),
            from_ms: 1000,
            to_ms: None,
            buckets: 80,
        },
        Method::RecorderDetectGaps {
            id: "a".into(),
            threshold_db: Some(-40.5),
            min_gap_ms: None,
        },
        Method::RecorderPreview {
            id: "a".into(),
            from_ms: 1000,
            to_ms: Some(2000),
        },
        Method::RecorderPreviewStop {},
        Method::RecorderSave { id: "a".into() },
        Method::RecorderDelete { id: "a".into() },
    ]
}

fn segment() -> Segment {
    Segment {
        start_ms: 100,
        end_ms: 5000,
        title: Some("Intro".into()),
        overrides: SegmentMeta {
            artist: Some("DJ".into()),
            tags: vec!["live".into()],
            ..SegmentMeta::default()
        },
    }
}

#[test]
fn recorder_wire_format() {
    let m = Method::from_parts("recorder.start", json!({})).unwrap();
    assert_eq!(m, Method::RecorderStart { source: None });
    let m = Method::from_parts("recorder.waveform", json!({"id": "a", "buckets": 4})).unwrap();
    assert_eq!(
        m,
        Method::RecorderWaveform {
            id: "a".into(),
            from_ms: 0,
            to_ms: None,
            buckets: 4
        }
    );
    assert!(Method::from_parts("recorder.waveform", json!({"id": "a"})).is_err());

    assert_eq!(
        serde_json::to_value(segment()).unwrap(),
        json!({"start_ms": 100, "end_ms": 5000, "title": "Intro",
               "overrides": {"artist": "DJ", "tags": ["live"]}})
    );
    let seg: Segment = serde_json::from_value(json!({"start_ms": 1, "end_ms": 2})).unwrap();
    assert_eq!(seg.overrides, SegmentMeta::default());

    let session = RecordingSession {
        id: "20261217-121530".into(),
        name: "Radio".into(),
        source: "pulseaudio:x.monitor".into(),
        source_name: "Monitor of X".into(),
        created_ms: 1,
        duration_ms: 5000,
        sample_rate: 48_000,
        channels: 2,
        state: RecordingState::Stopped,
        saved: false,
        segments: vec![segment()],
        shared: SegmentMeta::default(),
    };
    let v = serde_json::to_value(&session).unwrap();
    assert_eq!(v["state"], "stopped");
    assert_eq!(
        serde_json::from_value::<RecordingSession>(v).unwrap(),
        session
    );

    let st = RecorderStatus {
        state: RecorderState::Paused,
        session_id: Some("a".into()),
        elapsed_ms: 9,
        ..RecorderStatus::default()
    };
    let v = serde_json::to_value(Event::RecorderState(Box::new(st.clone()))).unwrap();
    assert_eq!(v["event"], "recorder_state");
    assert_eq!(v["data"]["state"], "paused");
    assert!(v["data"].get("message").is_none());
    assert_eq!(
        serde_json::from_value::<Event>(v).unwrap(),
        Event::RecorderState(Box::new(st))
    );
    // Snapshots from older daemons: recorder idle.
    let src = RecorderSource {
        id: "x".into(),
        name: "X".into(),
        kind: RecorderSourceKind::Loopback,
        default: true,
    };
    assert_eq!(
        serde_json::to_value(&src).unwrap(),
        json!({"id": "x", "name": "X", "kind": "loopback", "default": true})
    );
    let w = Waveform {
        from_ms: 0,
        to_ms: 10,
        duration_ms: 10,
        channels: vec![WaveChannel {
            min: vec![100],
            max: vec![150],
        }],
    };
    assert_eq!(
        serde_json::to_value(&w).unwrap(),
        json!({"from_ms": 0, "to_ms": 10, "duration_ms": 10,
               "channels": [{"min": [100], "max": [150]}]})
    );
    for (code, status, name) in [
        (ErrorCode::AlreadyRecording, 409, "already_recording"),
        (ErrorCode::NotRecording, 409, "not_recording"),
        (ErrorCode::NoSuchSource, 404, "no_such_source"),
        (ErrorCode::SessionBusy, 409, "session_busy"),
    ] {
        assert_eq!(code.http_status(), status);
        assert_eq!(serde_json::to_value(code).unwrap(), name);
    }
}

#[test]
fn every_method_round_trips_and_is_named() {
    let methods = all_methods();
    assert_eq!(methods.len(), METHOD_NAMES.len());
    for (m, name) in methods.iter().zip(METHOD_NAMES) {
        assert_eq!(m.name(), *name);
        let wire = serde_json::to_string(m).unwrap();
        assert_eq!(&serde_json::from_str::<Method>(&wire).unwrap(), m, "{wire}");
        assert_eq!(&Method::from_parts(name, m.params()).unwrap(), m);
        let req = Request {
            id: 7,
            method: m.clone(),
        };
        let text = serde_json::to_string(&req).unwrap();
        assert_eq!(Request::parse(&text).unwrap(), req, "{text}");
    }
}

#[test]
fn spectrum_subscribe_wire_and_ws_only() {
    let m = Method::from_parts("spectrum.subscribe", json!({"fps": 10})).unwrap();
    assert_eq!(m, Method::SpectrumSubscribe { fps: 10 });
    assert!(Method::from_parts("spectrum.subscribe", json!({})).is_err());
    assert!(Method::ws_only("spectrum.subscribe"));
    assert!(!Method::ws_only("status"));
}

#[test]
fn method_wire_format() {
    let v = |m: &Method| serde_json::to_value(m).unwrap();
    assert_eq!(
        v(&Method::Pause {}),
        json!({"method": "player.pause", "params": {}})
    );
    assert_eq!(
        v(&Method::Play { tags: None }),
        json!({"method": "player.play", "params": {}})
    );
    assert_eq!(
        v(&Method::QueueAdd {
            songs: None,
            tags: Some("rock|metal".into()),
            position: EnqueuePosition::Next
        }),
        json!({"method": "queue.add", "params": {"tags": "rock|metal", "position": "next"}})
    );
    let req = Request {
        id: 1,
        method: Method::Seek { position_ms: 9 },
    };
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        json!({"id": 1, "method": "player.seek", "params": {"position_ms": 9}})
    );
}

#[test]
fn params_defaults_and_omission() {
    // No params / null params mean {}.
    for text in [
        r#"{"id":1,"method":"player.next"}"#,
        r#"{"id":1,"method":"player.next","params":null}"#,
        r#"{"id":1,"method":"player.next","params":{}}"#,
    ] {
        assert_eq!(Request::parse(text).unwrap().method, Method::Next {});
    }
    assert_eq!(
        Method::from_parts("player.loop", Value::Null).unwrap(),
        Method::Loop { enabled: None }
    );
    assert_eq!(
        Method::from_parts("queue.add", json!({"songs": [4]})).unwrap(),
        Method::QueueAdd {
            songs: Some(vec![4]),
            tags: None,
            position: EnqueuePosition::End
        }
    );
    assert_eq!(
        Method::from_parts("queue.remove", json!({"index": 1})).unwrap(),
        Method::QueueRemove {
            index: Some(1),
            indices: None
        }
    );
    assert_eq!(
        Method::from_parts("library.songs", json!({"sort": "recent", "played": true})).unwrap(),
        Method::Songs {
            q: None,
            tags: None,
            sort: SongSort::Recent,
            played: Some(true),
            limit: None,
            offset: None,
        }
    );
    // the default sort is left out
    assert_eq!(
        Method::from_parts("library.songs", Value::Null)
            .unwrap()
            .params(),
        json!({})
    );
    assert_eq!(
        Method::from_parts("library.set_lyrics", json!({"id": 1, "text": "x"})).unwrap(),
        Method::SetLyrics {
            id: 1,
            text: "x".into(),
            format: LyricsFormat::Plain
        }
    );
}

#[test]
fn bad_requests() {
    let err = |text: &str| match Request::parse(text) {
        Err(Response {
            id,
            outcome: Outcome::Error(e),
        }) => (id, e.code),
        other => panic!("{text}: {other:?}"),
    };
    assert_eq!(err("not json"), (None, ErrorCode::InvalidRequest));
    assert_eq!(
        err(r#"{"method":"player.next"}"#),
        (None, ErrorCode::InvalidRequest)
    );
    assert_eq!(
        err(r#"{"id":3,"method":5}"#),
        (Some(3), ErrorCode::InvalidRequest)
    );
    assert_eq!(
        err(r#"{"id":2,"method":"player.dance"}"#),
        (Some(2), ErrorCode::UnknownMethod)
    );
    assert_eq!(
        err(r#"{"id":2,"method":"player.seek"}"#),
        (Some(2), ErrorCode::InvalidParams)
    );
    assert_eq!(
        err(r#"{"id":2,"method":"player.volume","params":{"volume":300}}"#),
        (Some(2), ErrorCode::InvalidParams)
    );
    assert_eq!(
        err(r#"{"id":2,"method":"library.songs","params":{"sort":"loudest"}}"#),
        (Some(2), ErrorCode::InvalidParams)
    );
    // Typos in params fail loudly.
    assert_eq!(
        err(r#"{"id":2,"method":"player.play","params":{"tag":"rock"}}"#),
        (Some(2), ErrorCode::InvalidParams)
    );
    assert_eq!(
        err(r#"{"id":2,"method":"player.pause","params":{"x":1}}"#),
        (Some(2), ErrorCode::InvalidParams)
    );
}

#[test]
fn response_wire_format() {
    let ok = Response::ok(1, json!({"a": 1}));
    assert_eq!(
        serde_json::to_value(&ok).unwrap(),
        json!({"id": 1, "result": {"a": 1}})
    );
    let err = Response::err(None, ApiError::new(ErrorCode::NoMatch, "no songs match"));
    assert_eq!(
        serde_json::to_value(&err).unwrap(),
        json!({"id": null, "error": {"code": "no_match", "message": "no songs match"}})
    );
    for r in [ok, err] {
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&text).unwrap(),
            ServerMessage::Response(r)
        );
    }
    assert_eq!(
        serde_json::to_value(ErrorBody {
            error: ApiError::new(ErrorCode::NotFound, "song 9 not found")
        })
        .unwrap(),
        json!({"error": {"code": "not_found", "message": "song 9 not found"}})
    );
}

#[test]
fn event_wire_format() {
    let cases = [
        (
            Event::StatusChanged {
                state: PlaybackState::Paused,
            },
            json!({"event": "status_changed", "data": {"state": "paused"}}),
        ),
        (
            Event::Position { position_ms: 500 },
            json!({"event": "position", "data": {"position_ms": 500}}),
        ),
        (
            Event::Spectrum {
                bands: vec![0, 128, 255],
                peaks: None,
            },
            json!({"event": "spectrum", "data": {"bands": [0, 128, 255]}}),
        ),
        (
            Event::Spectrum {
                bands: vec![9],
                peaks: Some([200, 180]),
            },
            json!({"event": "spectrum", "data": {"bands": [9], "peaks": [200, 180]}}),
        ),
        (
            Event::RecorderLevel {
                left: 200,
                right: 190,
                elapsed_ms: 1500,
                bytes: 432_000,
                dropped_frames: 0,
            },
            json!({"event": "recorder_level", "data": {"left": 200, "right": 190,
                   "elapsed_ms": 1500, "bytes": 432_000, "dropped_frames": 0}}),
        ),
        (
            Event::RecorderPreview {
                position_ms: Some(1200),
            },
            json!({"event": "recorder_preview", "data": {"position_ms": 1200}}),
        ),
        (
            Event::RecorderPreview { position_ms: None },
            json!({"event": "recorder_preview", "data": {"position_ms": null}}),
        ),
        (
            Event::RecorderSaveProgress {
                id: "a".into(),
                done: 1,
                total: 3,
            },
            json!({"event": "recorder_save_progress", "data": {"id": "a", "done": 1, "total": 3}}),
        ),
        (
            Event::RecorderSaved {
                id: "a".into(),
                song_ids: vec![7],
                error: None,
            },
            json!({"event": "recorder_saved", "data": {"id": "a", "song_ids": [7]}}),
        ),
        (
            Event::LoopChanged { enabled: false },
            json!({"event": "loop_changed", "data": {"enabled": false}}),
        ),
        (
            Event::LibraryChanged {},
            json!({"event": "library_changed", "data": {}}),
        ),
        (
            Event::TrackChanged {
                index: None,
                song: None,
                duration_ms: None,
            },
            json!({"event": "track_changed", "data": {"index": null, "song": null, "duration_ms": null}}),
        ),
        (
            Event::QueueChanged(Queue {
                current: Some(0),
                songs: vec![song(1)],
                playlist: None,
            }),
            json!({"event": "queue_changed", "data": {"current": 0, "songs": [{
                "id": 1, "path": "a/1.mp3", "title": "t1", "artist": "ar", "album": null,
                "duration_ms": 1000, "year": null, "genre": null, "missing": false, "tags": ["rock"],
                "play_count": 0, "last_played": null
            }]}}),
        ),
        (
            Event::Snapshot(Box::new(Snapshot {
                status: status(),
                queue: Queue::default(),
                audio: AudioStatus::default(),
                eq: EqState::default(),
                recorder: RecorderStatus::default(),
                playlists: vec![],
            })),
            json!({"event": "snapshot", "data": {
                "status": {
                    "state": "playing", "current": 0, "song": serde_json::to_value(song(1)).unwrap(),
                    "position_ms": 1500, "duration_ms": 1000, "volume": 70, "loop": true
                },
                "queue": {"current": null, "songs": []},
                "audio": {"devices": [], "requested": null, "active": {"kind": "null"}},
                "eq": serde_json::to_value(EqState::default()).unwrap(),
                "recorder": {"state": "idle", "sample_rate": 0, "channels": 0, "elapsed_ms": 0,
                             "limit_ms": 0, "bytes": 0, "dropped_frames": 0}
            }}),
        ),
        (
            Event::DownloadProgress(Box::new(job(DownloadState::Running))),
            json!({"event": "download_progress", "data": {
                "id": 4, "provider": "example",
                "track": {"id": "abc", "title": "Song", "uploader": null, "duration_ms": 2000, "url": null},
                "state": "running",
                "progress": {"percent": 50.0, "downloaded_bytes": null, "total_bytes": null,
                             "speed_bps": null, "eta_secs": null},
                "path": null, "error": null
            }}),
        ),
        (
            Event::DownloadFinished {
                job: Box::new(job(DownloadState::Done)),
                song: Some(song(9)),
            },
            json!({"event": "download_finished", "data": {
                "job": serde_json::to_value(job(DownloadState::Done)).unwrap(),
                "song": serde_json::to_value(song(9)).unwrap()
            }}),
        ),
        (
            Event::DownloadFailed(Box::new(job(DownloadState::Failed))),
            json!({"event": "download_failed",
                   "data": serde_json::to_value(job(DownloadState::Failed)).unwrap()}),
        ),
        (
            Event::ProviderChanged(Box::new(ProviderInfo {
                name: "example".into(),
                available: true,
                version: Some("1.2".into()),
                update: Some(ProviderUpdate {
                    running: true,
                    progress: DownloadProgress {
                        percent: Some(50.0),
                        ..Default::default()
                    },
                    error: None,
                }),
                ..Default::default()
            })),
            json!({"event": "provider_changed", "data": {
                "name": "example", "available": true, "version": "1.2",
                "update": {"running": true, "error": null,
                            "progress": {"percent": 50.0, "downloaded_bytes": null,
                                         "total_bytes": null, "speed_bps": null,
                                         "eta_secs": null}}
            }}),
        ),
    ];
    for (ev, wire) in cases {
        assert_eq!(serde_json::to_value(&ev).unwrap(), wire);
        let back: ServerMessage = serde_json::from_value(wire).unwrap();
        assert_eq!(back, ServerMessage::Event(ev));
    }
}

#[test]
fn dto_wire_format() {
    let detail = SongDetail {
        song: song(2),
        lyrics: Some(Lyrics {
            text: "[00:01]hi".into(),
            format: LyricsFormat::Lrc,
            source: LyricsSource::Lrclib,
            needs_sync: false,
        }),
    };
    let v = serde_json::to_value(&detail).unwrap();
    assert_eq!(v["id"], 2);
    assert_eq!(
        v["lyrics"],
        json!({"text": "[00:01]hi", "format": "lrc", "source": "lrclib", "needs_sync": false})
    );
    assert_eq!(
        serde_json::from_value::<SongDetail>(v.clone()).unwrap(),
        detail
    );

    // older daemons send no play stats
    let mut old = serde_json::to_value(song(1)).unwrap();
    old.as_object_mut().unwrap().remove("play_count");
    old.as_object_mut().unwrap().remove("last_played");
    assert_eq!(serde_json::from_value::<Song>(old).unwrap(), song(1));
    let played = Song {
        play_count: 3,
        last_played: Some(1_700_000_000),
        ..song(1)
    };
    let pv = serde_json::to_value(&played).unwrap();
    assert_eq!(
        (pv["play_count"].clone(), pv["last_played"].clone()),
        (json!(3), json!(1_700_000_000))
    );

    // older daemons send no source
    let old: Lyrics = serde_json::from_value(json!({"text": "x", "format": "plain"})).unwrap();
    assert_eq!(old.source, LyricsSource::User);
    assert!(!old.needs_sync);

    let fetch = LyricsFetch {
        result: FetchResult::NotFound,
        detail: detail.clone(),
    };
    let fv = serde_json::to_value(&fetch).unwrap();
    assert_eq!(fv["result"], "not_found");
    assert_eq!(fv["detail"], v);
    assert_eq!(serde_json::from_value::<LyricsFetch>(fv).unwrap(), fetch);

    let settings = Settings {
        library_path: "/m".into(),
        downloads_subdir: "downloads".into(),
        volume: 70,
        lyrics_auto_fetch: false,
        output_device: None,
        reserve_db: 6.0,
        bind: "127.0.0.1".into(),
        port: 7373,
        agent_instruction: String::new(),
        providers: vec![],
        providers_started: vec![],
        providers_editable: true,
        providers_restart: false,
    };
    assert_eq!(
        serde_json::to_value(&settings).unwrap(),
        json!({"library_path": "/m", "downloads_subdir": "downloads", "volume": 70,
               "lyrics_auto_fetch": false, "reserve_db": 6.0, "bind": "127.0.0.1", "port": 7373,
               "agent_instruction": "", "providers": [], "providers_started": [],
               "providers_editable": true, "providers_restart": false})
    );
    // older daemons: auto-fetch defaults to on
    let old: Settings = serde_json::from_value(json!({"library_path": "/m",
        "downloads_subdir": "d", "volume": 1, "bind": "b", "port": 1}))
    .unwrap();
    assert!(old.lyrics_auto_fetch);
    assert_eq!(old.reserve_db, 6.0);
    assert!(old.providers.is_empty() && !old.providers_editable && !old.providers_restart);

    let deleted = SongDeleteResult {
        deleted: vec![1, 2],
        failed: vec![SongDeleteFailure {
            id: 3,
            error: "e".into(),
        }],
        renamed: vec![SongDeleteRenamed {
            id: 2,
            path: "a/b.mp3.yamp-deleted".into(),
            reason: "no trash".into(),
        }],
    };
    let dv = serde_json::to_value(&deleted).unwrap();
    assert_eq!(
        dv,
        json!({"deleted": [1, 2], "failed": [{"id": 3, "error": "e"}],
               "renamed": [{"id": 2, "path": "a/b.mp3.yamp-deleted", "reason": "no trash"}]})
    );
    assert_eq!(
        serde_json::from_value::<SongDeleteResult>(dv).unwrap(),
        deleted
    );
    let audio = AudioStatus {
        devices: vec![AudioDevice {
            id: "alsa:pipewire".into(),
            name: "PipeWire".into(),
        }],
        requested: Some("alsa:pipewire".into()),
        active: AudioOutput::Device {
            id: "alsa:pipewire".into(),
            name: "PipeWire".into(),
        },
    };
    let av = serde_json::to_value(&audio).unwrap();
    assert_eq!(
        av,
        json!({"devices": [{"id": "alsa:pipewire", "name": "PipeWire"}],
               "requested": "alsa:pipewire",
               "active": {"kind": "device", "id": "alsa:pipewire", "name": "PipeWire"}})
    );
    assert_eq!(serde_json::from_value::<AudioStatus>(av).unwrap(), audio);
    let named = AudioOutput::Default {
        name: Some("Speakers".into()),
    };
    assert_eq!(
        serde_json::to_value(&named).unwrap(),
        json!({"kind": "default", "name": "Speakers"})
    );
    let unnamed: AudioOutput = serde_json::from_value(json!({"kind": "default"})).unwrap();
    assert_eq!(unnamed, AudioOutput::Default { name: None });
    assert_eq!(
        serde_json::to_value(&unnamed).unwrap(),
        json!({"kind": "default"})
    );

    // older daemons send no `renamed`
    let old: SongDeleteResult =
        serde_json::from_value(json!({"deleted": [1], "failed": []})).unwrap();
    assert!(old.renamed.is_empty());
}

#[test]
fn http_statuses() {
    assert_eq!(ErrorCode::InvalidParams.http_status(), 400);
    assert_eq!(ErrorCode::NotFound.http_status(), 404);
    assert_eq!(ErrorCode::Forbidden.http_status(), 403);
    assert_eq!(ErrorCode::Internal.http_status(), 500);
    assert_eq!(ErrorCode::ProviderFailed.http_status(), 502);
    assert_eq!(ErrorCode::NameTaken.http_status(), 409);
}

fn playlist_info() -> PlaylistInfo {
    PlaylistInfo {
        id: 3,
        name: "Road trip".into(),
        songs: 2,
        duration_ms: 2000,
        updated_ms: 1_700_000_000_000,
    }
}

#[test]
fn playlists_wire_format() {
    let info_json = json!({"id": 3, "name": "Road trip", "songs": 2, "duration_ms": 2000,
                           "updated_ms": 1_700_000_000_000u64});
    assert_eq!(serde_json::to_value(playlist_info()).unwrap(), info_json);
    let pl = Playlist {
        info: playlist_info(),
        songs: vec![song(1), song(1)],
    };
    let v = serde_json::to_value(&pl).unwrap();
    assert_eq!(v["info"], info_json);
    assert_eq!(v["songs"].as_array().unwrap().len(), 2);
    assert_eq!(serde_json::from_value::<Playlist>(v).unwrap(), pl);

    // A linked queue carries the link; an unlinked one leaves it out.
    let q = Queue {
        current: None,
        songs: vec![],
        playlist: Some(QueueLink {
            id: 3,
            name: "Road trip".into(),
            dirty: true,
        }),
    };
    let v = serde_json::to_value(&q).unwrap();
    assert_eq!(
        v,
        json!({"current": null, "songs": [],
               "playlist": {"id": 3, "name": "Road trip", "dirty": true}})
    );
    assert_eq!(serde_json::from_value::<Queue>(v).unwrap(), q);
    assert_eq!(
        serde_json::to_value(Queue::default()).unwrap(),
        json!({"current": null, "songs": []})
    );

    // Old JSON without the new fields still parses.
    let old: Queue = serde_json::from_value(json!({"current": 0, "songs": []})).unwrap();
    assert_eq!(old.playlist, None);
    let mut snap = serde_json::to_value(Snapshot {
        status: status(),
        queue: Queue::default(),
        audio: AudioStatus::default(),
        eq: EqState::default(),
        recorder: RecorderStatus::default(),
        playlists: vec![playlist_info()],
    })
    .unwrap();
    assert_eq!(snap["playlists"], json!([info_json]));
    snap.as_object_mut().unwrap().remove("playlists");
    let old: Snapshot = serde_json::from_value(snap).unwrap();
    assert!(old.playlists.is_empty());

    assert_eq!(
        serde_json::to_value(Event::PlaylistsChanged(vec![playlist_info()])).unwrap(),
        json!({"event": "playlists_changed", "data": [info_json]})
    );
    assert_eq!(
        serde_json::to_value(ErrorCode::NameTaken).unwrap(),
        json!("name_taken")
    );

    // Methods: names and params.
    for (m, name, params) in [
        (Method::PlaylistsList {}, "playlists.list", json!({})),
        (
            Method::PlaylistsOpen { id: 3 },
            "playlists.open",
            json!({"id": 3}),
        ),
        (
            Method::PlaylistsSave { name: None },
            "playlists.save",
            json!({}),
        ),
        (
            Method::PlaylistsRename {
                id: 3,
                name: "x".into(),
            },
            "playlists.rename",
            json!({"id": 3, "name": "x"}),
        ),
    ] {
        assert_eq!(m.name(), name);
        assert_eq!(m.params(), params);
        assert_eq!(Method::from_parts(name, params).unwrap(), m);
    }
    assert_eq!(
        Method::from_parts("playlists.save", serde_json::Value::Null).unwrap(),
        Method::PlaylistsSave { name: None }
    );
    assert!(Method::from_parts("playlists.get", json!({})).is_err());
}

#[test]
fn settings_set_null_output_device_means_default() {
    let set = |output_device| Method::SettingsSet {
        library_path: None,
        downloads_subdir: None,
        volume: None,
        lyrics_auto_fetch: None,
        output_device,
        agent_instruction: None,
        reserve_db: None,
        providers: None,
    };
    let parse = |params: Value| -> Method {
        serde_json::from_value(json!({"method": "settings.set", "params": params})).unwrap()
    };
    // null = back to the system default, absent = unchanged.
    assert_eq!(parse(json!({"output_device": null})), set(Some(None)));
    assert_eq!(parse(json!({})), set(None));
    assert_eq!(
        parse(json!({"output_device": "alsa:hw:1"})),
        set(Some(Some("alsa:hw:1".into())))
    );
    let m = set(Some(None));
    let back: Method = serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
    assert_eq!(back, m);
}

fn eq_curve() -> EqCurve {
    let mut c = EqCurve {
        preamp_db: -3.0,
        ..Default::default()
    };
    c.bands[0] = EqBand {
        kind: EqBandType::LowShelf,
        gain_db: 6.0,
        q: 0.7,
    };
    c
}

#[test]
fn eq_wire_format() {
    let v = serde_json::to_value(eq_curve()).unwrap();
    assert_eq!(v["preamp_db"], -3.0);
    assert_eq!(v["bands"].as_array().unwrap().len(), EQ_BAND_COUNT);
    assert_eq!(
        v["bands"][0],
        json!({"type": "low_shelf", "gain_db": 6.0, "q": 0.699999988079071})
    );
    assert_eq!(v["bands"][1]["type"], "peaking");
    assert_eq!(
        serde_json::from_value::<EqCurve>(v.clone()).unwrap(),
        eq_curve()
    );
    // exactly 10 bands
    let mut short = v.clone();
    short["bands"].as_array_mut().unwrap().pop();
    assert!(serde_json::from_value::<EqCurve>(short).is_err());

    for (t, j) in [
        (EqTarget::Default, json!({"kind": "default"})),
        (
            EqTarget::Tag {
                tag: "dance".into(),
            },
            json!({"kind": "tag", "tag": "dance"}),
        ),
        (EqTarget::Song { id: 42 }, json!({"kind": "song", "id": 42})),
        (
            EqTarget::Genre {
                genre: "dance".into(),
            },
            json!({"kind": "genre", "genre": "dance"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&t).unwrap(), j);
        assert_eq!(serde_json::from_value::<EqTarget>(j).unwrap(), t);
    }

    let state = EqState {
        enabled: false,
        loudness: true,
        genre_presets: false,
        presets: vec![EqPreset {
            genre: "rock".into(),
            curve: eq_curve(),
            overridden: true,
        }],
        profiles: vec![
            EqProfile {
                target: EqTarget::Default,
                curve: EqCurve::default(),
                song: None,
            },
            EqProfile {
                target: EqTarget::Song { id: 1 },
                curve: eq_curve(),
                song: Some(song(1)),
            },
        ],
        active: EqTarget::Song { id: 1 },
        preview: true,
        headroom_db: -2.5,
    };
    let v = serde_json::to_value(&state).unwrap();
    assert!(v["profiles"][0].get("song").is_none());
    assert_eq!(v["profiles"][1]["song"]["id"], 1);
    assert_eq!(
        (v["headroom_db"].clone(), v["preview"].clone()),
        (json!(-2.5), json!(true))
    );
    assert_eq!(v["presets"][0]["overridden"], true);
    assert_eq!(serde_json::from_value::<EqState>(v.clone()).unwrap(), state);
    // Older daemons send neither presets nor the switch.
    let mut old = v;
    old.as_object_mut().unwrap().remove("presets");
    old.as_object_mut().unwrap().remove("genre_presets");
    let old: EqState = serde_json::from_value(old).unwrap();
    assert!(old.genre_presets && old.presets.is_empty());

    let ev = Event::EqChanged(Box::new(state.clone()));
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["event"], "eq_changed");
    assert_eq!(serde_json::from_value::<Event>(v).unwrap(), ev);

    // preview: null ends it; ws only
    assert_eq!(
        Method::from_parts("eq.preview", json!({"curve": null})).unwrap(),
        Method::EqPreview { curve: None }
    );
    assert!(Method::ws_only("eq.preview"));
    assert!(!Method::ws_only("eq.get"));
    assert_eq!(
        Method::from_parts("eq.set", json!({})).unwrap(),
        Method::EqSet {
            enabled: None,
            loudness: None,
            genre_presets: None,
        }
    );

    // snapshots from older daemons have no eq
    let mut snap = serde_json::to_value(Snapshot {
        status: status(),
        queue: Queue::default(),
        audio: AudioStatus::default(),
        eq: state,
        recorder: RecorderStatus {
            state: RecorderState::Recording,
            ..RecorderStatus::default()
        },
        playlists: vec![],
    })
    .unwrap();
    snap.as_object_mut().unwrap().remove("eq");
    snap.as_object_mut().unwrap().remove("recorder");
    let old: Snapshot = serde_json::from_value(snap).unwrap();
    assert_eq!(old.eq, EqState::default());
    assert_eq!(old.recorder, RecorderStatus::default());
}

#[test]
fn settings_set_providers_round_trip() {
    let entry = ProviderEntry {
        name: "local".into(),
        command: "/opt/p".into(),
        args: vec!["--x".into()],
        auto_update: false,
    };
    let m: Method = serde_json::from_value(json!({"method": "settings.set", "params": {
        "providers": [{"name": "local", "command": "/opt/p", "args": ["--x"],
                       "auto_update": false},
                      {"name": "b", "command": "b"}]}}))
    .unwrap();
    let Method::SettingsSet {
        providers: Some(list),
        ..
    } = &m
    else {
        panic!("{m:?}");
    };
    assert_eq!(list[0], entry);
    // args and auto_update are optional, as in the config file.
    assert_eq!((list[1].args.len(), list[1].auto_update), (0, true));
    let back: Method = serde_json::from_value(serde_json::to_value(&m).unwrap()).unwrap();
    assert_eq!(back, m);
    let v = serde_json::to_value(&entry).unwrap();
    assert_eq!(
        v,
        json!({"name": "local", "command": "/opt/p", "args": ["--x"], "auto_update": false})
    );
    assert_eq!(serde_json::from_value::<ProviderEntry>(v).unwrap(), entry);
}
