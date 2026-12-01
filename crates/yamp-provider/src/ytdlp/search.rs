//! Tolerant parsing of `yt-dlp -J --flat-playlist ytsearchN:...` output.
//!
//! Only `id` is required per entry; everything else falls back or is left empty. Live and
//! upcoming streams and nested playlists are skipped (nothing to download as a file).

use serde_json::Value;

use crate::{Error, RemoteTrack};

pub(super) fn parse(json: &[u8]) -> Result<Vec<RemoteTrack>, Error> {
    let root: Value = serde_json::from_slice(json)
        .map_err(|e| Error::Failed(format!("unreadable yt-dlp output: {e}")))?;
    let entries = root
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(entries.iter().filter_map(entry).collect())
}

fn entry(v: &Value) -> Option<RemoteTrack> {
    let str_field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if matches!(str_field("_type"), Some("playlist")) {
        return None;
    }
    if matches!(str_field("live_status"), Some("is_live" | "is_upcoming")) {
        return None;
    }
    let id = str_field("id")?.to_owned();
    let title = str_field("title").unwrap_or(&id).to_owned();
    let uploader = ["uploader", "channel", "uploader_id"]
        .into_iter()
        .find_map(str_field)
        .map(str::to_owned);
    let duration_ms = v
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| (d * 1000.0).round() as u64);
    let url = ["webpage_url", "url"]
        .into_iter()
        .find_map(str_field)
        .map(str::to_owned);
    Some(RemoteTrack {
        id,
        title,
        uploader,
        duration_ms,
        url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path).unwrap()
    }

    #[test]
    fn parses_a_recorded_search() {
        let tracks = parse(&fixture("search_ytsearch3.json")).unwrap();
        // Two of the three results are live streams.
        assert_eq!(
            tracks,
            vec![RemoteTrack {
                id: "n61ULEU7CO0".into(),
                title: "Best of lofi hip hop 2021 ✨ [beats to relax/study to]".into(),
                uploader: Some("Lofi Girl".into()),
                duration_ms: Some(22_258_000),
                url: Some("https://www.youtube.com/watch?v=n61ULEU7CO0".into()),
            }]
        );
    }

    #[test]
    fn odd_entries_are_tolerated_or_skipped() {
        let tracks = parse(&fixture("search_odd.json")).unwrap();
        let ids: Vec<_> = tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["float_dur", "no_title", "neg"]);

        assert_eq!(tracks[0].duration_ms, Some(213_500));
        assert_eq!(tracks[0].uploader.as_deref(), Some("Only Channel"));
        assert_eq!(
            tracks[0].url.as_deref(),
            Some("https://www.youtube.com/watch?v=float_dur")
        );

        assert_eq!(tracks[1].title, "no_title");
        assert_eq!(tracks[1].duration_ms, None);
        assert_eq!(tracks[1].uploader.as_deref(), Some("@someone"));
        assert_eq!(tracks[1].url, None);

        assert_eq!(tracks[2].duration_ms, None);
    }

    #[test]
    fn missing_entries_is_empty_and_garbage_is_an_error() {
        assert_eq!(parse(br#"{"_type":"playlist"}"#).unwrap(), vec![]);
        assert!(parse(b"not json").is_err());
    }
}
