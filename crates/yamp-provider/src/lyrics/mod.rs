//! Lyrics lookup (spec 005). One source: [`Lrclib`].

mod lrclib;

pub use lrclib::{DEFAULT_BASE_URL, Lrclib};

/// What to look up. Text fields should be trimmed; empty ones count as unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LyricsQuery {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

/// A real answer from the source. Network and server errors are `Err`, never this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsResult {
    /// `synced` = the text is LRC (timed lines).
    Found {
        text: String,
        synced: bool,
    },
    Instrumental,
    NotFound,
}
