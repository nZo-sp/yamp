//! End-to-end: a real server on an ephemeral port (generated WAVs, null output), driven over
//! HTTP while a WebSocket client checks the events.

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

use crate::testutil::daemon;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Minimal HTTP/1.1 client: one request per connection.
async fn http(addr: SocketAddr, verb: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "{verb} {path} HTTP/1.1\r\nHost: localhost:7373\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    conn.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    conn.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    assert!(
        !head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "{head}"
    );
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn ok(addr: SocketAddr, verb: &str, path: &str, body: Option<Value>) -> Value {
    let (status, v) = http(addr, verb, path, body).await;
    assert_eq!(status, 200, "{verb} {path}: {v}");
    v
}

/// A WS client that keeps events it hasn't been asked for yet, so waits don't depend on
/// the order in which events arrive.
struct Events {
    ws: Ws,
    pending: Vec<Value>,
}

impl Events {
    /// The data of the first event named `name` that satisfies `pred` (buffered or new).
    async fn wait(&mut self, name: &str, mut pred: impl FnMut(&Value) -> bool) -> Value {
        let mut hit = |v: &Value| v["event"] == name && pred(&v["data"]);
        if let Some(i) = self.pending.iter().position(&mut hit) {
            return self.pending.remove(i)["data"].clone();
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let msg = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .unwrap_or_else(|_| panic!("no {name} event; pending: {:?}", self.pending))
                .unwrap()
                .unwrap();
            let Message::Text(t) = msg else { continue };
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if hit(&v) {
                return v["data"].clone();
            }
            if v["event"] != "position" {
                self.pending.push(v);
            }
        }
    }
}

#[tokio::test]
async fn http_commands_drive_ws_events() {
    let t = daemon(&["a.wav", "b.wav", "c.wav"]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(crate::http::serve(
        listener,
        t.d.clone(),
        std::future::pending(),
    ));

    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let mut ws = Events {
        ws,
        pending: Vec::new(),
    };
    let snap = ws.wait("snapshot", |_| true).await;
    assert_eq!(snap["status"]["state"], "stopped");

    let songs = ok(addr, "GET", "/library/songs", None).await;
    let id = |path: &str| {
        songs["songs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["path"] == path)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (a, c) = (id("a.wav"), id("c.wav"));

    // play: the whole library, shuffled.
    let st = ok(addr, "POST", "/player/play", None).await;
    assert_eq!(
        (st["state"].as_str(), st["current"].as_u64()),
        (Some("playing"), Some(0))
    );
    ws.wait("status_changed", |d| d["state"] == "playing").await;
    let q = ws.wait("queue_changed", |_| true).await;
    assert_eq!(q["songs"].as_array().unwrap().len(), 3);
    ws.wait("position", |d| d["position_ms"].as_u64() > Some(0))
        .await;

    // next
    let st = ok(addr, "POST", "/player/next", None).await;
    assert_eq!(st["current"], 1);
    let tr = ws.wait("track_changed", |d| d["index"] == 1).await;
    assert_eq!(tr["song"], st["song"]);

    // enqueue now: inserted after the current song and played at once.
    let q = ok(
        addr,
        "POST",
        "/queue",
        Some(json!({"songs": [c], "position": "now"})),
    )
    .await;
    assert_eq!(
        (q["current"].as_u64(), q["songs"].as_array().unwrap().len()),
        (Some(2), 4)
    );
    let tr = ws.wait("track_changed", |d| d["index"] == 2).await;
    assert_eq!(tr["song"]["id"], c);

    // queue editing: jump, move, remove.
    let st = ok(addr, "POST", "/player/jump", Some(json!({"index": 0}))).await;
    assert_eq!(st["current"], 0);
    let first = st["song"]["id"].clone();
    ws.wait("track_changed", |d| {
        d["index"] == 0 && d["song"]["id"] == first
    })
    .await;
    let q = ok(
        addr,
        "POST",
        "/queue/move",
        Some(json!({"from": 0, "to": 3})),
    )
    .await;
    assert_eq!(
        (q["current"].as_u64(), &q["songs"][3]["id"]),
        (Some(3), &first)
    );
    ws.wait("queue_changed", |d| d["current"] == 3).await;
    let q = ok(addr, "DELETE", "/queue/3", None).await;
    assert_eq!(q["songs"].as_array().unwrap().len(), 3);
    ws.wait("queue_changed", |d| {
        d["songs"].as_array().unwrap().len() == 3
    })
    .await;
    ws.wait("status_changed", |d| d["state"] == "stopped").await;

    // play rock,live: the queue is replaced by the matches.
    ok(
        addr,
        "PUT",
        &format!("/library/songs/{a}/tags"),
        Some(json!({"tags": ["rock"]})),
    )
    .await;
    let up = ok(addr, "POST", &format!("/library/songs/{a}/tags/live"), None).await;
    assert_eq!(up["tags"], json!(["live", "rock"]));
    let ev = ws
        .wait("song_updated", |d| d["tags"].as_array().unwrap().len() == 2)
        .await;
    assert_eq!(ev["id"], a);
    let st = ok(
        addr,
        "POST",
        "/player/play",
        Some(json!({"tags": "rock,live"})),
    )
    .await;
    assert_eq!(st["song"]["id"], a);
    let q = ws
        .wait("queue_changed", |d| {
            d["songs"].as_array().unwrap().len() == 1
        })
        .await;
    assert_eq!(q["songs"][0]["tags"], json!(["live", "rock"]));
    assert_eq!(
        http(addr, "POST", "/player/play", Some(json!({"tags": "jazz"})))
            .await
            .0,
        422
    );

    // lyrics edit
    let detail = ok(
        addr,
        "PUT",
        &format!("/library/songs/{a}/lyrics"),
        Some(json!({"text": "[00:01.00]hello", "format": "lrc"})),
    )
    .await;
    assert_eq!(detail["lyrics"]["format"], "lrc");
    ws.wait("song_updated", |d| d["id"] == a).await;
    let got = ok(addr, "GET", &format!("/library/songs/{a}"), None).await;
    assert_eq!(got["lyrics"]["text"], "[00:01.00]hello");

    // clear
    let q = ok(addr, "DELETE", "/queue", None).await;
    assert_eq!(q, json!({"current": null, "songs": []}));
    ws.wait("status_changed", |d| d["state"] == "stopped").await;
    ws.wait("queue_changed", |d| d["songs"] == json!([])).await;
    let st = ok(addr, "GET", "/status", None).await;
    assert_eq!(
        (st["state"].as_str(), &st["song"]),
        (Some("stopped"), &Value::Null)
    );
}

#[tokio::test]
async fn playlists_over_http_and_ws() {
    let t = daemon(&["a.wav", "b.wav"]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(crate::http::serve(
        listener,
        t.d.clone(),
        std::future::pending(),
    ));
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let mut ws = Events {
        ws,
        pending: Vec::new(),
    };
    let snap = ws.wait("snapshot", |_| true).await;
    assert_eq!(snap["playlists"], Value::Null);

    let songs = ok(addr, "GET", "/library/songs", None).await;
    let ids: Vec<i64> = songs["songs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_i64().unwrap())
        .collect();
    ok(addr, "POST", "/queue", Some(json!({"songs": ids}))).await;

    // Save as → playlists_changed, and the queue becomes linked.
    let info = ok(
        addr,
        "POST",
        "/playlists/save",
        Some(json!({"name": "Mix"})),
    )
    .await;
    let id = info["id"].clone();
    let list = ws.wait("playlists_changed", |_| true).await;
    assert_eq!(list, json!([info]));
    let linked = json!({"id": id, "name": "Mix", "dirty": false});
    ws.wait("queue_changed", |d| d["playlist"] == linked).await;

    // Open → queue_changed with the link.
    ok(addr, "DELETE", "/queue", None).await;
    ws.wait("queue_changed", |d| d["playlist"].is_null()).await;
    let q = ok(addr, "POST", &format!("/playlists/{id}/open"), None).await;
    assert_eq!(q["playlist"], linked);
    ws.wait("queue_changed", |d| d["playlist"] == linked).await;

    // Edit → dirty.
    ok(
        addr,
        "POST",
        "/queue/move",
        Some(json!({"from": 1, "to": 0})),
    )
    .await;
    ws.wait("queue_changed", |d| d["playlist"]["dirty"] == true)
        .await;
}
