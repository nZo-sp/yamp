//! Built-in genre EQ presets (spec 039): the read-only curves and the genre matching.
//!
//! Presets are not stored; they are versioned with the code. A song's main genre is its
//! genre field (parts split on `;` `/` `,` `|`, tried in order), else its tags.

use crate::eq::{BAND_COUNT, EqCurve};

/// A built-in preset: an id (also the tag name that overrides it), a curve and the
/// keywords (normalized word sequences) that select it.
#[derive(Debug, PartialEq)]
pub struct EqPreset {
    pub id: &'static str,
    gains: [f32; BAND_COUNT],
    keywords: &'static [&'static str],
}

impl EqPreset {
    /// The curve: all bands peaking with the default Q, preamp 0.
    pub fn curve(&self) -> EqCurve {
        let mut c = EqCurve::flat();
        for (band, gain) in c.bands.iter_mut().zip(self.gains) {
            band.gain_db = gain;
        }
        c
    }
}

/// All presets, in matching order (more specific genres first, G1).
pub const PRESETS: &[EqPreset] = &[
    EqPreset {
        id: "metal",
        gains: [4.0, 3.0, 0.0, -2.0, -2.0, 0.0, 2.0, 4.0, 4.0, 3.0],
        keywords: &["metal", "metalcore", "grindcore", "djent"],
    },
    EqPreset {
        id: "hip-hop",
        gains: [5.0, 5.0, 3.0, 1.0, -1.0, -1.0, 0.0, 1.0, 1.0, 2.0],
        keywords: &["hip hop", "hiphop", "rap", "trap", "drill", "grime"],
    },
    EqPreset {
        id: "rnb",
        gains: [3.0, 4.0, 2.0, 0.0, -1.0, 1.0, 1.0, 1.0, 2.0, 2.0],
        keywords: &["rnb", "r n b", "soul", "funk"],
    },
    EqPreset {
        id: "dance",
        gains: [5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.0],
        keywords: &[
            "dance",
            "eurodance",
            "italo",
            "disco",
            "house",
            "techno",
            "trance",
            "edm",
            "electronic",
            "electronica",
            "electro",
            "dubstep",
            "drum n bass",
            "dnb",
            "hardstyle",
            "club",
        ],
    },
    EqPreset {
        id: "rock",
        gains: [4.0, 3.0, 1.0, -1.0, -2.0, -1.0, 1.0, 3.0, 4.0, 4.0],
        keywords: &["rock", "punk", "grunge", "indie", "alternative"],
    },
    EqPreset {
        id: "jazz",
        gains: [2.0, 2.0, 1.0, 1.0, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0],
        keywords: &["jazz", "blues", "swing", "bossa", "lounge"],
    },
    EqPreset {
        id: "classical",
        gains: [2.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, -1.0, 0.0, 2.0],
        keywords: &[
            "classical",
            "orchestral",
            "opera",
            "baroque",
            "symphony",
            "soundtrack",
            "score",
        ],
    },
    EqPreset {
        id: "acoustic",
        gains: [2.0, 2.0, 1.0, 1.0, 1.0, 0.0, 1.0, 2.0, 2.0, 1.0],
        keywords: &[
            "acoustic",
            "folk",
            "country",
            "bluegrass",
            "cantautore",
            "cantautori",
            "singer songwriter",
        ],
    },
    EqPreset {
        id: "pop",
        gains: [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, -1.0, 0.0, 1.0],
        keywords: &["pop", "synthpop", "electropop", "kpop", "jpop"],
    },
];

/// The preset with this id.
pub fn preset(id: &str) -> Option<&'static EqPreset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// The preset for a song's main genre (G3): the first part of `genre` that matches a
/// preset, else the first tag that does.
pub fn preset_for(genre: Option<&str>, tags: &[String]) -> Option<&'static EqPreset> {
    let parts = genre
        .into_iter()
        .flat_map(|g| g.split([';', '/', ',', '|']))
        .chain(tags.iter().map(String::as_str));
    parts.into_iter().find_map(match_text)
}

/// The first preset (in [`PRESETS`] order) with a keyword in `text`.
fn match_text(text: &str) -> Option<&'static EqPreset> {
    let words = words(text);
    if words.is_empty() {
        return None;
    }
    PRESETS.iter().find(|p| {
        p.keywords.iter().any(|k| {
            let k: Vec<&str> = k.split(' ').collect();
            words.windows(k.len()).any(|w| w == k.as_slice())
        })
    })
}

/// G2 normalization: lowercase, `&` → `n`, other non-alphanumerics split words, `and` → `n`.
fn words(text: &str) -> Vec<String> {
    let mut s = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '&' {
            s.push('n');
        } else if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else {
            s.push(' ');
        }
    }
    s.split_whitespace()
        .map(|w| if w == "and" { "n".into() } else { w.into() })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(genre: &str) -> Option<&'static str> {
        preset_for(Some(genre), &[]).map(|p| p.id)
    }

    #[test]
    fn matches_main_genres() {
        assert_eq!(id("Italo Dance"), Some("dance"));
        assert_eq!(id("Eurodance"), Some("dance"));
        assert_eq!(id("Hip-Hop"), Some("hip-hop"));
        assert_eq!(id("R&B"), Some("rnb"));
        assert_eq!(id("R & B"), Some("rnb"));
        assert_eq!(id("Drum and Bass"), Some("dance"));
        assert_eq!(id("Drum & Bass"), Some("dance"));
        assert_eq!(id("K-Pop"), Some("pop"));
        assert_eq!(id("Cantautori"), Some("acoustic"));
        assert_eq!(id("Classical"), Some("classical"));
    }

    #[test]
    fn specific_genres_win() {
        assert_eq!(id("Dance Pop"), Some("dance"));
        assert_eq!(id("Pop Rock"), Some("rock"));
        assert_eq!(id("Heavy Metal Rock"), Some("metal"));
    }

    #[test]
    fn parts_in_order() {
        assert_eq!(id("Rock/Metal"), Some("rock"));
        assert_eq!(id("Pop; Dance"), Some("pop"));
        assert_eq!(id("Unknown, Jazz"), Some("jazz"));
    }

    #[test]
    fn whole_words_only() {
        assert_eq!(id("Trapani"), None);
        assert_eq!(id("Popular"), None);
        assert_eq!(id("(17)"), None);
        assert_eq!(id(""), None);
        assert_eq!(preset_for(None, &[]), None);
    }

    #[test]
    fn tags_after_genre() {
        let tags = vec!["italian".to_string(), "rock".to_string()];
        assert_eq!(preset_for(None, &tags).map(|p| p.id), Some("rock"));
        assert_eq!(preset_for(Some("Nope"), &tags).map(|p| p.id), Some("rock"));
        assert_eq!(preset_for(Some("Jazz"), &tags).map(|p| p.id), Some("jazz"));
    }

    #[test]
    fn ids_are_valid_tags_and_curves_moderate() {
        for p in PRESETS {
            assert_eq!(crate::normalize_tag(p.id).unwrap(), p.id);
            assert_eq!(preset(p.id), Some(p));
            assert_eq!(match_text(p.id).map(|m| m.id), Some(p.id), "{}", p.id);
            assert!(p.curve().bands.iter().all(|b| b.gain_db.abs() <= 5.0));
        }
    }
}
