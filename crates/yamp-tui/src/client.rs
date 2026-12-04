//! WebSocket client: one background task owns the connection, correlates request ids with
//! responses and reconnects with backoff. The app talks to it through [`Client`] and gets
//! everything back (connection changes, events, replies) on one channel as [`ClientMsg`].

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use yamp_proto::{ApiError, ErrorCode, Event, Method, Request, ServerMessage};

const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);

/// The result of one request.
pub type Reply = Result<Value, ApiError>;

/// What the connection task reports to the app. `T` is the app's tag for a request.
#[derive(Debug)]
pub enum ClientMsg<T> {
    Connected,
    /// The connection failed or dropped; the next attempt is in `retry_in`.
    Disconnected {
        error: String,
        retry_in: Duration,
    },
    Event(Event),
    Reply {
        tag: T,
        reply: Reply,
    },
}

/// Handle to the connection task. Dropping every clone stops the task.
#[derive(Clone)]
pub struct Client<T> {
    tx: mpsc::UnboundedSender<(Method, T)>,
}

impl<T: Send + 'static> Client<T> {
    /// Spawns the connection task for `url` (e.g. `ws://127.0.0.1:7373/ws`).
    pub fn spawn(url: String) -> (Self, mpsc::UnboundedReceiver<ClientMsg<T>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        tokio::spawn(connection_task(url, rx, out_tx));
        (Self { tx }, out_rx)
    }

    /// A client with no connection task: requests land in the returned receiver, so
    /// tests can see them synchronously.
    #[cfg(test)]
    pub fn capture() -> (Self, mpsc::UnboundedReceiver<(Method, T)>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }

    /// Sends a request; its reply comes back as `ClientMsg::Reply` with `tag`. While
    /// disconnected, the reply is an immediate `unavailable` error.
    pub fn request(&self, method: Method, tag: T) {
        // The task only ends when every Client is dropped, so this can't fail while
        // `self` exists.
        let _ = self.tx.send((method, tag));
    }
}

fn unavailable<T>(tag: T, why: &str) -> ClientMsg<T> {
    ClientMsg::Reply {
        tag,
        reply: Err(ApiError::new(ErrorCode::Unavailable, why)),
    }
}

async fn connection_task<T>(
    url: String,
    mut rx: mpsc::UnboundedReceiver<(Method, T)>,
    out: mpsc::UnboundedSender<ClientMsg<T>>,
) {
    let mut backoff = BACKOFF_MIN;
    loop {
        let error = match tokio_tungstenite::connect_async(url.as_str()).await {
            Ok((ws, _)) => {
                backoff = BACKOFF_MIN;
                if out.send(ClientMsg::Connected).is_err() {
                    return;
                }
                match session(ws, &mut rx, &out).await {
                    End::Quit => return,
                    End::Lost(error) => error,
                }
            }
            Err(e) => e.to_string(),
        };
        let msg = ClientMsg::Disconnected {
            error,
            retry_in: backoff,
        };
        if out.send(msg).is_err() {
            return;
        }
        // Wait out the backoff, failing requests at once instead of queueing them.
        let sleep = tokio::time::sleep(backoff);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => break,
                req = rx.recv() => match req {
                    Some((_, tag)) => {
                        if out.send(unavailable(tag, "not connected to the daemon")).is_err() {
                            return;
                        }
                    }
                    None => return,
                },
            }
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

enum End {
    /// The app is gone.
    Quit,
    /// The connection dropped.
    Lost(String),
}

async fn session<T, S>(
    ws: S,
    rx: &mut mpsc::UnboundedReceiver<(Method, T)>,
    out: &mpsc::UnboundedSender<ClientMsg<T>>,
) -> End
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    let mut pending: HashMap<u64, T> = HashMap::new();
    let mut next_id: u64 = 1;
    let end = loop {
        tokio::select! {
            msg = stream.next() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(_))) | None => break End::Lost("connection closed".into()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => break End::Lost(e.to_string()),
                };
                let to_app = match serde_json::from_str::<ServerMessage>(&text) {
                    Ok(ServerMessage::Event(ev)) => ClientMsg::Event(ev),
                    Ok(ServerMessage::Response(resp)) => {
                        let Some(tag) = resp.id.and_then(|id| pending.remove(&id)) else {
                            continue;
                        };
                        ClientMsg::Reply { tag, reply: resp.into_result() }
                    }
                    // A message this client doesn't understand (newer daemon?): skip it.
                    Err(_) => continue,
                };
                if out.send(to_app).is_err() {
                    break End::Quit;
                }
            }
            req = rx.recv() => {
                let Some((method, tag)) = req else { break End::Quit };
                let id = next_id;
                next_id += 1;
                let text = serde_json::to_string(&Request { id, method })
                    .expect("requests always serialize");
                if let Err(e) = sink.send(Message::text(text)).await {
                    let _ = out.send(unavailable(tag, "connection lost"));
                    break End::Lost(e.to_string());
                }
                pending.insert(id, tag);
            }
        }
    };
    if matches!(end, End::Quit) {
        let _ = sink.send(Message::Close(None)).await;
    }
    for (_, tag) in pending {
        if out.send(unavailable(tag, "connection lost")).is_err() {
            return End::Quit;
        }
    }
    end
}
