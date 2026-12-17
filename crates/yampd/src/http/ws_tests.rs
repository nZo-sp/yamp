use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use yamp_proto::Event;

use super::*;
use crate::testutil::{TestDaemon, daemon};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A real server on an ephemeral port.
async fn server(songs: &[&str]) -> (TestDaemon, SocketAddr) {
    let t = daemon(songs).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, t.d.clone(), std::future::pending()));
    (t, addr)
}

async fn connect(addr: SocketAddr) -> Ws {
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    ws
}

async fn recv(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("message")
            .unwrap()
            .unwrap();
        match msg {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

/// Reads until the response with `id`, returning it and the events seen before it
/// (position ticks skipped).
async fn response(ws: &mut Ws, id: u64) -> (Value, Vec<Value>) {
    let mut events = Vec::new();
    loop {
        let v = recv(ws).await;
        if v["id"] == id {
            return (v, events);
        }
        if v["event"] != "position" {
            events.push(v);
        }
    }
}

/// The data of the first event named `name` in `seen`, else reads until one arrives.
async fn event_after(ws: &mut Ws, seen: &[Value], name: &str) -> Value {
    match seen.iter().find(|v| v["event"] == name) {
        Some(v) => v["data"].clone(),
        None => event(ws, name).await,
    }
}

/// Reads until an event named `name`.
async fn event(ws: &mut Ws, name: &str) -> Value {
    loop {
        let v = recv(ws).await;
        if v["event"] == name {
            return v["data"].clone();
        }
    }
}

#[tokio::test]
async fn snapshot_requests_and_events() {
    let (_t, addr) = server(&["a.wav", "b.wav"]).await;
    let mut ws = connect(addr).await;
    let snap = recv(&mut ws).await;
    assert_eq!(snap["event"], "snapshot");
    assert_eq!(snap["data"]["status"]["state"], "stopped");
    assert_eq!(snap["data"]["queue"], json!({"current": null, "songs": []}));

    send(&mut ws, json!({"id": 1, "method": "player.play"})).await;
    let (resp, seen) = response(&mut ws, 1).await;
    assert_eq!(resp["result"]["state"], "playing");
    let song = resp["result"]["song"].clone();
    let track = event_after(&mut ws, &seen, "track_changed").await;
    assert_eq!(track["song"], song);

    // A second client starts from a snapshot of the current state.
    let mut ws2 = connect(addr).await;
    let snap = recv(&mut ws2).await;
    assert_eq!(snap["data"]["status"]["state"], "playing");
    assert_eq!(snap["data"]["status"]["song"], song);
    assert_eq!(snap["data"]["queue"]["songs"].as_array().unwrap().len(), 2);

    // Events reach every client.
    let id = song["id"].as_i64().unwrap();
    send(
        &mut ws,
        json!({"id": 2, "method": "library.add_tag", "params": {"id": id, "tag": "Rock"}}),
    )
    .await;
    let (resp, seen) = response(&mut ws, 2).await;
    assert_eq!(resp["result"]["tags"], json!(["rock"]));
    let updated = event_after(&mut ws, &seen, "song_updated").await;
    assert_eq!(updated["tags"], json!(["rock"]));
    let updated = event(&mut ws2, "song_updated").await;
    assert_eq!(updated["tags"], json!(["rock"]));

    send(
        &mut ws,
        json!({"id": 3, "method": "player.volume", "params": {"volume": 15}}),
    )
    .await;
    let volume = event(&mut ws2, "volume_changed").await;
    assert_eq!(volume, json!({"volume": 15}));

    // Errors.
    send(&mut ws, json!({"id": 4, "method": "player.dance"})).await;
    let (resp, _) = response(&mut ws, 4).await;
    assert_eq!(resp["error"]["code"], "unknown_method");
    send(
        &mut ws,
        json!({"id": 5, "method": "player.seek", "params": {}}),
    )
    .await;
    let (resp, _) = response(&mut ws, 5).await;
    assert_eq!(resp["error"]["code"], "invalid_params");
    ws.send(Message::Text("garbage".into())).await.unwrap();
    loop {
        let v = recv(&mut ws).await;
        if v.get("error").is_some() {
            assert_eq!(v["id"], Value::Null);
            assert_eq!(v["error"]["code"], "invalid_request");
            break;
        }
    }
}

#[tokio::test]
async fn lagging_client_gets_a_fresh_snapshot() {
    let (t, addr) = server(&["a.wav"]).await;
    let mut ws = connect(addr).await;
    assert_eq!(recv(&mut ws).await["event"], "snapshot");
    // Wait until the server side is idle in its loop, then overflow its event buffer
    // without yielding (current-thread runtime: the server can't run meanwhile).
    send(&mut ws, json!({"id": 1, "method": "status"})).await;
    response(&mut ws, 1).await;
    for i in 0..300 {
        t.d.emit(Event::Position { position_ms: i });
    }
    let first = recv(&mut ws).await;
    assert_eq!(first["event"], "snapshot", "{first}");
    // Then the events still buffered: the newest 256 (capacity).
    let next = recv(&mut ws).await;
    assert_eq!(
        next,
        json!({"event": "position", "data": {"position_ms": 44}})
    );
}

#[tokio::test]
async fn cross_origin_websocket_is_rejected() {
    let (_t, addr) = server(&[]).await;
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("origin", "http://evil.com".parse().unwrap());
    let err = tokio_tungstenite::connect_async(req).await.unwrap_err();
    match err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status(), 403)
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn spectrum_is_per_connection_and_only_while_playing() {
    let (t, addr) = server(&["a.wav"]).await;
    let mut ws = connect(addr).await;
    let mut other = connect(addr).await;
    assert_eq!(recv(&mut ws).await["event"], "snapshot");
    assert_eq!(recv(&mut other).await["event"], "snapshot");

    // Bad rates.
    send(
        &mut ws,
        json!({"id": 1, "method": "spectrum.subscribe", "params": {"fps": 31}}),
    )
    .await;
    let (resp, _) = response(&mut ws, 1).await;
    assert_eq!(resp["error"]["code"], "invalid_params");
    send(&mut ws, json!({"id": 2, "method": "spectrum.subscribe"})).await;
    let (resp, _) = response(&mut ws, 2).await;
    assert_eq!(resp["error"]["code"], "invalid_params");

    // Subscribed while stopped: nothing.
    send(
        &mut ws,
        json!({"id": 3, "method": "spectrum.subscribe", "params": {"fps": 30}}),
    )
    .await;
    let (resp, _) = response(&mut ws, 3).await;
    assert_eq!(resp["result"], json!({}));
    tokio::time::sleep(Duration::from_millis(200)).await;
    send(&mut ws, json!({"id": 4, "method": "status"})).await;
    let (_, seen) = response(&mut ws, 4).await;
    assert!(seen.iter().all(|v| v["event"] != "spectrum"), "{seen:?}");

    // Playing: frames of 64 bands and the left/right peaks.
    send(&mut other, json!({"id": 1, "method": "player.play"})).await;
    response(&mut other, 1).await;
    let frame = event(&mut ws, "spectrum").await;
    assert_eq!(
        frame["bands"].as_array().unwrap().len(),
        yamp_proto::SPECTRUM_BANDS
    );
    assert_eq!(frame["peaks"].as_array().unwrap().len(), 2);
    event(&mut ws, "spectrum").await;

    // The other connection never subscribed.
    tokio::time::sleep(Duration::from_millis(200)).await;
    send(&mut other, json!({"id": 2, "method": "status"})).await;
    let (_, seen) = response(&mut other, 2).await;
    assert!(seen.iter().all(|v| v["event"] != "spectrum"), "{seen:?}");

    // fps 0 turns it off: nothing after the reply.
    send(
        &mut ws,
        json!({"id": 5, "method": "spectrum.subscribe", "params": {"fps": 0}}),
    )
    .await;
    response(&mut ws, 5).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    send(&mut ws, json!({"id": 6, "method": "status"})).await;
    let (_, seen) = response(&mut ws, 6).await;
    assert!(seen.iter().all(|v| v["event"] != "spectrum"), "{seen:?}");

    // Over the dispatcher (REST path) it is refused.
    let err =
        t.d.dispatch(Method::SpectrumSubscribe { fps: 10 })
            .await
            .unwrap_err();
    assert_eq!(err.code, yamp_proto::ErrorCode::InvalidRequest);
    let err =
        t.d.dispatch(Method::SpectrumSubscribe { fps: 99 })
            .await
            .unwrap_err();
    assert_eq!(err.code, yamp_proto::ErrorCode::InvalidParams);
}

#[tokio::test]
async fn eq_preview_ends_when_its_connection_closes() {
    let (_t, addr) = server(&["a.wav"]).await;
    let mut ws = connect(addr).await;
    let mut other = connect(addr).await;
    let snap = recv(&mut ws).await;
    assert_eq!(snap["data"]["eq"]["preview"], false);
    recv(&mut other).await;

    let curve = serde_json::to_value(yamp_proto::EqCurve::default()).unwrap();
    send(
        &mut ws,
        json!({"id": 1, "method": "eq.preview", "params": {"curve": curve}}),
    )
    .await;
    let (resp, _) = response(&mut ws, 1).await;
    assert_eq!(resp["result"]["preview"], true);
    let ev = event(&mut other, "eq_changed").await;
    assert_eq!(ev["preview"], true);

    ws.close(None).await.unwrap();
    let ev = event(&mut other, "eq_changed").await;
    assert_eq!(ev["preview"], false);
}
