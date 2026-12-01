//! LRCLIB client (L1, L2): `GET /api/get`, then `GET /api/search` on a miss.

use std::time::Duration;

use serde::Deserialize;

use super::{LyricsQuery, LyricsResult};
use crate::Error;

pub const DEFAULT_BASE_URL: &str = "https://lrclib.net/api";

const TIMEOUT: Duration = Duration::from_secs(10);
/// Largest allowed gap between the song's and the hit's duration.
const DURATION_SLACK_SECS: f64 = 2.0;

/// LRCLIB client. Cheap to clone (the HTTP client is shared).
#[derive(Debug, Clone)]
pub struct Lrclib {
    client: reqwest::Client,
    base: String,
}

/// One LRCLIB record (`/api/get` body, `/api/search` item).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hit {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
}

impl Hit {
    fn synced(&self) -> Option<&str> {
        non_blank(self.synced_lyrics.as_deref())
    }

    fn plain(&self) -> Option<&str> {
        non_blank(self.plain_lyrics.as_deref())
    }

    fn result(&self) -> Option<LyricsResult> {
        if let Some(t) = self.synced() {
            Some(LyricsResult::Found {
                text: t.to_owned(),
                synced: true,
                needs_sync: false,
            })
        } else if let Some(t) = self.plain() {
            Some(LyricsResult::Found {
                text: t.to_owned(),
                synced: false,
                needs_sync: false,
            })
        } else if self.instrumental {
            Some(LyricsResult::Instrumental)
        } else {
            None
        }
    }
}

fn non_blank(s: Option<&str>) -> Option<&str> {
    s.filter(|t| !t.trim().is_empty())
}

fn known(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

impl Default for Lrclib {
    fn default() -> Self {
        Self::new(DEFAULT_BASE_URL)
    }
}

impl Lrclib {
    /// `base` without a trailing slash, e.g. [`DEFAULT_BASE_URL`].
    pub fn new(base: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("yamp/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        Self {
            client,
            base: base.into().trim_end_matches('/').to_owned(),
        }
    }

    /// Looks the song up. `Err(Failed)` on network errors, timeouts and non-404 HTTP
    /// errors (the caller must not treat those as "checked").
    pub async fn lookup(&self, q: &LyricsQuery) -> Result<LyricsResult, Error> {
        let title = q.title.trim();
        if title.is_empty() {
            return Ok(LyricsResult::NotFound);
        }
        let artist = known(&q.artist);
        let secs = q.duration_ms.map(|ms| ms as f64 / 1000.0);
        if artist.is_none() && secs.is_none() {
            // Title alone matches too much (L2).
            return Ok(LyricsResult::NotFound);
        }
        if let (Some(artist), Some(secs)) = (artist, secs) {
            let mut params = vec![
                ("track_name", title.to_owned()),
                ("artist_name", artist.to_owned()),
                ("duration", format!("{}", secs.round() as u64)),
            ];
            if let Some(album) = known(&q.album) {
                params.push(("album_name", album.to_owned()));
            }
            if let Some(hit) = self.get::<Hit>("get", &params).await?
                && let Some(r) = hit.result()
            {
                return Ok(r);
            }
        }
        let mut params = vec![("track_name", title.to_owned())];
        if let Some(artist) = artist {
            params.push(("artist_name", artist.to_owned()));
        }
        let hits = self
            .get::<Vec<Hit>>("search", &params)
            .await?
            .unwrap_or_default();
        Ok(best_hit(&hits, secs, artist.is_none()).unwrap_or(LyricsResult::NotFound))
    }

    /// `Ok(None)` on 404.
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Option<T>, Error> {
        let url = format!("{}/{path}", self.base);
        let failed = |e: reqwest::Error| Error::Failed(format!("lrclib: {}", without_url(e)));
        let resp = self
            .client
            .get(&url)
            .query(params)
            .send()
            .await
            .map_err(failed)?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(Error::Failed(format!("lrclib: HTTP {status}")));
        }
        let body = resp.bytes().await.map_err(failed)?;
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|e| Error::Failed(format!("lrclib: bad response: {e}")))
    }
}

fn without_url(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "timed out".to_owned()
    } else {
        e.to_string()
    }
}

/// Picks the search hit (L2, spec 008 S1): within ±2 s of `secs` when both are known,
/// synced lyrics first, then plain. Then, unless `strict`, the synced hit with the closest
/// duration (flagged `needs_sync`). Then an instrumental hit within ±2 s. First hit within
/// a class. With `strict` (title-only search) a hit must have a matching duration;
/// otherwise an unknown duration passes.
pub(crate) fn best_hit(hits: &[Hit], secs: Option<f64>, strict: bool) -> Option<LyricsResult> {
    let fits = |h: &&Hit| match (secs, h.duration) {
        (Some(s), Some(d)) => (s - d).abs() <= DURATION_SLACK_SECS,
        _ => !strict,
    };
    let candidates: Vec<&Hit> = hits.iter().filter(fits).collect();
    if let Some(h) = candidates
        .iter()
        .find(|h| h.synced().is_some())
        .or_else(|| candidates.iter().find(|h| h.plain().is_some()))
    {
        return h.result();
    }
    if !strict && let Some(s) = secs {
        let closest = hits
            .iter()
            .filter(|h| h.synced().is_some())
            .filter_map(|h| h.duration.map(|d| (h, (s - d).abs())))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((h, _)) = closest {
            return Some(LyricsResult::Found {
                text: h.synced().unwrap_or_default().to_owned(),
                synced: true,
                needs_sync: true,
            });
        }
    }
    candidates
        .iter()
        .find(|h| h.instrumental)
        .and_then(|h| h.result())
}

#[cfg(test)]
#[path = "lrclib_tests.rs"]
mod tests;
