use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::testutil::{TestDaemon, daemon};

struct App {
    _t: TestDaemon,
    app: Router,
}

async fn app(songs: &[&str]) -> App {
    let t = daemon(songs).await;
    let app = router(t.d.clone());
    App { _t: t, app }
}

impl App {
    /// Sends a request with `Host: localhost:7373` plus `headers`.
    async fn send(
        &self,
        verb: &str,
        uri: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(verb).uri(uri);
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            req = req.header(header::HOST, "localhost:7373");
        }
        for (k, v) in headers {
            if !v.is_empty() {
                req = req.header(*k, *v);
            }
        }
        let resp = self
            .app
            .clone()
            .oneshot(req.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, v)
    }

    async fn call(&self, verb: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        self.send(verb, uri, &body, &[]).await
    }

    async fn ok(&self, verb: &str, uri: &str, body: Value) -> Value {
        let (status, v) = self.call(verb, uri, body).await;
        assert_eq!(status, StatusCode::OK, "{verb} {uri}: {v}");
        v
    }

    async fn err(&self, verb: &str, uri: &str, body: Value) -> (StatusCode, String) {
        let (status, v) = self.call(verb, uri, body).await;
        let code = v["error"]["code"].as_str().unwrap_or_else(|| panic!("{v}"));
        assert!(v["error"]["message"].is_string());
        (status, code.to_owned())
    }

    async fn id(&self, path: &str) -> i64 {
        let v = self
            .ok("GET", &format!("/library/songs?q={path}"), Value::Null)
            .await;
        v["songs"][0]["id"].as_i64().unwrap()
    }
}

fn e(status: u16, code: &str) -> (StatusCode, String) {
    (StatusCode::from_u16(status).unwrap(), code.to_owned())
}

#[tokio::test]
async fn every_route_is_reachable() {
    let a = app(&["a.wav"]).await;
    let id = a.id("a.wav").await;
    for r in ROUTES {
        let uri = r
            .path
            .replace("{id}", &id.to_string())
            .replace("{tag}", "rock")
            .replace("{name}", "fake");
        let body = r.example.unwrap_or("");
        let (status, v) = a.send(r.verb.as_str(), &uri, body, &[]).await;
        let routed = status != StatusCode::METHOD_NOT_ALLOWED
            && !v["error"]["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("no such endpoint"));
        assert!(routed, "{} {}: {status} {v}", r.verb.as_str(), r.path);
    }
}

#[tokio::test]
async fn player_routes() {
    let a = app(&["a.wav", "b.wav"]).await;
    let v = a.ok("GET", "/status", Value::Null).await;
    assert_eq!(v["state"], "stopped");
    let v = a.ok("POST", "/player/play", Value::Null).await;
    assert_eq!(v["state"], "playing");
    assert_eq!(v["current"], 0);
    let v = a.ok("POST", "/player/next", json!({})).await;
    assert_eq!(v["current"], 1);
    let v = a.ok("POST", "/player/pause", Value::Null).await;
    assert_eq!(v["state"], "paused");
    let v = a.ok("POST", "/player/toggle", Value::Null).await;
    assert_eq!(v["state"], "playing");
    let v = a
        .ok("POST", "/player/seek", json!({"position_ms": 1000}))
        .await;
    assert_eq!(v["position_ms"], 1000);
    let v = a.ok("POST", "/player/volume", json!({"volume": 40})).await;
    assert_eq!(v["volume"], 40);
    let v = a.ok("POST", "/player/loop", Value::Null).await;
    assert_eq!(v["loop"], true);
    let v = a
        .ok("POST", "/player/loop", json!({"enabled": false}))
        .await;
    assert_eq!(v["loop"], false);
    let v = a.ok("POST", "/player/prev", Value::Null).await;
    assert_eq!(v["state"], "playing");
    let v = a.ok("POST", "/player/stop", Value::Null).await;
    assert_eq!(v["state"], "stopped");

    let first = a.id("a.wav").await;
    let second = a.id("b.wav").await;
    let playing = a
        .ok(
            "POST",
            "/player/play-songs",
            json!({"songs": [second, first]}),
        )
        .await;
    assert_eq!(playing["song"]["id"], second);
    assert_eq!(
        a.err(
            "POST",
            "/player/play-songs",
            json!({"songs": [first, 99999]})
        )
        .await,
        e(404, "not_found")
    );
    let queue = a.ok("GET", "/queue", Value::Null).await;
    assert_eq!(queue["songs"][0]["id"], second);
    assert_eq!(queue["songs"][1]["id"], first);

    assert_eq!(
        a.err("POST", "/player/seek", Value::Null).await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("POST", "/player/volume", json!({"volume": "x"}))
            .await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("POST", "/player/volume", json!({"volume": 101}))
            .await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("POST", "/player/play", json!({"tags": "jazz"})).await,
        e(422, "no_match")
    );
    assert_eq!(
        a.err("POST", "/player/next", json!({"bogus": 1})).await,
        e(400, "invalid_params")
    );
}

#[tokio::test]
async fn queue_routes() {
    let a = app(&["a.wav", "b.wav"]).await;
    let id = a.id("b.wav").await;
    let v = a
        .ok("POST", "/queue", json!({"songs": [id], "position": "now"}))
        .await;
    assert_eq!(v["current"], 0);
    assert_eq!(v["songs"][0]["id"], id);
    let v = a.ok("GET", "/queue", Value::Null).await;
    assert_eq!(v["songs"].as_array().unwrap().len(), 1);
    assert_eq!(
        a.err("POST", "/queue", json!({"tags": "nope"})).await,
        e(422, "no_match")
    );
    assert_eq!(
        a.err("POST", "/queue", json!({"songs": [999]})).await,
        e(404, "not_found")
    );
    let other = a.id("a.wav").await;
    a.ok("POST", "/queue", json!({"songs": [other]})).await;
    let v = a.ok("POST", "/player/jump", json!({"index": 1})).await;
    assert_eq!(
        (v["current"].as_u64(), &v["song"]["id"]),
        (Some(1), &json!(other))
    );
    let v = a
        .ok("POST", "/queue/move", json!({"from": 1, "to": 0}))
        .await;
    assert_eq!(
        (v["current"].as_u64(), &v["songs"][0]["id"]),
        (Some(0), &json!(other))
    );
    a.ok("POST", "/queue", json!({"songs": [other, other]}))
        .await;
    assert_eq!(
        a.err("POST", "/queue/remove", json!({"indices": [0, 9]}))
            .await,
        e(400, "invalid_params")
    );
    let v = a
        .ok("POST", "/queue/remove", json!({"indices": [3, 2]}))
        .await;
    assert_eq!(v["songs"].as_array().unwrap().len(), 2);
    let v = a.ok("DELETE", "/queue/1", Value::Null).await;
    assert_eq!(v["songs"].as_array().unwrap().len(), 1);
    assert_eq!(
        a.err("DELETE", "/queue/7", Value::Null).await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("DELETE", "/queue/x", Value::Null).await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("POST", "/player/jump", json!({"index": 3})).await,
        e(400, "invalid_params")
    );
    let v = a.ok("DELETE", "/queue", Value::Null).await;
    assert_eq!(v, json!({"current": null, "songs": []}));
}

#[tokio::test]
async fn playlist_routes() {
    let a = app(&["a.wav", "b.wav"]).await;
    let (sa, sb) = (a.id("a.wav").await, a.id("b.wav").await);
    assert_eq!(
        a.err("POST", "/playlists/save", json!({})).await,
        e(400, "invalid_params")
    );
    a.ok("POST", "/queue", json!({"songs": [sa, sb]})).await;
    let v = a
        .ok("POST", "/playlists/save", json!({"name": "Road trip"}))
        .await;
    let id = v["id"].as_i64().unwrap();
    assert_eq!((&v["name"], &v["songs"]), (&json!("Road trip"), &json!(2)));
    assert_eq!(
        a.err("POST", "/playlists/save", json!({"name": "ROAD TRIP"}))
            .await,
        e(409, "name_taken")
    );
    let v = a.ok("GET", "/queue", Value::Null).await;
    assert_eq!(
        v["playlist"],
        json!({"id": id, "name": "Road trip", "dirty": false})
    );

    let v = a.ok("GET", "/playlists", Value::Null).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let v = a.ok("GET", &format!("/playlists/{id}"), Value::Null).await;
    assert_eq!(v["info"]["id"], id);
    assert_eq!(v["songs"][1]["id"], sb);

    let v = a
        .ok("POST", &format!("/playlists/{id}/append"), json!({}))
        .await;
    assert_eq!(v["songs"].as_array().unwrap().len(), 4);
    assert_eq!(v["playlist"]["dirty"], true);
    let v = a.ok("POST", "/playlists/save", json!({})).await;
    assert_eq!(v["songs"], 4);
    let v = a
        .ok("POST", &format!("/playlists/{id}/open"), json!({}))
        .await;
    assert_eq!(
        (&v["current"], &v["playlist"]["dirty"]),
        (&json!(0), &json!(false))
    );

    let v = a
        .ok(
            "POST",
            &format!("/playlists/{id}/rename"),
            json!({"name": "Summer"}),
        )
        .await;
    assert_eq!(v["name"], "Summer");
    a.ok("DELETE", &format!("/playlists/{id}"), Value::Null)
        .await;
    let v = a.ok("GET", "/queue", Value::Null).await;
    assert!(v.get("playlist").is_none(), "{v}");
    assert_eq!(
        a.err("GET", &format!("/playlists/{id}"), Value::Null).await,
        e(404, "not_found")
    );
    assert_eq!(
        a.err("DELETE", "/playlists/x", Value::Null).await,
        e(400, "invalid_params")
    );
}

#[tokio::test]
async fn library_routes() {
    let a = app(&["x/a.wav", "x/b.wav", "y/c.wav"]).await;
    let v = a
        .ok("GET", "/library/songs?limit=1&q=x%2F", Value::Null)
        .await;
    assert_eq!(v["total"], 2);
    assert_eq!(v["songs"].as_array().unwrap().len(), 1);
    assert_eq!(
        a.err("GET", "/library/songs?limit=abc", Value::Null).await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("GET", "/library/songs?bogus=1", Value::Null).await,
        e(400, "invalid_params")
    );

    let id = a.id("x/a.wav").await;
    let v = a
        .ok("GET", &format!("/library/songs/{id}"), Value::Null)
        .await;
    assert_eq!(
        (v["path"].as_str(), &v["lyrics"]),
        (Some("x/a.wav"), &Value::Null)
    );
    assert_eq!(
        a.err("GET", "/library/songs/999", Value::Null).await,
        e(404, "not_found")
    );
    assert_eq!(
        a.err("GET", "/library/songs/abc", Value::Null).await,
        e(400, "invalid_params")
    );

    let tags = format!("/library/songs/{id}/tags");
    let v = a.ok("PUT", &tags, json!({"tags": ["Rock", "live"]})).await;
    assert_eq!(v["tags"], json!(["live", "rock"]));
    // Path segments are percent-decoded.
    let v = a
        .ok("POST", &format!("{tags}/Hip%20Hop"), Value::Null)
        .await;
    assert_eq!(v["tags"], json!(["hip hop", "live", "rock"]));
    let v = a.ok("DELETE", &format!("{tags}/rock"), Value::Null).await;
    assert_eq!(v["tags"], json!(["hip hop", "live"]));
    assert_eq!(
        a.err("POST", &format!("{tags}/a%7Cb"), Value::Null).await,
        e(400, "invalid_params")
    );
    assert_eq!(
        a.err("PUT", &tags, Value::Null).await,
        e(400, "invalid_params")
    );

    let v = a
        .ok(
            "PUT",
            &format!("/library/songs/{id}/lyrics"),
            json!({"text": "hello"}),
        )
        .await;
    assert_eq!(
        v["lyrics"],
        json!({"text": "hello", "format": "plain", "source": "user", "needs_sync": false})
    );

    let v = a
        .ok(
            "POST",
            &format!("/library/songs/{id}/lyrics/fetch"),
            json!({}),
        )
        .await;
    assert_eq!(v["result"], "kept");
    assert_eq!(v["detail"]["lyrics"]["text"], "hello");
    let v = a
        .ok(
            "POST",
            &format!("/library/songs/{id}/lyrics/synced"),
            json!({}),
        )
        .await;
    assert_eq!(v["lyrics"]["needs_sync"], false);

    let v = a
        .ok(
            "PATCH",
            &format!("/library/songs/{id}"),
            json!({"artist": "Band", "year": 2001}),
        )
        .await;
    assert_eq!(v["file_written"], true);
    assert_eq!(
        (&v["song"]["artist"], &v["song"]["year"]),
        (&json!("Band"), &json!(2001))
    );
    assert_eq!(
        a.err(
            "PATCH",
            &format!("/library/songs/{id}"),
            json!({"bogus": 1})
        )
        .await,
        e(400, "invalid_params")
    );

    let v = a.ok("GET", "/library/songs?tags=live", Value::Null).await;
    assert_eq!(v["total"], 1);
    let v = a.ok("GET", "/library/tags", Value::Null).await;
    assert_eq!(
        v,
        json!([{"tag": "hip hop", "count": 1}, {"tag": "live", "count": 1}])
    );
    let v = a.ok("POST", "/library/rescan", Value::Null).await;
    assert_eq!(v["unchanged"], 3);

    // play stats
    let v = a
        .ok(
            "GET",
            "/library/songs?sort=most_played&played=false",
            Value::Null,
        )
        .await;
    assert_eq!(v["total"], 3);
    assert_eq!(v["songs"][0]["play_count"], 0);
    assert_eq!(v["songs"][0]["last_played"], Value::Null);
    let v = a.ok("GET", "/library/songs?played=true", Value::Null).await;
    assert_eq!(v["total"], 0);
    assert_eq!(
        a.err("GET", "/library/songs?sort=loudest", Value::Null)
            .await,
        e(400, "invalid_params")
    );
    let v = a
        .ok(
            "POST",
            &format!("/library/songs/{id}/plays/reset"),
            Value::Null,
        )
        .await;
    assert_eq!((&v["id"], &v["play_count"]), (&json!(id), &json!(0)));
    assert_eq!(
        a.err("POST", "/library/songs/999/plays/reset", Value::Null)
            .await,
        e(404, "not_found")
    );
}

#[tokio::test]
async fn settings_routes() {
    let a = app(&[]).await;
    let v = a.ok("GET", "/settings", Value::Null).await;
    assert_eq!(v["port"], 7373);
    let v = a.ok("PUT", "/settings", json!({"volume": 12})).await;
    assert_eq!(v["volume"], 12);
    assert_eq!(a.ok("GET", "/status", Value::Null).await["volume"], 12);
    assert_eq!(
        a.err("PUT", "/settings", json!({"port": 1})).await,
        e(400, "invalid_params")
    );
}

#[tokio::test]
async fn provider_and_download_routes() {
    let a = app(&[]).await;
    let v = a.ok("GET", "/providers", Value::Null).await;
    // Unknown status fields are omitted.
    assert_eq!(
        v,
        json!([{"name": "fake", "available": true, "version": "1.0", "message": "note"}])
    );
    let v = a
        .ok("GET", "/providers/fake/search?q=hit&limit=2", Value::Null)
        .await;
    assert_eq!(v[1]["id"], "hit1");
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(
        a.err("GET", "/providers/nope/search?q=x", Value::Null)
            .await,
        e(404, "not_found")
    );
    assert_eq!(
        a.err("GET", "/providers/fake/search?q=fail", Value::Null)
            .await,
        e(502, "provider_failed")
    );
    assert_eq!(
        a.err("GET", "/providers/fake/search", Value::Null).await,
        e(400, "invalid_params")
    );

    let v = a.ok("POST", "/providers/fake/update", Value::Null).await;
    assert_eq!(v["update"]["running"], true);

    let job = a
        .ok(
            "POST",
            "/downloads",
            json!({"provider": "fake", "id": "hit0"}),
        )
        .await;
    assert_eq!(job["track"]["id"], "hit0");
    assert_eq!(job["state"], "queued");
    assert_eq!(
        a.err("POST", "/downloads", json!({"provider": "fake"}))
            .await,
        e(400, "invalid_params")
    );
    // The fake download finishes almost at once.
    let mut jobs = Value::Null;
    for _ in 0..100 {
        jobs = a.ok("GET", "/downloads", Value::Null).await;
        if jobs[0]["state"] == "done" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(jobs[0]["state"], "done", "{jobs}");
    assert_eq!(jobs[0]["path"], "downloads/hit0.wav");

    // Done job reused, its song enqueued at once.
    let job = a
        .ok(
            "POST",
            "/downloads",
            json!({"provider": "fake", "id": "hit0", "enqueue": "end"}),
        )
        .await;
    assert_eq!(job["state"], "done");
    let q = a.ok("GET", "/queue", Value::Null).await;
    assert_eq!(q["songs"][0]["path"], "downloads/hit0.wav");
    assert_eq!(
        a.err(
            "POST",
            "/downloads",
            json!({"provider": "fake", "id": "x", "enqueue": "later"})
        )
        .await,
        e(400, "invalid_params")
    );
}

#[tokio::test]
async fn bad_bodies_and_unknown_routes() {
    let a = app(&[]).await;
    let (status, v) = a.send("POST", "/player/seek", "[1]", &[]).await;
    assert_eq!(
        (status.as_u16(), &v["error"]["code"]),
        (400, &json!("invalid_request"))
    );
    let (status, v) = a.send("POST", "/player/seek", "{oops", &[]).await;
    assert_eq!(
        (status.as_u16(), &v["error"]["code"]),
        (400, &json!("invalid_request"))
    );
    // No content type needed (curl -d sends form encoding).
    let (status, _) = a
        .send(
            "POST",
            "/player/volume",
            r#"{"volume": 5}"#,
            &[("content-type", "application/x-www-form-urlencoded")],
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    assert_eq!(
        a.err("GET", "/nope", Value::Null).await,
        e(404, "not_found")
    );
    let (status, _) = a.send("GET", "/player/play", "", &[]).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn guard_rejects_foreign_host_and_origin() {
    let a = app(&[]).await;
    for headers in [
        vec![("host", "evil.com")],
        vec![("host", "evil.com:7373")],
        vec![("host", "")],
        vec![("origin", "http://evil.com")],
        vec![("origin", "null")],
    ] {
        for uri in ["/status", "/nope"] {
            let (status, v) = a.send("GET", uri, "", &headers).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?} {uri}");
            assert_eq!(v["error"]["code"], "forbidden");
        }
    }
    for headers in [
        vec![("host", "127.0.0.1:7373")],
        vec![("host", "[::1]:7373")],
        vec![("origin", "http://localhost:7373")],
    ] {
        let (status, _) = a.send("GET", "/status", "", &headers).await;
        assert_eq!(status, StatusCode::OK, "{headers:?}");
    }
}

#[tokio::test]
async fn index_endpoints() {
    let a = app(&[]).await;
    for uri in ["/", "/llms.txt"] {
        let resp = a
            .app
            .clone()
            .oneshot(
                Request::get(uri)
                    .header(header::HOST, "localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(
            resp.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/markdown")
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let md = String::from_utf8(body.to_vec()).unwrap();
        assert!(md.contains("Base URL: http://127.0.0.1:7373"), "{md}");
        assert!(md.contains("### `POST /player/play`"));
    }
    let v = a.ok("GET", "/openapi.json", Value::Null).await;
    assert_eq!(v["openapi"], "3.0.3");
    assert_eq!(v["paths"]["/queue"]["delete"]["x-ws-method"], "queue.clear");
}

#[tokio::test]
async fn daemon_routes() {
    let a = app(&[]).await;
    let v = a.ok("GET", "/daemon", Value::Null).await;
    assert_eq!(v["name"], "yamp");
    assert_eq!(v["pid"], std::process::id());
    assert_eq!(
        a.ok("POST", "/daemon/shutdown", Value::Null).await,
        json!({})
    );
}
