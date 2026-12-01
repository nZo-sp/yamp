//! WebSocket envelopes.
//!
//! Client → server: `{"id": 1, "method": "player.play", "params": {...}}`.
//! Server → client: `{"id": 1, "result": ...}`, `{"id": 1, "error": {...}}`, or an event
//! `{"event": ..., "data": ...}` (no id).

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::error::{ApiError, ErrorCode};
use crate::event::Event;
use crate::method::Method;

/// A client request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: u64,
    pub method: Method,
}

#[derive(Deserialize)]
struct RawRequest {
    id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

impl Request {
    /// Parses a request. On failure returns the error response to send back (with the id,
    /// if it could be read).
    pub fn parse(text: &str) -> Result<Self, Response> {
        let raw: RawRequest = serde_json::from_str(text).map_err(|e| {
            let id = serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| v.get("id")?.as_u64());
            Response::err(id, ApiError::new(ErrorCode::InvalidRequest, e.to_string()))
        })?;
        Method::from_parts(&raw.method, raw.params)
            .map(|method| Self { id: raw.id, method })
            .map_err(|e| Response::err(Some(raw.id), e))
    }
}

impl Serialize for Request {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            id: u64,
            method: &'a str,
            params: Value,
        }
        Wire {
            id: self.id,
            method: self.method.name(),
            params: self.method.params(),
        }
        .serialize(s)
    }
}

/// The reply to one request. `id` is `None` when the request was unreadable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: Option<u64>,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Result(Value),
    Error(ApiError),
}

impl Response {
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            id: Some(id),
            outcome: Outcome::Result(result),
        }
    }

    pub fn err(id: Option<u64>, error: ApiError) -> Self {
        Self {
            id,
            outcome: Outcome::Error(error),
        }
    }

    pub fn into_result(self) -> Result<Value, ApiError> {
        match self.outcome {
            Outcome::Result(v) => Ok(v),
            Outcome::Error(e) => Err(e),
        }
    }
}

/// Anything the server sends over the WebSocket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerMessage {
    Event(Event),
    Response(Response),
}
