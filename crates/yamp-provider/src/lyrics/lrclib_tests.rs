use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use serde_json::{Value, json};

use super::*;

fn hits(v: Value) -> Vec<Hit> {
    serde_json::from_value(v).unwrap()
}

fn found(text: &str, synced: bool) -> Option<LyricsResult> {
    Some(LyricsResult::Found {
        text: text.into(),
        synced,
        needs_sync: false,
    })
}

fn needs_sync(text: &str) -> Option<LyricsResult> {
    Some(LyricsResult::Found {
        text: text.into(),
        synced: true,
        needs_sync: true,
    })
}

#[test]
fn best_hit_prefers_synced_then_plain_then_instrumental() {
    let h = hits(json!([
        {"duration": 200.0, "instrumental": true},
        {"duration": 201.0, "plainLyrics": "plain"},
        {"duration": 199.0, "plainLyrics": "p2", "syncedLyrics": "[00:01.00]s"},
    ]));
    assert_eq!(best_hit(&h, Some(200.0), false), found("[00:01.00]s", true));
    assert_eq!(best_hit(&h[..2], Some(200.0), false), found("plain", false));
    assert_eq!(
        best_hit(&h[..1], Some(200.0), false),
        Some(LyricsResult::Instrumental)
    );
}

#[test]
fn best_hit_checks_duration() {
    let h = hits(json!([
        {"duration": 300.0, "syncedLyrics": "[00:01.00]long"},
        {"duration": 202.0, "plainLyrics": "near"},
    ]));
    assert_eq!(best_hit(&h, Some(200.0), false), found("near", false));
    // nothing within ±2 s: the synced hit, flagged
    assert_eq!(
        best_hit(&h, Some(250.0), false),
        needs_sync("[00:01.00]long")
    );
    assert_eq!(best_hit(&h, Some(250.0), true), None);
    // unknown song duration: anything goes (non-strict)
    assert_eq!(best_hit(&h, None, false), found("[00:01.00]long", true));
}

#[test]
fn best_hit_fallback_picks_closest_synced() {
    let h = hits(json!([
        {"duration": 400.0, "syncedLyrics": "[00:01.00]far"},
        {"duration": 260.0, "syncedLyrics": "[00:01.00]close"},
        {"duration": 180.0, "plainLyrics": "plain only"},
        {"duration": 230.0, "syncedLyrics": "  "},
    ]));
    assert_eq!(
        best_hit(&h, Some(240.0), false),
        needs_sync("[00:01.00]close")
    );
    // an in-range plain hit beats the fallback
    assert_eq!(best_hit(&h, Some(181.0), false), found("plain only", false));
    // no synced hit with a duration: nothing
    assert_eq!(best_hit(&h[2..], Some(100.0), false), None);
}

#[test]
fn best_hit_fallback_beats_instrumental_only_out_of_range() {
    let h = hits(json!([
        {"duration": 300.0, "syncedLyrics": "[00:01.00]s"},
        {"duration": 200.0, "instrumental": true},
    ]));
    assert_eq!(best_hit(&h, Some(200.0), false), needs_sync("[00:01.00]s"));
    assert_eq!(
        best_hit(&h[1..], Some(200.0), false),
        Some(LyricsResult::Instrumental)
    );
}

#[test]
fn best_hit_strict_needs_known_duration() {
    let h = hits(json!([{"plainLyrics": "no duration"}, {"duration": 100.5, "plainLyrics": "ok"}]));
    assert_eq!(best_hit(&h, Some(100.0), true), found("ok", false));
    assert_eq!(
        best_hit(&h, Some(100.0), false),
        found("no duration", false)
    );
    assert_eq!(best_hit(&h, None, true), None);
}

#[test]
fn best_hit_ignores_blank_and_empty() {
    let h = hits(json!([{"duration": 10.0, "plainLyrics": "  ", "syncedLyrics": null}]));
    assert_eq!(best_hit(&h, Some(10.0), false), None);
    assert_eq!(best_hit(&[], Some(10.0), false), None);
}

/// One request seen by the stub: endpoint and query parameters.
type Call = (String, HashMap<String, String>);

/// Stub LRCLIB: `get` and `search` answers, plus a log of every request.
#[derive(Clone, Default)]
struct Stub {
    get: Option<(StatusCode, Value)>,
    search: Option<(StatusCode, Value)>,
    log: Arc<Mutex<Vec<Call>>>,
}

async fn serve(stub: Stub) -> (Lrclib, Stub) {
    async fn answer(
        which: &'static str,
        stub: Stub,
        q: HashMap<String, String>,
    ) -> (StatusCode, axum::Json<Value>) {
        stub.log.lock().unwrap().push((which.into(), q));
        let a = if which == "get" {
            &stub.get
        } else {
            &stub.search
        };
        let (code, body) = a
            .clone()
            .unwrap_or((StatusCode::NOT_FOUND, json!({"code": 404})));
        (code, axum::Json(body))
    }
    let app = Router::new()
        .route(
            "/api/get",
            get(|State(s): State<Stub>, Query(q)| answer("get", s, q)),
        )
        .route(
            "/api/search",
            get(|State(s): State<Stub>, Query(q)| answer("search", s, q)),
        )
        .with_state(stub.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (Lrclib::new(format!("http://{addr}/api/")), stub)
}

fn query(artist: Option<&str>, album: Option<&str>, ms: Option<u64>) -> LyricsQuery {
    LyricsQuery {
        title: "Song".into(),
        artist: artist.map(Into::into),
        album: album.map(Into::into),
        duration_ms: ms,
    }
}

fn calls(stub: &Stub) -> Vec<Call> {
    stub.log.lock().unwrap().clone()
}

#[tokio::test]
async fn get_hit_returns_synced_lyrics() {
    let (c, stub) = serve(Stub {
        get: Some((
            StatusCode::OK,
            json!({"duration": 200.0, "plainLyrics": "p", "syncedLyrics": "[00:01.00]s"}),
        )),
        ..Stub::default()
    })
    .await;
    let r = c
        .lookup(&query(Some("Art"), Some("Alb"), Some(200_400)))
        .await
        .unwrap();
    assert_eq!(
        r,
        LyricsResult::Found {
            text: "[00:01.00]s".into(),
            synced: true,
            needs_sync: false
        }
    );
    let log = calls(&stub);
    assert_eq!(log.len(), 1);
    let q = &log[0].1;
    assert_eq!(q["track_name"], "Song");
    assert_eq!(q["artist_name"], "Art");
    assert_eq!(q["album_name"], "Alb");
    assert_eq!(q["duration"], "200");
}

#[tokio::test]
async fn get_instrumental() {
    let (c, _) = serve(Stub {
        get: Some((
            StatusCode::OK,
            json!({"duration": 200.0, "instrumental": true}),
        )),
        ..Stub::default()
    })
    .await;
    let r = c
        .lookup(&query(Some("Art"), None, Some(200_000)))
        .await
        .unwrap();
    assert_eq!(r, LyricsResult::Instrumental);
}

#[tokio::test]
async fn get_404_falls_back_to_search() {
    let (c, stub) = serve(Stub {
        search: Some((
            StatusCode::OK,
            json!([{"duration": 199.0, "plainLyrics": "words"}]),
        )),
        ..Stub::default()
    })
    .await;
    let r = c
        .lookup(&query(Some("Art"), None, Some(200_000)))
        .await
        .unwrap();
    assert_eq!(
        r,
        LyricsResult::Found {
            text: "words".into(),
            synced: false,
            needs_sync: false
        }
    );
    let log = calls(&stub);
    assert_eq!(
        log.iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>(),
        ["get", "search"]
    );
    assert!(!log[0].1.contains_key("album_name"));
    assert_eq!(log[1].1["artist_name"], "Art");
}

#[tokio::test]
async fn search_miss_is_not_found() {
    let (c, _) = serve(Stub {
        search: Some((StatusCode::OK, json!([]))),
        ..Stub::default()
    })
    .await;
    let r = c
        .lookup(&query(Some("Art"), None, Some(1_000)))
        .await
        .unwrap();
    assert_eq!(r, LyricsResult::NotFound);
}

#[tokio::test]
async fn no_artist_searches_by_title_only() {
    let (c, stub) = serve(Stub {
        search: Some((
            StatusCode::OK,
            json!([{"plainLyrics": "x"}, {"duration": 61.0, "plainLyrics": "y"}]),
        )),
        ..Stub::default()
    })
    .await;
    let r = c.lookup(&query(None, None, Some(60_000))).await.unwrap();
    assert_eq!(
        r,
        LyricsResult::Found {
            text: "y".into(),
            synced: false,
            needs_sync: false
        }
    );
    let log = calls(&stub);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, "search");
    assert!(!log[0].1.contains_key("artist_name"));
}

#[tokio::test]
async fn no_artist_and_no_duration_sends_nothing() {
    let (c, stub) = serve(Stub::default()).await;
    let r = c.lookup(&query(None, None, None)).await.unwrap();
    assert_eq!(r, LyricsResult::NotFound);
    assert!(calls(&stub).is_empty());
}

#[tokio::test]
async fn server_errors_fail() {
    for code in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        let (c, _) = serve(Stub {
            get: Some((code, json!({}))),
            ..Stub::default()
        })
        .await;
        let e = c
            .lookup(&query(Some("Art"), None, Some(1_000)))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, Error::Failed(m) if m.contains(code.as_str())),
            "{e:?}"
        );
    }
}

#[tokio::test]
async fn unreachable_server_fails() {
    let c = Lrclib::new("http://127.0.0.1:1/api");
    let e = c
        .lookup(&query(Some("Art"), None, Some(1_000)))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Failed(_)), "{e:?}");
}

/// Manual check against the real service: `cargo test -p yamp-provider real_lrclib -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn real_lrclib_lookup() {
    let q = LyricsQuery {
        title: "Bohemian Rhapsody".into(),
        artist: Some("Queen".into()),
        album: None,
        duration_ms: Some(354_000),
    };
    let r = Lrclib::default().lookup(&q).await.unwrap();
    println!("{r:?}");
    assert!(matches!(r, LyricsResult::Found { synced: true, .. }));
}
