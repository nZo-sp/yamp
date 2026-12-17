//! `GET /ws`: the WebSocket protocol. On connect the client gets a `snapshot` event, then
//! every event, and may send requests (`{"id", "method", "params"}`) at any time; each gets
//! one response (`{"id", "result" | "error"}`). Requests run concurrently, so responses can
//! come out of order and interleaved with events.
//!
//! `spectrum.subscribe` is handled here, per connection: while the player is Playing and
//! the rate is non-zero, a timer sends this client `spectrum` events (only when new audio
//! was analysed). No timer runs otherwise.
//!
//! `eq.preview` is handled here too: the connection that sent it owns the preview, which
//! ends when that connection closes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::sync::{broadcast, mpsc};
use tokio::time::{Interval, MissedTickBehavior};
use yamp_proto::{
    ApiError, ErrorCode, Event, Method, PlaybackState, Request, Response as WsResponse,
};

use crate::dispatch::{Dispatcher, Push, check_spectrum_fps};

/// Responses waiting to be written, per client.
const RESPONSE_CAPACITY: usize = 64;

/// Connection ids, for EQ preview ownership.
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

/// Ends this connection's EQ preview when the connection goes away, however it ends.
struct PreviewOwner {
    d: Dispatcher,
    id: u64,
}

impl Drop for PreviewOwner {
    fn drop(&mut self) {
        let (d, id) = (self.d.clone(), self.id);
        tokio::spawn(async move { d.eq_connection_closed(id).await });
    }
}

pub async fn handler(ws: WebSocketUpgrade, State(d): State<Dispatcher>) -> Response {
    ws.on_upgrade(move |socket| client(socket, d))
}

async fn client(mut socket: WebSocket, d: Dispatcher) {
    // Subscribe first, so nothing between the snapshot and the first event is lost.
    let mut events = d.subscribe();
    let owner = PreviewOwner {
        d: d.clone(),
        id: NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed),
    };
    let mut spectrum = SpectrumFeed::default();
    match send_snapshot(&mut socket, &d).await {
        Ok(state) => spectrum.set_state(state),
        Err(()) => return,
    }
    let (resp_tx, mut resp_rx) = mpsc::channel::<WsResponse>(RESPONSE_CAPACITY);
    loop {
        let out = tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(text))) => match Request::parse(text.as_str()) {
                    Ok(Request { id, method: Method::SpectrumSubscribe { fps } }) => {
                        match check_spectrum_fps(fps) {
                            Ok(()) => {
                                spectrum.set_fps(fps);
                                WsResponse::ok(id, serde_json::json!({}))
                            }
                            Err(e) => WsResponse::err(Some(id), e),
                        }
                    }
                    Ok(Request { id, method: Method::EqPreview { curve } }) => {
                        let (d, reply, conn) = (d.clone(), resp_tx.clone(), owner.id);
                        tokio::spawn(async move {
                            let resp = match d.eq_preview(conn, curve).await {
                                Ok(state) => WsResponse::ok(id, serde_json::to_value(state)
                                    .unwrap_or_default()),
                                Err(e) => WsResponse::err(Some(id), e),
                            };
                            let _ = reply.send(resp).await;
                        });
                        continue;
                    }
                    req => {
                        start_request(&d, req, resp_tx.clone());
                        continue;
                    }
                },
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
                    if let Event::StatusChanged { state } = &ev {
                        spectrum.set_state(*state);
                    }
                    if send_json(&mut socket, &ev).await.is_err() {
                        return;
                    }
                    continue;
                }
                // Missed events (this client is slow, or upstream lost some): a fresh
                // snapshot replaces them, so a slow client never needs an unbounded buffer.
                Ok(Push::Resync) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    match send_snapshot(&mut socket, &d).await {
                        Ok(state) => spectrum.set_state(state),
                        Err(()) => return,
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            () = spectrum.tick() => {
                let Some(frame) = d.player().spectrum().frame(&mut spectrum.seen) else {
                    continue;
                };
                let ev = Event::Spectrum {
                    bands: frame.bands.to_vec(),
                    peaks: Some(frame.peaks),
                };
                if send_json(&mut socket, &ev).await.is_err() {
                    return;
                }
                continue;
            },
        };
        if send_json(&mut socket, &out).await.is_err() {
            return;
        }
    }
}

/// One connection's spectrum subscription: a timer only while subscribed and playing.
#[derive(Default)]
struct SpectrumFeed {
    fps: u32,
    playing: bool,
    timer: Option<Interval>,
    /// Analyzer sample count at this client's last frame.
    seen: u64,
}

impl SpectrumFeed {
    fn set_fps(&mut self, fps: u32) {
        if fps != self.fps {
            self.fps = fps;
            self.retime();
        }
    }

    fn set_state(&mut self, state: PlaybackState) {
        let playing = state == PlaybackState::Playing;
        if playing != self.playing {
            self.playing = playing;
            self.retime();
        }
    }

    fn retime(&mut self) {
        self.timer = (self.playing && self.fps > 0).then(|| {
            let mut t = tokio::time::interval(Duration::from_secs(1) / self.fps);
            t.set_missed_tick_behavior(MissedTickBehavior::Delay);
            t
        });
    }

    /// Next frame time; never resolves without a timer.
    async fn tick(&mut self) {
        match &mut self.timer {
            Some(t) => {
                t.tick().await;
            }
            None => std::future::pending().await,
        }
    }
}

/// Parses and dispatches one request on its own task; the response goes to `reply`.
fn start_request(
    d: &Dispatcher,
    req: Result<Request, WsResponse>,
    reply: mpsc::Sender<WsResponse>,
) {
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

/// Sends a snapshot; returns its playback state.
async fn send_snapshot(socket: &mut WebSocket, d: &Dispatcher) -> Result<PlaybackState, ()> {
    match d.snapshot().await {
        Ok(s) => {
            let state = s.status.state;
            send_json(socket, &Event::Snapshot(Box::new(s))).await?;
            Ok(state)
        }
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
