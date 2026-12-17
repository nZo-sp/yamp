//! Fuzzy matching for the list panes (spec 009 F2, spec 011 L2): `nucleo-matcher` over one display line
//! per song. Match indices are `char` indices into that line.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use yamp_proto::Song;

/// The line the library pane matches: `title — artist · album  #tag #tag`, missing
/// parts left out.
pub fn song_line(s: &Song) -> String {
    let mut line = s.title.clone();
    let rest: Vec<&str> = [s.artist.as_deref(), s.album.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !rest.is_empty() {
        line.push_str(" — ");
        line.push_str(&rest.join(" · "));
    }
    if !s.tags.is_empty() {
        line.push(' ');
        for t in &s.tags {
            line.push_str(" #");
            line.push_str(t);
        }
    }
    line
}

/// A matcher with its scratch buffers.
pub struct Fuzzy {
    matcher: Matcher,
    buf: Vec<char>,
}

impl std::fmt::Debug for Fuzzy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Fuzzy")
    }
}

impl Default for Fuzzy {
    fn default() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::new(),
        }
    }
}

fn pattern(query: &str) -> Pattern {
    Pattern::parse(query, CaseMatching::Smart, Normalization::Smart)
}

impl Fuzzy {
    /// Indices of the `lines` matching `query`, best score first, ties in input order.
    /// A blank query matches every line, in order.
    pub fn filter<S: AsRef<str>>(&mut self, query: &str, lines: &[S]) -> Vec<usize> {
        if query.trim().is_empty() {
            return (0..lines.len()).collect();
        }
        let p = pattern(query);
        let mut hits: Vec<(u32, usize)> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let hay = Utf32Str::new(l.as_ref(), &mut self.buf);
                p.score(hay, &mut self.matcher).map(|score| (score, i))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.into_iter().map(|(_, i)| i).collect()
    }

    /// The `char` indices of `line` that `query` matched, sorted; empty for a blank
    /// query or no match.
    pub fn highlights(&mut self, query: &str, line: &str) -> Vec<usize> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        let mut idx = Vec::new();
        let hay = Utf32Str::new(line, &mut self.buf);
        if pattern(query)
            .indices(hay, &mut self.matcher, &mut idx)
            .is_none()
        {
            return Vec::new();
        }
        idx.sort_unstable();
        idx.dedup();
        idx.into_iter().map(|i| i as usize).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: Option<&str>, album: Option<&str>, tags: &[&str]) -> Song {
        Song {
            id: 1,
            path: "x".into(),
            title: title.into(),
            artist: artist.map(Into::into),
            album: album.map(Into::into),
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: tags.iter().map(|t| t.to_string()).collect(),
        }
    }

    #[test]
    fn lines() {
        assert_eq!(song_line(&song("T", None, None, &[])), "T");
        assert_eq!(
            song_line(&song("T", Some("A"), Some("B"), &["x", "y"])),
            "T — A · B  #x #y"
        );
        assert_eq!(song_line(&song("T", None, Some("B"), &[])), "T — B");
    }

    #[test]
    fn filters_and_ranks() {
        let lines = [
            "Around the World — Daft Punk · Homework",
            "Harder Better — Daft Punk · Discovery  #electro",
            "One More Time — Daft Punk · Discovery",
            "Café — Señor",
        ];
        let mut f = Fuzzy::default();
        assert_eq!(f.filter("", &lines), [0, 1, 2, 3]);
        // every word must match; fields mix freely
        assert_eq!(f.filter("daft disc", &lines), [1, 2]);
        assert_eq!(f.filter("#electro", &lines), [1]);
        assert_eq!(f.filter("zzz", &lines), Vec::<usize>::new());
        // accents are normalized, smart case
        assert_eq!(f.filter("cafe senor", &lines), [3]);
        assert!(f.filter("Daft", &lines).len() == 3);
        assert!(f.filter("DAFT", &lines).is_empty());
        // a tight match ranks above a scattered one
        assert_eq!(f.filter("one more", &lines)[0], 2);
    }

    #[test]
    fn highlight_indices_are_chars() {
        let mut f = Fuzzy::default();
        assert_eq!(f.highlights("cs", "Café — Señor"), [0, 7]);
        assert_eq!(f.highlights("", "abc"), Vec::<usize>::new());
        assert_eq!(f.highlights("zz", "abc"), Vec::<usize>::new());
        let line = "One More Time";
        let h = f.highlights("time", line);
        let got: String = line
            .chars()
            .enumerate()
            .filter(|(i, _)| h.contains(i))
            .map(|(_, c)| c)
            .collect();
        assert_eq!(got, "Time");
    }
}
