//! yamp-library: the SQLite song library (schema, scanner, tag expressions, queries).

mod db;
mod eq;
mod eq_presets;
mod handle;
mod meta;
mod playlists;
mod scan;
mod tags;

pub use db::{
    Library, Lyrics, LyricsCheck, LyricsFormat, LyricsSource, NewSong, Song, SongId, SongQuery,
    SongSort, normalize_tag,
};
pub use eq::{EqBand, EqBandType, EqCurve, EqProfile, EqState, EqTarget};
pub use eq_presets::{
    EqPreset, PRESETS as EQ_PRESETS, preset as eq_preset, preset_for as eq_preset_for,
};
pub use handle::LibraryHandle;
pub use meta::{FileState, MetaEdit, write_meta};
pub use playlists::{PlaylistId, PlaylistInfo};
pub use scan::{AUDIO_EXTENSIONS, ScanReport, scan};
pub use tags::TagExpr;

/// Library errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("invalid tag {0:?}: {1}")]
    InvalidTag(String, &'static str),
    #[error("I/O error on {path}: {source}", path = .0.display(), source = .1)]
    Io(std::path::PathBuf, std::io::Error),
    #[error("can't write tags to {path}: {msg}", path = .0.display(), msg = .1)]
    Meta(std::path::PathBuf, String),
    #[error("invalid edit: {0}")]
    InvalidEdit(&'static str),
    #[error("invalid EQ request: {0}")]
    InvalidEq(&'static str),
    #[error("invalid playlist: {0}")]
    InvalidPlaylist(&'static str),
    #[error("a playlist named {0:?} already exists")]
    NameTaken(String),
    #[error("playlist {0} not found")]
    PlaylistNotFound(PlaylistId),
    #[error("song {0} not found")]
    SongNotFound(SongId),
    #[error("song {0} has no lyrics")]
    NoLyrics(SongId),
    #[error("the library thread is gone")]
    Closed,
    #[error("database schema version {0} is newer than this build supports ({1})")]
    SchemaTooNew(i64, usize),
}

pub type Result<T> = std::result::Result<T, Error>;
