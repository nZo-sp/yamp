//! Track metadata from yt-dlp's raw fields (M1, M2): prefer the music fields yt-dlp knows
//! (YouTube Music uploads), else parse the video title (`Artist - Title`, minus noise such
//! as `(Official Video)`).

use serde_json::Value;

use crate::TrackMeta;

/// The yt-dlp info fields we use. Empty strings count as missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawMeta {
    pub title: Option<String>,
    pub uploader: Option<String>,
    pub channel: Option<String>,
    pub artist: Option<String>,
    pub track: Option<String>,
    pub album: Option<String>,
    pub release_year: Option<i32>,
    /// `YYYYMMDD`.
    pub upload_date: Option<String>,
}

impl RawMeta {
    /// Reads the fields from a yt-dlp info JSON object. Missing or mistyped fields are
    /// `None`; `artists` (a list, newer yt-dlp) is used when `artist` is missing.
    pub fn from_json(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).and_then(non_empty);
        let artist = s("artist").or_else(|| {
            let list: Vec<&str> = v
                .get("artists")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|a| !a.trim().is_empty())
                .collect();
            non_empty(&list.join(", "))
        });
        Self {
            title: s("title"),
            uploader: s("uploader"),
            channel: s("channel"),
            artist,
            track: s("track"),
            album: s("album"),
            release_year: v
                .get("release_year")
                .and_then(Value::as_i64)
                .and_then(|y| i32::try_from(y).ok()),
            upload_date: s("upload_date"),
        }
    }
}

/// Resolves artist/title/album/year (see the module doc). The title falls back to the raw
/// video title, then to `fallback_title` (e.g. the video id), so it is never empty.
pub fn resolve_meta(raw: &RawMeta, fallback_title: &str) -> TrackMeta {
    let opt = |o: &Option<String>| o.as_deref().and_then(non_empty);
    let channel_artist = opt(&raw.uploader)
        .or_else(|| opt(&raw.channel))
        .and_then(|u| non_empty(strip_channel_suffix(&u)));

    let (artist, title) = match opt(&raw.track) {
        Some(track) => (opt(&raw.artist).or(channel_artist), track),
        None => {
            let video_title = opt(&raw.title).unwrap_or_else(|| fallback_title.trim().to_owned());
            let cleaned = clean(&video_title);
            let (left, right) = match split_artist(&cleaned) {
                Some((l, r)) => (non_empty(&clean(l)), non_empty(&clean(r))),
                None => (None, None),
            };
            let title = right.unwrap_or_else(|| cleaned.clone());
            let title = non_empty(&unquote(&title)).unwrap_or(video_title);
            (opt(&raw.artist).or(left).or(channel_artist), title)
        }
    };
    let year = raw
        .release_year
        .or_else(|| raw.upload_date.as_deref()?.get(..4)?.parse().ok())
        .filter(|y| (1..=9999).contains(y));
    TrackMeta {
        title,
        artist,
        album: opt(&raw.album),
        year,
    }
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// `Foo - Topic` → `Foo`, `FooVEVO` → `Foo`.
fn strip_channel_suffix(u: &str) -> &str {
    let u = u.trim();
    let u = u.strip_suffix(" - Topic").unwrap_or(u);
    u.strip_suffix("VEVO").unwrap_or(u).trim()
}

/// Separators between artist and title, tried at the earliest position.
const SEPARATORS: &[&str] = &[" - ", " – ", " — ", " -- "];

fn split_artist(s: &str) -> Option<(&str, &str)> {
    SEPARATORS
        .iter()
        .filter_map(|sep| s.find(sep).map(|i| (i, sep.len())))
        .min()
        .map(|(i, len)| (&s[..i], &s[i + len..]))
}

/// Words that make a bracketed group noise: `(Official Video)`, `[HQ]`, `(Remastered 2011)`.
const NOISE: &[&str] = &[
    "official",
    "ufficiale",
    "video",
    "videoclip",
    "clip",
    "audio",
    "visual",
    "visualizer",
    "visualiser",
    "lyric",
    "lyrics",
    "testo",
    "hq",
    "hd",
    "4k",
    "remaster",
    "remastered",
    "remasterizzato",
    "mv",
];

/// Of [`NOISE`], the words that also mark a trailing *unbracketed* run as noise
/// (`Song REMASTERED`, `Song - HQ`, `Song Official Video`), while `Video Games` stays.
const MARKERS: &[&str] = &[
    "official",
    "ufficiale",
    "videoclip",
    "visualizer",
    "visualiser",
    "hq",
    "hd",
    "4k",
    "remaster",
    "remastered",
    "remasterizzato",
];

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn is_year(w: &str) -> bool {
    w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit())
}

/// Removes noise from a title part: bracketed noise groups anywhere, then a trailing run of
/// noise words if it contains a marker, then dangling separators.
fn clean(s: &str) -> String {
    let s = strip_noise_groups(s);
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let (mut keep, mut marker) = (tokens.len(), false);
    while keep > 0 {
        let ws = words(tokens[keep - 1]);
        // Pure punctuation (`-`, `|`) is part of the run.
        if !ws.iter().all(|w| NOISE.contains(&w.as_str()) || is_year(w)) {
            break;
        }
        marker |= ws.iter().any(|w| MARKERS.contains(&w.as_str()));
        keep -= 1;
    }
    let s = if marker && tokens[..keep].iter().any(|t| !words(t).is_empty()) {
        tokens[..keep].join(" ")
    } else {
        s
    };
    s.trim_end_matches(|c: char| c.is_whitespace() || "-–—|:,~".contains(c))
        .trim()
        .to_owned()
}

/// Drops `(...)`, `[...]` and `【...】` groups that contain a [`NOISE`] word.
fn strip_noise_groups(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find(['(', '[', '【']) {
        let open_ch = rest[open..].chars().next().unwrap();
        let close_ch = match open_ch {
            '(' => ')',
            '[' => ']',
            _ => '】',
        };
        let inner_start = open + open_ch.len_utf8();
        let Some(close) = rest[inner_start..].find(close_ch).map(|i| i + inner_start) else {
            break;
        };
        let inner = &rest[inner_start..close];
        out.push_str(&rest[..open]);
        if !words(inner).iter().any(|w| NOISE.contains(&w.as_str())) {
            out.push_str(&rest[open..close + close_ch.len_utf8()]);
        }
        rest = &rest[close + close_ch.len_utf8()..];
    }
    out.push_str(rest);
    // Collapse the double spaces left by removed groups.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `"Title"` → `Title` (also curly and single quotes).
fn unquote(s: &str) -> String {
    let t = s.trim();
    for (a, b) in [('"', '"'), ('“', '”'), ('\'', '\''), ('‘', '’'), ('«', '»')] {
        if let Some(inner) = t.strip_prefix(a).and_then(|r| r.strip_suffix(b))
            && !inner.contains(a)
        {
            return inner.trim().to_owned();
        }
    }
    t.to_owned()
}

#[cfg(test)]
#[path = "meta_tests.rs"]
mod tests;
