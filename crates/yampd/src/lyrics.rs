//! Lyrics lookups (spec 005): `library.fetch_lyrics` (L7). A child module of `dispatch`
//! so it can use the dispatcher's internals.

use yamp_library::{LyricsCheck, LyricsFormat, LyricsSource, SongId};
use yamp_proto::{self as proto, FetchResult};
use yamp_provider::lyrics::{LyricsQuery, LyricsResult};

use super::{ApiResult, Dispatcher, provider_err, song_dto};

/// Why a lookup runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `library.fetch_lyrics`: ignores an earlier check.
    Manual,
    /// First play (L5): only songs with no lyrics and no check.
    #[allow(dead_code)] // used by auto-fetch (plan 009 task 4)
    Auto,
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
                if let LyricsResult::Found { text, synced } = &found {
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
                    lib.set_lyrics(id, text, format, LyricsSource::Lrclib)?;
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
