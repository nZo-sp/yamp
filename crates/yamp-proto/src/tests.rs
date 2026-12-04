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
        provider: "ytdlp".into(),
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
        needs: None,
    }
}

#[test]
fn job_needs_is_absent_unless_set() {
    let mut j = job(DownloadState::Failed);
    assert!(serde_json::to_value(&j).unwrap().get("needs").is_none());
    j.error = Some("no m4a".into());
    j.needs = Some("ffmpeg".into());
    let v = serde_json::to_value(&j).unwrap();
    assert_eq!(v["needs"], "ffmpeg");
    assert_eq!(serde_json::from_value::<DownloadJob>(v).unwrap(), j);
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
        },
        Method::AudioDevices {},
        Method::AudioSetDevice {
            name: Some("USB DAC".into()),
        },
        Method::Providers {},
        Method::ProviderSearch {
            name: "ytdlp".into(),
            q: "song".into(),
            limit: Some(5),
        },
        Method::ProviderInstall {
            name: "ytdlp".into(),
            component: "ffmpeg".into(),
        },
        Method::ProviderInstallCancel {
            name: "ytdlp".into(),
        },
        Method::Downloads {},
        Method::DownloadAdd {
            provider: "ytdlp".into(),
            id: "abc".into(),
            enqueue: Some(EnqueuePosition::Next),
        },
        Method::DaemonInfo {},
        Method::DaemonShutdown {},
        Method::SpectrumSubscribe { fps: 20 },
    ]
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
            },
            json!({"event": "spectrum", "data": {"bands": [0, 128, 255]}}),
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
            })),
            json!({"event": "snapshot", "data": {
                "status": {
                    "state": "playing", "current": 0, "song": serde_json::to_value(song(1)).unwrap(),
                    "position_ms": 1500, "duration_ms": 1000, "volume": 70, "loop": true
                },
                "queue": {"current": null, "songs": []},
                "audio": {"devices": [], "requested": null, "active": {"kind": "null"}}
            }}),
        ),
        (
            Event::DownloadProgress(Box::new(job(DownloadState::Running))),
            json!({"event": "download_progress", "data": {
                "id": 4, "provider": "ytdlp",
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
                name: "ytdlp".into(),
                available: true,
                ffmpeg: Some(false),
                installable: vec!["ffmpeg".into()],
                install: Some(ProviderInstall {
                    component: "ffmpeg".into(),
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
                "name": "ytdlp", "available": true, "ffmpeg": false,
                "installable": ["ffmpeg"],
                "install": {"component": "ffmpeg", "running": true, "error": null,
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
        bind: "127.0.0.1".into(),
        port: 7373,
        agent_instruction: String::new(),
    };
    assert_eq!(
        serde_json::to_value(&settings).unwrap(),
        json!({"library_path": "/m", "downloads_subdir": "downloads", "volume": 70,
               "lyrics_auto_fetch": false, "bind": "127.0.0.1", "port": 7373,
               "agent_instruction": ""})
    );
    // older daemons: auto-fetch defaults to on
    let old: Settings = serde_json::from_value(json!({"library_path": "/m",
        "downloads_subdir": "d", "volume": 1, "bind": "b", "port": 1}))
    .unwrap();
    assert!(old.lyrics_auto_fetch);
}

#[test]
fn http_statuses() {
    assert_eq!(ErrorCode::InvalidParams.http_status(), 400);
    assert_eq!(ErrorCode::NotFound.http_status(), 404);
    assert_eq!(ErrorCode::Forbidden.http_status(), 403);
    assert_eq!(ErrorCode::Internal.http_status(), 500);
    assert_eq!(ErrorCode::ProviderFailed.http_status(), 502);
}
