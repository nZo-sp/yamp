//! The external provider contract, protocol 1 (spec 044; public doc: `docs/providers.md`).
//!
//! A provider is an executable that yamp runs once per operation:
//! `<command> [args...] <subcommand> [options] [-- positional]`. It writes one JSON object
//! per stdout line ([`Line`]); stderr is free-form log text. An operation succeeds when the
//! process exits with code 0 and printed a `result` line.
//!
//! These types are public so providers written in Rust can depend on this crate and use
//! them directly.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The protocol version this crate speaks.
pub const PROTOCOL: u32 = 1;
/// Env var: the protocol version (`1`).
pub const ENV_PROTOCOL: &str = "YAMP_PROTOCOL";
/// Env var: the provider's private state folder, created by yamp.
pub const ENV_PROVIDER_DIR: &str = "YAMP_PROVIDER_DIR";

/// One stdout line. `R` is the subcommand's result type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line<R> {
    Result(R),
    Progress(Progress),
    Error { message: String },
}

impl<R: Serialize> Line<R> {
    /// The line as JSON, without the trailing newline.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("contract types always serialize")
    }

    /// Prints the line to stdout (with a newline) and flushes, so yamp sees it at once.
    pub fn print(&self) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        // A closed stdout means yamp is gone; nothing useful to do with the error.
        let _ = writeln!(out, "{}", self.to_json());
        let _ = out.flush();
    }
}

impl<R: DeserializeOwned> Line<R> {
    /// Parses one stdout line; `None` for anything that isn't a valid line.
    pub fn parse(line: &str) -> Option<Self> {
        serde_json::from_str(line.trim()).ok()
    }
}

/// `progress` line; every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// 0.0..=100.0
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_secs: Option<u64>,
}

/// `info` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InfoResult {
    pub protocol: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `search` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub tracks: Vec<Track>,
}

/// One search hit. `id` is what yamp passes back to `download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `download` result. `path` must be inside the `--work-dir` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadResult {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
}

/// Tags yamp writes into a downloaded file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
}

/// `update` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub updated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[cfg(test)]
#[path = "contract_tests.rs"]
mod tests;
