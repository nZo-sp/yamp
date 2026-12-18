//! API errors: `{"code", "message"}`, shared by HTTP and WebSocket.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Malformed request (bad JSON, missing id).
    InvalidRequest,
    UnknownMethod,
    /// Params missing, of the wrong type, or out of range.
    InvalidParams,
    /// The song (or other resource) doesn't exist.
    NotFound,
    /// A tag expression matched no playable song.
    NoMatch,
    /// `play` with an empty queue and no playable song in the library.
    EmptyLibrary,
    /// Rejected by the Host/Origin guard.
    Forbidden,
    /// A service (player, library) is shut down.
    Unavailable,
    /// A download provider failed (e.g. its process exited with an error).
    ProviderFailed,
    /// `recorder.start` while a recording runs.
    AlreadyRecording,
    /// `recorder.pause`/`resume`/`stop` while idle.
    NotRecording,
    /// The recorder source doesn't exist (or there is no default source).
    NoSuchSource,
    /// The session is being recorded (can't be edited or deleted).
    SessionBusy,
    /// Another playlist has this name (case-insensitive).
    NameTaken,
    Internal,
}

impl ErrorCode {
    /// The HTTP status code for this error.
    pub fn http_status(self) -> u16 {
        match self {
            Self::InvalidRequest | Self::InvalidParams => 400,
            Self::Forbidden => 403,
            Self::UnknownMethod | Self::NotFound | Self::NoSuchSource => 404,
            Self::EmptyLibrary
            | Self::AlreadyRecording
            | Self::NotRecording
            | Self::SessionBusy
            | Self::NameTaken => 409,
            Self::NoMatch => 422,
            Self::Internal => 500,
            Self::ProviderFailed => 502,
            Self::Unavailable => 503,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidParams, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// HTTP error body: `{"error": {"code", "message"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ApiError,
}
