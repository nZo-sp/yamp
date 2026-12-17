//! Equalizer profiles and switches (spec 038): storage and resolution.
//!
//! Curves are stored as JSON (`EqCurve`'s serde form, the same shape as the wire DTO).
//! Ranges are validated by the daemon; this module only stores what it is given.

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db::normalize_tag;
use crate::eq_presets::preset_for as eq_preset_for;
use crate::{Error, Library, Result, SongId};

/// Number of EQ bands.
pub const BAND_COUNT: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqBandType {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    #[serde(rename = "type")]
    pub kind: EqBandType,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            kind: EqBandType::Peaking,
            gain_db: 0.0,
            q: 1.41,
        }
    }
}

/// Preamp plus the 10 bands.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct EqCurve {
    pub preamp_db: f32,
    pub bands: [EqBand; BAND_COUNT],
}

impl EqCurve {
    pub fn flat() -> Self {
        Self::default()
    }
}

/// What a profile applies to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EqTarget {
    Default,
    /// A normalized tag.
    Tag(String),
    Song(SongId),
    /// A built-in genre preset (spec 039), by id. Read-only, never stored.
    Genre(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct EqProfile {
    pub target: EqTarget,
    pub curve: EqCurve,
}

/// The global switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EqState {
    pub enabled: bool,
    pub loudness: bool,
    /// Built-in genre presets apply (spec 039, G5).
    pub genre_presets: bool,
}

/// Parses a stored curve; a broken row falls back to flat (logged) instead of failing.
fn parse_curve(json: &str) -> EqCurve {
    serde_json::from_str(json).unwrap_or_else(|e| {
        tracing::warn!("bad stored EQ curve ({e}), using flat");
        EqCurve::flat()
    })
}

fn curve_json(curve: &EqCurve) -> String {
    serde_json::to_string(curve).expect("EqCurve serializes")
}

impl Library {
    /// All profiles: default, tags by priority, songs by title.
    pub fn eq_profiles(&self) -> Result<Vec<EqProfile>> {
        let mut st = self.conn.prepare(
            "SELECT p.kind, p.tag, p.song_id, p.curve
             FROM eq_profiles p LEFT JOIN songs_v s ON s.id = p.song_id
             ORDER BY CASE p.kind WHEN 'default' THEN 0 WHEN 'tag' THEN 1 ELSE 2 END,
                      p.priority, s.title COLLATE NOCASE, p.id",
        )?;
        let rows = st.query_map([], |r| {
            let kind: String = r.get(0)?;
            let target = match kind.as_str() {
                "tag" => EqTarget::Tag(r.get(1)?),
                "song" => EqTarget::Song(SongId(r.get(2)?)),
                _ => EqTarget::Default,
            };
            Ok(EqProfile {
                target,
                curve: parse_curve(&r.get::<_, String>(3)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates or replaces a profile. Returns the stored target (tag normalized). A new
    /// tag profile goes last in the priority order. Unknown song → `SongNotFound`.
    pub fn eq_save(&mut self, target: &EqTarget, curve: &EqCurve) -> Result<EqTarget> {
        let json = curve_json(curve);
        match target {
            EqTarget::Default => {
                self.conn.execute(
                    "UPDATE eq_profiles SET curve = ?1 WHERE kind = 'default'",
                    [&json],
                )?;
                Ok(EqTarget::Default)
            }
            EqTarget::Tag(tag) => {
                let tag = normalize_tag(tag)?;
                self.conn.execute(
                    "INSERT INTO eq_profiles (kind, tag, priority, curve)
                     VALUES ('tag', ?1,
                             (SELECT COALESCE(MAX(priority) + 1, 0) FROM eq_profiles
                              WHERE kind = 'tag'),
                             ?2)
                     ON CONFLICT(tag) DO UPDATE SET curve = excluded.curve",
                    params![tag, json],
                )?;
                Ok(EqTarget::Tag(tag))
            }
            EqTarget::Genre(_) => Err(Error::InvalidEq("built-in presets are read-only")),
            EqTarget::Song(id) => {
                self.song(*id)?;
                self.conn.execute(
                    "INSERT INTO eq_profiles (kind, song_id, curve) VALUES ('song', ?1, ?2)
                     ON CONFLICT(song_id) DO UPDATE SET curve = excluded.curve",
                    params![id.0, json],
                )?;
                Ok(EqTarget::Song(*id))
            }
        }
    }

    /// Deletes a profile; `false` if there was none. The default can't be deleted.
    pub fn eq_delete(&mut self, target: &EqTarget) -> Result<bool> {
        let n = match target {
            EqTarget::Default => {
                return Err(Error::InvalidEq("the default profile can't be deleted"));
            }
            EqTarget::Genre(_) => {
                return Err(Error::InvalidEq("built-in presets can't be deleted"));
            }
            EqTarget::Tag(tag) => self.conn.execute(
                "DELETE FROM eq_profiles WHERE kind = 'tag' AND tag = ?1",
                [normalize_tag(tag)?],
            )?,
            EqTarget::Song(id) => self.conn.execute(
                "DELETE FROM eq_profiles WHERE kind = 'song' AND song_id = ?1",
                [id.0],
            )?,
        };
        Ok(n > 0)
    }

    /// Sets the tag priority order. `tags` must list every tag profile exactly once.
    pub fn eq_reorder(&mut self, tags: &[impl AsRef<str>]) -> Result<()> {
        let tags = tags
            .iter()
            .map(|t| normalize_tag(t.as_ref()))
            .collect::<Result<Vec<_>>>()?;
        let tx = self.conn.transaction()?;
        let existing: HashSet<String> = {
            let mut st = tx.prepare("SELECT tag FROM eq_profiles WHERE kind = 'tag'")?;
            st.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let given: HashSet<&String> = tags.iter().collect();
        if given.len() != tags.len()
            || given.len() != existing.len()
            || !given.iter().all(|t| existing.contains(*t))
        {
            return Err(Error::InvalidEq(
                "the order must list every tag profile exactly once",
            ));
        }
        {
            let mut up = tx.prepare("UPDATE eq_profiles SET priority = ?1 WHERE tag = ?2")?;
            for (i, tag) in tags.iter().enumerate() {
                up.execute(params![i as i64, tag])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn eq_state(&self) -> Result<EqState> {
        Ok(self.conn.query_row(
            "SELECT enabled, loudness, genre_presets FROM eq_state WHERE id = 1",
            [],
            |r| {
                Ok(EqState {
                    enabled: r.get(0)?,
                    loudness: r.get(1)?,
                    genre_presets: r.get(2)?,
                })
            },
        )?)
    }

    /// Changes the given switches; returns the new state.
    pub fn eq_set_state(
        &mut self,
        enabled: Option<bool>,
        loudness: Option<bool>,
        genre_presets: Option<bool>,
    ) -> Result<EqState> {
        self.conn.execute(
            "UPDATE eq_state SET enabled = COALESCE(?1, enabled),
                                 loudness = COALESCE(?2, loudness),
                                 genre_presets = COALESCE(?3, genre_presets)
             WHERE id = 1",
            params![enabled, loudness, genre_presets],
        )?;
        self.eq_state()
    }

    /// The profile for a song (D6, spec 039 G4): its song profile, else its first tag
    /// profile by priority, else its genre preset (when the switch is on; a tag profile
    /// named like the preset replaces it), else the default. An unknown song gets the
    /// default.
    pub fn eq_resolve(&self, song: SongId) -> Result<EqProfile> {
        let row: Option<(String, Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT kind, tag, curve FROM (
                    SELECT 0 AS rank, 0 AS priority, kind, tag, curve
                    FROM eq_profiles WHERE kind = 'song' AND song_id = ?1
                    UNION ALL
                    SELECT 1, p.priority, p.kind, p.tag, p.curve
                    FROM eq_profiles p JOIN song_tags t ON t.tag = p.tag
                    WHERE p.kind = 'tag' AND t.song_id = ?1
                 ) ORDER BY rank, priority LIMIT 1",
                [song.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((kind, tag, curve)) = row {
            let target = match (kind.as_str(), tag) {
                ("tag", Some(tag)) => EqTarget::Tag(tag),
                _ => EqTarget::Song(song),
            };
            return Ok(EqProfile {
                target,
                curve: parse_curve(&curve),
            });
        }
        if let Some(p) = self.eq_genre_profile(song)? {
            return Ok(p);
        }
        let curve: String = self.conn.query_row(
            "SELECT curve FROM eq_profiles WHERE kind = 'default'",
            [],
            |r| r.get(0),
        )?;
        Ok(EqProfile {
            target: EqTarget::Default,
            curve: parse_curve(&curve),
        })
    }
}

impl Library {
    /// G3-G5: the song's genre preset, or the tag profile that overrides it.
    fn eq_genre_profile(&self, song: SongId) -> Result<Option<EqProfile>> {
        if !self.eq_state()?.genre_presets {
            return Ok(None);
        }
        let genre = match self.song(song) {
            Ok(s) => s.genre,
            Err(Error::SongNotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let tags = self.tags(song)?;
        let Some(preset) = eq_preset_for(genre.as_deref(), &tags) else {
            return Ok(None);
        };
        let custom: Option<String> = self
            .conn
            .query_row(
                "SELECT curve FROM eq_profiles WHERE kind = 'tag' AND tag = ?1",
                [preset.id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Some(match custom {
            Some(curve) => EqProfile {
                target: EqTarget::Tag(preset.id.into()),
                curve: parse_curve(&curve),
            },
            None => EqProfile {
                target: EqTarget::Genre(preset.id.into()),
                curve: preset.curve(),
            },
        }))
    }

    /// Whether a tag profile exists for this (normalized) tag.
    pub fn eq_has_tag_profile(&self, tag: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM eq_profiles WHERE kind = 'tag' AND tag = ?1)",
            [tag],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::MIGRATIONS;
    use crate::db::tests::new_song;
    use rusqlite::Connection;

    fn curve(gain: f32) -> EqCurve {
        let mut c = EqCurve::flat();
        c.bands[0].gain_db = gain;
        c
    }

    fn lib_with_songs() -> (Library, SongId, SongId) {
        let mut lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        let b = lib.insert_song(&new_song("b.mp3")).unwrap();
        lib.set_tags(a, &["dance", "rock"]).unwrap();
        lib.set_tags(b, &["rock"]).unwrap();
        // These tags are preset names too; the preset tests below cover that.
        lib.eq_set_state(None, None, Some(false)).unwrap();
        (lib, a, b)
    }

    #[test]
    fn fresh_db_has_flat_default_and_switches() {
        let lib = Library::open_in_memory().unwrap();
        let p = lib.eq_profiles().unwrap();
        assert_eq!(
            p,
            [EqProfile {
                target: EqTarget::Default,
                curve: EqCurve::flat()
            }]
        );
        assert_eq!(
            lib.eq_state().unwrap(),
            EqState {
                enabled: true,
                loudness: false,
                genre_presets: true,
            }
        );
    }

    #[test]
    fn curve_json_shape() {
        let mut c = EqCurve::flat();
        c.bands[2].kind = EqBandType::LowShelf;
        let json = curve_json(&c);
        assert!(json.starts_with(r#"{"preamp_db":0.0,"bands":[{"type":"peaking","#));
        assert!(json.contains(r#""type":"low_shelf""#));
        assert_eq!(parse_curve(&json), c);
        assert_eq!(parse_curve("garbage"), EqCurve::flat());
    }

    #[test]
    fn resolution_order() {
        let (mut lib, a, b) = lib_with_songs();
        let c = lib.insert_song(&new_song("c.mp3")).unwrap();
        assert_eq!(lib.eq_resolve(a).unwrap().target, EqTarget::Default);
        lib.eq_save(&EqTarget::Default, &curve(1.0)).unwrap();
        assert_eq!(lib.eq_resolve(c).unwrap().curve, curve(1.0));

        lib.eq_save(&EqTarget::Tag(" Rock ".into()), &curve(2.0))
            .unwrap();
        lib.eq_save(&EqTarget::Tag("dance".into()), &curve(3.0))
            .unwrap();
        // rock was saved first, so it has priority.
        let r = lib.eq_resolve(a).unwrap();
        assert_eq!(
            (r.target, r.curve),
            (EqTarget::Tag("rock".into()), curve(2.0))
        );
        assert_eq!(lib.eq_resolve(c).unwrap().target, EqTarget::Default);

        lib.eq_reorder(&["dance", "rock"]).unwrap();
        assert_eq!(
            lib.eq_resolve(a).unwrap().target,
            EqTarget::Tag("dance".into())
        );
        assert_eq!(
            lib.eq_resolve(b).unwrap().target,
            EqTarget::Tag("rock".into())
        );

        lib.eq_save(&EqTarget::Song(a), &curve(4.0)).unwrap();
        let r = lib.eq_resolve(a).unwrap();
        assert_eq!((r.target, r.curve), (EqTarget::Song(a), curve(4.0)));
        // Saving again replaces.
        lib.eq_save(&EqTarget::Song(a), &curve(5.0)).unwrap();
        assert_eq!(lib.eq_resolve(a).unwrap().curve, curve(5.0));

        assert!(lib.eq_delete(&EqTarget::Song(a)).unwrap());
        assert!(!lib.eq_delete(&EqTarget::Song(a)).unwrap());
        assert_eq!(
            lib.eq_resolve(a).unwrap().target,
            EqTarget::Tag("dance".into())
        );
        assert_eq!(
            lib.eq_resolve(SongId(99)).unwrap().target,
            EqTarget::Default
        );
    }

    #[test]
    fn profile_list_order_and_new_tags_go_last() {
        let (mut lib, a, b) = lib_with_songs();
        lib.eq_save(&EqTarget::Song(b), &curve(1.0)).unwrap();
        lib.eq_save(&EqTarget::Song(a), &curve(1.0)).unwrap();
        lib.eq_save(&EqTarget::Tag("zeta".into()), &curve(1.0))
            .unwrap();
        lib.eq_save(&EqTarget::Tag("alpha".into()), &curve(1.0))
            .unwrap();
        lib.eq_reorder(&["alpha", "zeta"]).unwrap();
        lib.eq_save(&EqTarget::Tag("mid".into()), &curve(1.0))
            .unwrap();
        // Replacing a tag profile keeps its place.
        lib.eq_save(&EqTarget::Tag("alpha".into()), &curve(2.0))
            .unwrap();
        let targets: Vec<_> = lib
            .eq_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.target)
            .collect();
        // new_song titles follow the path: "a" sorts before "b".
        assert_eq!(
            targets,
            [
                EqTarget::Default,
                EqTarget::Tag("alpha".into()),
                EqTarget::Tag("zeta".into()),
                EqTarget::Tag("mid".into()),
                EqTarget::Song(a),
                EqTarget::Song(b),
            ]
        );
    }

    #[test]
    fn reorder_validation() {
        let (mut lib, _, _) = lib_with_songs();
        lib.eq_save(&EqTarget::Tag("a".into()), &curve(1.0))
            .unwrap();
        lib.eq_save(&EqTarget::Tag("b".into()), &curve(1.0))
            .unwrap();
        for bad in [&["a"][..], &["a", "a"], &["a", "b", "c"], &["a", "c"]] {
            assert!(
                matches!(lib.eq_reorder(bad), Err(Error::InvalidEq(_))),
                "{bad:?}"
            );
        }
        assert!(matches!(
            lib.eq_reorder(&["a", ""]),
            Err(Error::InvalidTag(..))
        ));
        lib.eq_reorder(&["B", "a"]).unwrap();
        let first = lib.eq_profiles().unwrap()[1].target.clone();
        assert_eq!(first, EqTarget::Tag("b".into()));
    }

    #[test]
    fn song_cascade_default_undeletable_unknown_song() {
        let (mut lib, a, _) = lib_with_songs();
        lib.eq_save(&EqTarget::Song(a), &curve(1.0)).unwrap();
        lib.eq_save(&EqTarget::Tag("dance".into()), &curve(1.0))
            .unwrap();
        lib.delete_songs(&[a]).unwrap();
        let targets: Vec<_> = lib
            .eq_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.target)
            .collect();
        // The song profile went with its song; the tag profile stays.
        assert_eq!(targets, [EqTarget::Default, EqTarget::Tag("dance".into())]);
        assert!(matches!(
            lib.eq_delete(&EqTarget::Default),
            Err(Error::InvalidEq(_))
        ));
        assert!(matches!(
            lib.eq_save(&EqTarget::Song(SongId(99)), &curve(1.0)),
            Err(Error::SongNotFound(SongId(99)))
        ));
        assert!(matches!(
            lib.eq_save(&EqTarget::Tag("a,b".into()), &curve(1.0)),
            Err(Error::InvalidTag(..))
        ));
    }

    #[test]
    fn set_state_changes_only_given_switches() {
        let mut lib = Library::open_in_memory().unwrap();
        let s = lib.eq_set_state(None, Some(true), None).unwrap();
        assert_eq!((s.enabled, s.loudness, s.genre_presets), (true, true, true));
        let s = lib.eq_set_state(Some(false), None, None).unwrap();
        assert_eq!(
            (s.enabled, s.loudness, s.genre_presets),
            (false, true, true)
        );
        let s = lib.eq_set_state(None, None, Some(false)).unwrap();
        assert_eq!(
            (s.enabled, s.loudness, s.genre_presets),
            (false, true, false)
        );
        assert_eq!(lib.eq_state().unwrap(), s);
    }

    #[test]
    fn migrates_from_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        let prev = MIGRATIONS.len() - 1;
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..prev] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", prev as i64)
                .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.eq_profiles().unwrap().len(), 1);
        assert_eq!(lib.eq_resolve(SongId(1)).unwrap().curve, EqCurve::flat());
        assert!(lib.eq_state().unwrap().enabled);
        assert!(lib.eq_state().unwrap().genre_presets);
    }

    fn song_with_genre(lib: &mut Library, path: &str, genre: Option<&str>) -> SongId {
        let mut s = new_song(path);
        s.genre = genre.map(Into::into);
        lib.insert_song(&s).unwrap()
    }

    fn preset_curve(id: &str) -> EqCurve {
        crate::eq_preset(id).unwrap().curve()
    }

    #[test]
    fn genre_preset_from_genre_then_tags() {
        let mut lib = Library::open_in_memory().unwrap();
        let a = song_with_genre(&mut lib, "a.mp3", Some("Italo Dance; Pop"));
        let b = song_with_genre(&mut lib, "b.mp3", Some("Unknown"));
        let c = song_with_genre(&mut lib, "c.mp3", None);
        lib.set_tags(b, &["italian", "rock"]).unwrap();
        let r = lib.eq_resolve(a).unwrap();
        assert_eq!(r.target, EqTarget::Genre("dance".into()));
        assert_eq!(r.curve, preset_curve("dance"));
        assert_eq!(
            lib.eq_resolve(b).unwrap().target,
            EqTarget::Genre("rock".into())
        );
        assert_eq!(lib.eq_resolve(c).unwrap().target, EqTarget::Default);
    }

    #[test]
    fn custom_profiles_beat_presets() {
        let mut lib = Library::open_in_memory().unwrap();
        let a = song_with_genre(&mut lib, "a.mp3", Some("Dance"));
        lib.set_tags(a, &["party"]).unwrap();
        // A custom default still loses to the preset.
        lib.eq_save(&EqTarget::Default, &curve(1.0)).unwrap();
        assert_eq!(
            lib.eq_resolve(a).unwrap().target,
            EqTarget::Genre("dance".into())
        );
        // A tag profile named like the preset replaces it, without the song's tag.
        lib.eq_save(&EqTarget::Tag("dance".into()), &curve(2.0))
            .unwrap();
        let r = lib.eq_resolve(a).unwrap();
        assert_eq!(
            (r.target, r.curve),
            (EqTarget::Tag("dance".into()), curve(2.0))
        );
        // Any tag profile of the song wins over the genre.
        lib.eq_save(&EqTarget::Tag("party".into()), &curve(3.0))
            .unwrap();
        assert_eq!(
            lib.eq_resolve(a).unwrap().target,
            EqTarget::Tag("party".into())
        );
        lib.eq_save(&EqTarget::Song(a), &curve(4.0)).unwrap();
        assert_eq!(lib.eq_resolve(a).unwrap().target, EqTarget::Song(a));
        // Deleting the override brings the preset back.
        lib.eq_delete(&EqTarget::Song(a)).unwrap();
        lib.eq_delete(&EqTarget::Tag("party".into())).unwrap();
        lib.eq_delete(&EqTarget::Tag("dance".into())).unwrap();
        assert_eq!(
            lib.eq_resolve(a).unwrap().target,
            EqTarget::Genre("dance".into())
        );
        assert!(!lib.eq_has_tag_profile("dance").unwrap());
    }

    #[test]
    fn switch_off_skips_presets_and_their_overrides() {
        let mut lib = Library::open_in_memory().unwrap();
        let a = song_with_genre(&mut lib, "a.mp3", Some("Rock"));
        lib.eq_save(&EqTarget::Tag("rock".into()), &curve(2.0))
            .unwrap();
        assert!(lib.eq_has_tag_profile("rock").unwrap());
        lib.eq_set_state(None, None, Some(false)).unwrap();
        assert_eq!(lib.eq_resolve(a).unwrap().target, EqTarget::Default);
    }

    #[test]
    fn genre_targets_are_read_only() {
        let mut lib = Library::open_in_memory().unwrap();
        let t = EqTarget::Genre("rock".into());
        assert!(matches!(
            lib.eq_save(&t, &curve(1.0)),
            Err(Error::InvalidEq(_))
        ));
        assert!(matches!(lib.eq_delete(&t), Err(Error::InvalidEq(_))));
    }
}
