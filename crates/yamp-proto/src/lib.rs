//! yamp-proto: the wire types shared by the daemon and its clients: methods, results,
//! events, WebSocket envelopes and errors. Serde only; no I/O.

pub mod dto;
mod envelope;
mod error;
mod event;
mod method;

pub use dto::*;
pub use envelope::{Outcome, Request, Response, ServerMessage};
pub use error::{ApiError, ErrorBody, ErrorCode};
pub use event::Event;
pub use method::{METHOD_NAMES, Method, SPECTRUM_BANDS, SPECTRUM_MAX_FPS};

#[cfg(test)]
mod tests;
