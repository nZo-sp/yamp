//! `GET /ws`: the WebSocket protocol. On connect the client gets a `snapshot` event, then
//! every event, and may send requests (`{"id", "method", "params"}`) at any time; each gets
//! one response (`{"id", "result" | "error"}`). Requests run concurrently, so responses can
//! come out of order and interleaved with events.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::{broadcast, mpsc};
use yamp_proto::{ApiError, ErrorCode, Event, Request, Response as WsResponse};

use crate::dispatch::{Dispatcher, Push};

/// Responses waiting to be written, per client.
const RESPONSE_CAPACITY: usize = 64;

pub async fn handler(ws: WebSocketUpgrade, State(d): State<Dispatcher>) -> Response {
    ws.on_upgrade(move |socket| client(socket, d))
}

async fn client(mut socket: WebSocket, d: Dispatcher) {
    // Subscribe first, so nothing between the snapshot and the first event is lost.
    let mut events = d.subscribe();
    if send_snapshot(&mut socket, &d).await.is_err() {
        return;
    }
    let (resp_tx, mut resp_rx) = mpsc::channel::<WsResponse>(RESPONSE_CAPACITY);
    loop {
        let out = tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(text))) => {
                    start_request(&d, text.as_str(), resp_tx.clone());
                    continue;
                }
                Some(Ok(Message::Binary(_))) => WsResponse::err(
                    None,
                    ApiError::new(ErrorCode::InvalidRequest, "send JSON text messages"),
                ),
                // Pongs are sent by the library.
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
            },
            Some(resp) = resp_rx.recv() => resp,
            push = events.recv() => match push {
                Ok(Push::Event(ev)) => {
                    if send_json(&mut socket, &ev).await.is_err() {
                        return;
                    }
                    continue;
                }
                // Missed events (this client is slow, or upstream lost some): a fresh
                // snapshot replaces them, so a slow client never needs an unbounded buffer.
                Ok(Push::Resync) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    if send_snapshot(&mut socket, &d).await.is_err() {
                        return;
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if send_json(&mut socket, &out).await.is_err() {
            return;
        }
    }
}

/// Parses and dispatches one request on its own task; the response goes to `reply`.
fn start_request(d: &Dispatcher, text: &str, reply: mpsc::Sender<WsResponse>) {
    let req = Request::parse(text);
    let d = d.clone();
    tokio::spawn(async move {
        let resp = match req {
            Ok(Request { id, method }) => match d.dispatch(method).await {
                Ok(v) => WsResponse::ok(id, v),
                Err(e) => WsResponse::err(Some(id), e),
            },
            Err(resp) => resp,
        };
        // The client may be gone.
        let _ = reply.send(resp).await;
    });
}

async fn send_snapshot(socket: &mut WebSocket, d: &Dispatcher) -> Result<(), ()> {
    match d.snapshot().await {
        Ok(s) => send_json(socket, &Event::Snapshot(Box::new(s))).await,
        Err(e) => {
            tracing::warn!("ws snapshot: {e}");
            Err(())
        }
    }
}

async fn send_json(socket: &mut WebSocket, v: &impl serde::Serialize) -> Result<(), ()> {
    let text = serde_json::to_string(v).map_err(|_| ())?;
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| ())
}
