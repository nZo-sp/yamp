//! LRC (timed lyrics) parsing (spec 005, L10).
//!
//! Supported: `[mm:ss]`, `[mm:ss.x]`, `[mm:ss.xx]`, `[mm:ss.xxx]` stamps, several stamps
//! on one line, `[offset:±ms]` (positive = lyrics come earlier). Other `[tag:…]` lines and
//! lines without a stamp are ignored. Lines are sorted by time; empty text is kept.
//!
//! Gap tags (spec 008, S5): a line starting with `[+T]` or `[-T]` (`T` = `mm:ss(.f)` or
//! `hh:mm:ss(.f)`) shifts every stamp on later lines by ±T; tags add up; the rest of the
//! line is ignored.

/// One timed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LrcLine {
    pub time_ms: u64,
    pub text: String,
}

/// Parsed LRC lyrics, sorted by time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lrc {
    lines: Vec<LrcLine>,
}

impl Lrc {
    pub fn parse(text: &str) -> Self {
        let mut offset: i64 = 0;
        let mut shift: i64 = 0;
        let mut raw: Vec<(i64, String)> = Vec::new();
        for line in text.lines() {
            let mut rest = line.trim();
            if let Some(gap) = rest
                .strip_prefix('[')
                .and_then(|r| r.split_once(']'))
                .and_then(|(inner, _)| parse_gap(inner))
            {
                shift += gap;
                continue;
            }
            let mut stamps = Vec::new();
            while let Some(inner_end) = rest.strip_prefix('[').and_then(|r| r.find(']')) {
                let inner = &rest[1..=inner_end];
                if let Some(ms) = parse_stamp(inner) {
                    stamps.push(ms);
                } else {
                    // A tag line, or a bracket in the text after the stamps.
                    if stamps.is_empty()
                        && let Some(v) = inner.strip_prefix("offset:")
                        && let Ok(v) = v.trim().trim_start_matches('+').parse::<i64>()
                    {
                        offset = v;
                    }
                    break;
                }
                rest = &rest[inner_end + 2..];
            }
            let text = rest.trim();
            raw.extend(stamps.into_iter().map(|t| (t + shift, text.to_string())));
        }
        let mut lines: Vec<LrcLine> = raw
            .into_iter()
            .map(|(t, text)| LrcLine {
                time_ms: (t - offset).max(0) as u64,
                text,
            })
            .collect();
        lines.sort_by_key(|l| l.time_ms); // stable: same-time lines keep their order
        Self { lines }
    }

    pub fn lines(&self) -> &[LrcLine] {
        &self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The line playing at `position_ms`: the last one whose time has come. `None` before
    /// the first stamp.
    pub fn line_at(&self, position_ms: u64) -> Option<usize> {
        self.lines
            .partition_point(|l| l.time_ms <= position_ms)
            .checked_sub(1)
    }
}

/// `+T` / `-T` with `T` = `mm:ss(.f{1,3})` or `hh:mm:ss(.f{1,3})` → signed milliseconds.
fn parse_gap(s: &str) -> Option<i64> {
    let (sign, t) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let ms = match t.split_once(':') {
        Some((h, rest)) if rest.contains(':') => {
            if h.is_empty() || !h.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            h.parse::<i64>().ok()? * 3_600_000 + parse_stamp(rest)?
        }
        _ => parse_stamp(t)?,
    };
    Some(sign * ms)
}

/// `mm:ss`, `mm:ss.f`, `mm:ss.ff`, `mm:ss.fff` → milliseconds.
fn parse_stamp(s: &str) -> Option<i64> {
    let (min, sec) = s.split_once(':')?;
    let (sec, frac) = match sec.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (sec, None),
    };
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    if !digits(min) || !digits(sec) || sec.len() > 2 {
        return None;
    }
    let mut ms = min.parse::<i64>().ok()? * 60_000 + sec.parse::<i64>().ok()? * 1000;
    if let Some(f) = frac {
        if !digits(f) || f.len() > 3 {
            return None;
        }
        let scale = [100, 10, 1][f.len() - 1];
        ms += f.parse::<i64>().ok()? * scale;
    }
    Some(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(l: &Lrc) -> Vec<(u64, &str)> {
        l.lines()
            .iter()
            .map(|l| (l.time_ms, l.text.as_str()))
            .collect()
    }

    #[test]
    fn stamp_formats() {
        for (stamp, ms) in [
            ("[00:01]", 1000),
            ("[01:02.5]", 62_500),
            ("[01:02.34]", 62_340),
            ("[01:02.345]", 62_345),
            ("[100:00.00]", 6_000_000),
        ] {
            let l = Lrc::parse(&format!("{stamp}x"));
            assert_eq!(times(&l), [(ms, "x")], "{stamp}");
        }
        for bad in [
            "[1:2:3]x",
            "[aa:00]x",
            "[00:123]x",
            "[00:01.1234]x",
            "[:01]x",
        ] {
            assert!(Lrc::parse(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn tags_plain_lines_and_blanks() {
        let l = Lrc::parse(
            "[ar:Someone]\n[ti:Song]\nno stamp here\n[00:01.00] first \n[00:02.00]\r\n[00:03.00]a [b] c\n",
        );
        assert_eq!(times(&l), [(1000, "first"), (2000, ""), (3000, "a [b] c")]);
    }

    #[test]
    fn multi_stamp_and_unsorted() {
        let l = Lrc::parse("[00:05.00]chorus\n[00:01.00][00:03.00]verse\n[00:02.00]b");
        assert_eq!(
            times(&l),
            [
                (1000, "verse"),
                (2000, "b"),
                (3000, "verse"),
                (5000, "chorus")
            ]
        );
    }

    #[test]
    fn offset_shifts_and_clamps() {
        let l = Lrc::parse("[offset:+500]\n[00:00.20]a\n[00:02.00]b");
        assert_eq!(times(&l), [(0, "a"), (1500, "b")]);
        let l = Lrc::parse("[00:01.00]a\n[offset:-250]");
        assert_eq!(times(&l), [(1250, "a")]);
    }

    #[test]
    fn gap_tags_shift_later_lines_and_add_up() {
        let l = Lrc::parse(
            "[00:01.00]before
[+00:05.00]
[00:12.00]first
[00:15.00]second
[-00:02.00] ignored text
[01:00.00]bridge",
        );
        assert_eq!(
            times(&l),
            [
                (1000, "before"),
                (17_000, "first"),
                (20_000, "second"),
                (63_000, "bridge")
            ]
        );
    }

    #[test]
    fn gap_tag_formats() {
        for (tag, ms) in [
            ("[+00:00:5.00]", 5000),
            ("[+01:00:00]", 3_600_000),
            ("[+0:3]", 3000),
            ("[+00:01.5]", 1500),
            ("[-00:00.250]", -250),
        ] {
            let l = Lrc::parse(&format!(
                "{tag}
[00:10.00]x"
            ));
            assert_eq!(times(&l), [((10_000 + ms) as u64, "x")], "{tag}");
        }
        // not gap tags: the line is ignored and nothing shifts
        for bad in ["[+]", "[+aa:00]", "[+1:2:3:4]", "[*00:01]", "[+00:01.1234]"] {
            let l = Lrc::parse(&format!(
                "{bad}
[00:10.00]x"
            ));
            assert_eq!(times(&l), [(10_000, "x")], "{bad}");
        }
    }

    #[test]
    fn gap_and_offset_combine_and_clamp() {
        let l = Lrc::parse(
            "[offset:1000]
[-00:05.00]
[00:03.00]a
[00:10.00]b",
        );
        assert_eq!(times(&l), [(0, "a"), (4000, "b")]);
    }

    #[test]
    fn line_at() {
        let l = Lrc::parse("[00:01.00]a\n[00:02.00]b\n[00:02.00]c\n[00:04.00]d");
        assert_eq!(l.line_at(0), None);
        assert_eq!(l.line_at(999), None);
        assert_eq!(l.line_at(1000), Some(0));
        assert_eq!(l.line_at(2500), Some(2));
        assert_eq!(l.line_at(10_000), Some(3));
        assert_eq!(Lrc::default().line_at(5), None);
    }
}
