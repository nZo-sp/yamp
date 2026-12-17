//! Equalizer runtime (spec 038): the player's EQ resolver, the live preview and the
//! active profile, plus conversions between the wire, library and engine curve types.
//!
//! The player calls [`EqRuntime::resolver`] before every load and on
//! `Command::RefreshEq`; it reads the switches and the song's profile from the library,
//! applies a preview if one is live, and records the active target. Anything that may
//! change the clients' `EqState` calls [`EqRuntime::changed`]; the dispatcher's emitter
//! task then sends `eq_changed` if the state really differs.

use std::sync::{Arc, Mutex};

use tokio::sync::Notify;
use yamp_audio::EqParams;
use yamp_library::{self as lib, LibraryHandle, SongId};
use yamp_player::{EqQuery, EqResolver};
use yamp_proto::{self as proto, ApiError};

/// Shared between the player's resolver and the dispatcher.
#[derive(Default)]
pub struct EqRuntime {
    live: Mutex<Live>,
    changed: Notify,
}

struct Live {
    /// The song the EQ was last resolved for (the loaded one).
    song: Option<SongId>,
    active: lib::EqTarget,
    preview: Option<Preview>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            song: None,
            active: lib::EqTarget::Default,
            preview: None,
        }
    }
}

struct Preview {
    /// The WebSocket connection that started it.
    owner: u64,
    curve: lib::EqCurve,
}

impl EqRuntime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The player's resolver.
    pub fn resolver(self: &Arc<Self>, library: LibraryHandle) -> EqResolver {
        let rt = self.clone();
        Arc::new(move |query| {
            let (rt, library) = (rt.clone(), library.clone());
            Box::pin(async move { rt.resolve(&library, query).await })
        })
    }

    async fn resolve(&self, library: &LibraryHandle, q: EqQuery) -> EqParams {
        let found = library
            .call(move |l| {
                let profile = match q.song {
                    Some(song) => l.eq_resolve(song)?,
                    None => default_profile(l)?,
                };
                Ok((l.eq_state()?, profile))
            })
            .await;
        let (state, profile) = match found {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("resolving the EQ: {e}");
                return EqParams::default();
            }
        };
        let curve = {
            let mut live = self.lock();
            let mut changed = live.active != profile.target;
            if q.load && live.preview.take().is_some() {
                changed = true;
            }
            live.song = q.song;
            live.active = profile.target;
            if changed {
                self.changed.notify_one();
            }
            live.preview.as_ref().map_or(profile.curve, |p| p.curve)
        };
        EqParams {
            curve: state.enabled.then(|| audio_curve(&curve)),
            loudness: state.loudness,
        }
    }

    /// Clients' `EqState` may have changed.
    pub fn changed(&self) {
        self.changed.notify_one();
    }

    /// Resolves at the next [`Self::changed`] (also one made before this call).
    pub async fn wait_changed(&self) {
        self.changed.notified().await;
    }

    /// The song the EQ was last resolved for.
    pub fn song(&self) -> Option<SongId> {
        self.lock().song
    }

    pub fn active(&self) -> lib::EqTarget {
        self.lock().active.clone()
    }

    pub fn previewing(&self) -> bool {
        self.lock().preview.is_some()
    }

    /// Starts or replaces the preview (`owner` now owns it), or ends it (`None`).
    pub fn set_preview(&self, owner: u64, curve: Option<lib::EqCurve>) {
        self.lock().preview = curve.map(|curve| Preview { owner, curve });
    }

    /// Ends any preview; `true` if there was one.
    pub fn end_preview(&self) -> bool {
        self.lock().preview.take().is_some()
    }

    /// Ends the preview if `owner` owns it; `true` if it did.
    pub fn end_preview_of(&self, owner: u64) -> bool {
        let mut live = self.lock();
        if live.preview.as_ref().is_some_and(|p| p.owner == owner) {
            live.preview = None;
            return true;
        }
        false
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn default_profile(l: &lib::Library) -> lib::Result<lib::EqProfile> {
    Ok(l.eq_profiles()?
        .into_iter()
        .find(|p| p.target == lib::EqTarget::Default)
        .unwrap_or(lib::EqProfile {
            target: lib::EqTarget::Default,
            curve: lib::EqCurve::flat(),
        }))
}

// ---- conversions ----

fn audio_curve(c: &lib::EqCurve) -> yamp_audio::EqCurve {
    yamp_audio::EqCurve {
        preamp_db: c.preamp_db,
        bands: c.bands.map(|b| yamp_audio::EqBand {
            kind: match b.kind {
                lib::EqBandType::Peaking => yamp_audio::EqBandType::Peaking,
                lib::EqBandType::LowShelf => yamp_audio::EqBandType::LowShelf,
                lib::EqBandType::HighShelf => yamp_audio::EqBandType::HighShelf,
            },
            gain_db: b.gain_db,
            q: b.q,
        }),
    }
}

/// A wire curve as stored, after the range checks of spec 038 D2.
pub fn checked_curve(c: &proto::EqCurve) -> Result<lib::EqCurve, ApiError> {
    let curve = lib::EqCurve {
        preamp_db: c.preamp_db,
        bands: c.bands.map(|b| lib::EqBand {
            kind: match b.kind {
                proto::EqBandType::Peaking => lib::EqBandType::Peaking,
                proto::EqBandType::LowShelf => lib::EqBandType::LowShelf,
                proto::EqBandType::HighShelf => lib::EqBandType::HighShelf,
            },
            gain_db: b.gain_db,
            q: b.q,
        }),
    };
    audio_curve(&curve)
        .validate()
        .map_err(ApiError::invalid_params)?;
    Ok(curve)
}

pub fn curve_dto(c: &lib::EqCurve) -> proto::EqCurve {
    proto::EqCurve {
        preamp_db: c.preamp_db,
        bands: c.bands.map(|b| proto::EqBand {
            kind: match b.kind {
                lib::EqBandType::Peaking => proto::EqBandType::Peaking,
                lib::EqBandType::LowShelf => proto::EqBandType::LowShelf,
                lib::EqBandType::HighShelf => proto::EqBandType::HighShelf,
            },
            gain_db: b.gain_db,
            q: b.q,
        }),
    }
}

pub fn lib_target(t: proto::EqTarget) -> lib::EqTarget {
    match t {
        proto::EqTarget::Default => lib::EqTarget::Default,
        proto::EqTarget::Tag { tag } => lib::EqTarget::Tag(tag),
        proto::EqTarget::Song { id } => lib::EqTarget::Song(SongId(id)),
        proto::EqTarget::Genre { genre } => lib::EqTarget::Genre(genre),
    }
}

pub fn target_dto(t: lib::EqTarget) -> proto::EqTarget {
    match t {
        lib::EqTarget::Default => proto::EqTarget::Default,
        lib::EqTarget::Tag(tag) => proto::EqTarget::Tag { tag },
        lib::EqTarget::Song(id) => proto::EqTarget::Song { id: id.0 },
        lib::EqTarget::Genre(genre) => proto::EqTarget::Genre { genre },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_curve_enforces_ranges() {
        let ok = proto::EqCurve::default();
        assert_eq!(checked_curve(&ok).unwrap(), lib::EqCurve::flat());
        let bad = |f: fn(&mut proto::EqCurve)| {
            let mut c = proto::EqCurve::default();
            f(&mut c);
            checked_curve(&c).unwrap_err().code
        };
        for f in [
            (|c: &mut proto::EqCurve| c.preamp_db = 12.5) as fn(&mut proto::EqCurve),
            |c| c.bands[3].gain_db = -13.0,
            |c| c.bands[3].gain_db = 1.25,
            |c| c.bands[9].q = 0.2,
            |c| c.bands[0].q = f32::NAN,
        ] {
            assert_eq!(bad(f), proto::ErrorCode::InvalidParams);
        }
        let mut c = proto::EqCurve::default();
        c.bands[1] = proto::EqBand {
            kind: proto::EqBandType::HighShelf,
            gain_db: -12.0,
            q: 8.0,
        };
        assert_eq!(curve_dto(&checked_curve(&c).unwrap()), c);
    }
}
