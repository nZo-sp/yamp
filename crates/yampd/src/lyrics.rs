//! Lyrics lookups (spec 005): `library.fetch_lyrics` (L7) and the auto-fetch worker (L5).
//! A child module of `dispatch` so it can use the dispatcher's internals.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::mpsc;
use yamp_library::{LyricsCheck, LyricsFormat, LyricsSource, SongId};
use yamp_proto::{self as proto, FetchResult};
use yamp_provider::lyrics::{LyricsQuery, LyricsResult};

use super::{ApiResult, Dispatcher, Inner, provider_err, song_dto};

/// Why a lookup runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `library.fetch_lyrics`: ignores an earlier check.
    Manual,
    /// First play (L5): only songs with no lyrics and no check.
    Auto,
}

/// The sending side of the auto-fetch queue (L5), held by the player bridge. A song id
/// stays in `pending` from `request` until the worker is done with it, so it is never
/// queued twice.
pub(crate) struct AutoFetch {
    tx: mpsc::UnboundedSender<SongId>,
    pending: Arc<Mutex<HashSet<SongId>>>,
}

impl AutoFetch {
    /// The queue and its worker. The worker runs one lookup at a time; it ends when the
    /// `AutoFetch` is dropped or the dispatcher is gone.
    pub(crate) fn new(d: Weak<Inner>) -> (Self, impl Future<Output = ()>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let worker = auto_fetch_worker(rx, pending.clone(), d);
        (Self { tx, pending }, worker)
    }

    /// Queues `id` unless it is already queued or being looked up.
    pub(crate) fn request(&self, id: SongId) {
        let mut pending = self.pending.lock().unwrap();
        if pending.insert(id) && self.tx.send(id).is_err() {
            pending.remove(&id);
        }
    }
}

async fn auto_fetch_worker(
    mut rx: mpsc::UnboundedReceiver<SongId>,
    pending: Arc<Mutex<HashSet<SongId>>>,
    d: Weak<Inner>,
) {
    while let Some(id) = rx.recv().await {
        let Some(inner) = d.upgrade() else { return };
        let this = Dispatcher(inner);
        if this.0.settings.config().lyrics.auto_fetch {
            match this.lookup_lyrics(id, Mode::Auto).await {
                Ok(Some(r)) => tracing::info!(song = id.0, "lyrics auto-fetch: {r:?}"),
                Ok(None) => {}
                Err(e) => tracing::warn!(song = id.0, "lyrics auto-fetch: {e}"),
            }
        }
        pending.lock().unwrap().remove(&id);
    }
}

impl Dispatcher {
    /// `library.fetch_lyrics` (L7).
    pub(crate) async fn fetch_lyrics(&self, id: SongId) -> ApiResult<proto::LyricsFetch> {
        let result = self
            .lookup_lyrics(id, Mode::Manual)
            .await?
            .expect("manual lookups always run");
        Ok(proto::LyricsFetch {
            result,
            detail: self.song_detail(id).await?,
        })
    }

    /// Looks the song's lyrics up and stores the answer (L6). `Ok(None)` when `Auto` skips
    /// the song. Network/HTTP failures → `provider_failed`, nothing stored.
    pub(crate) async fn lookup_lyrics(
        &self,
        id: SongId,
        mode: Mode,
    ) -> ApiResult<Option<FetchResult>> {
        let prep = self
            .lib(move |lib| {
                let song = lib.song(id)?;
                let lyrics = lib.lyrics(id)?;
                let check = lib.lyrics_check(id)?;
                Ok((song, lyrics, check))
            })
            .await?;
        let (song, lyrics, check) = prep;
        if lyrics
            .as_ref()
            .is_some_and(|l| l.source == LyricsSource::User)
        {
            return Ok((mode == Mode::Manual).then_some(FetchResult::Kept));
        }
        if mode == Mode::Auto && (lyrics.is_some() || check.is_some()) {
            return Ok(None);
        }
        let query = LyricsQuery {
            title: song.title.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            duration_ms: song.duration_ms,
        };
        let found = self.0.lyrics.lookup(&query).await.map_err(provider_err)?;

        let stored = self
            .lib(move |lib| {
                let (check, result) = match &found {
                    LyricsResult::Found { .. } => (LyricsCheck::Found, FetchResult::Found),
                    LyricsResult::NotFound => (LyricsCheck::NotFound, FetchResult::NotFound),
                    LyricsResult::Instrumental => {
                        (LyricsCheck::Instrumental, FetchResult::Instrumental)
                    }
                };
                lib.set_lyrics_check(id, check)?;
                let mut changed = None;
                if let LyricsResult::Found {
                    text,
                    synced,
                    needs_sync,
                } = &found
                {
                    // The user may have written lyrics while the request ran.
                    let user = lib
                        .lyrics(id)?
                        .is_some_and(|l| l.source == LyricsSource::User);
                    if user {
                        return Ok((FetchResult::Kept, None));
                    }
                    let format = if *synced {
                        LyricsFormat::Lrc
                    } else {
                        LyricsFormat::Plain
                    };
                    lib.set_lyrics_flagged(id, text, format, LyricsSource::Lrclib, *needs_sync)?;
                    changed = Some(song_dto(lib, lib.song(id)?)?);
                }
                Ok((result, changed))
            })
            .await?;
        let (result, changed) = stored;
        if let Some(song) = changed {
            self.emit(proto::Event::SongUpdated(song));
        }
        Ok(Some(result))
    }
}
