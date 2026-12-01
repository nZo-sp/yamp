//! yamp-library: the SQLite song library (schema, scanner, tag expressions, queries).

mod db;

pub use db::{Library, Lyrics, LyricsFormat, NewSong, Song, SongId, normalize_tag};

/// Library errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("invalid tag {0:?}: {1}")]
    InvalidTag(String, &'static str),
    #[error("song {0} not found")]
    SongNotFound(SongId),
}

pub type Result<T> = std::result::Result<T, Error>;
