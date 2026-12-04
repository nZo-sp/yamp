//! Parsing of the lines `yt-dlp` prints during a download.
//!
//! We ask for one machine-readable progress line per update (`--newline` +
//! [`TEMPLATE`]) and one line with the final path (`--print after_move:...`). Fields
//! yt-dlp doesn't know print as `NA`; anything unparsable becomes `None`.

use std::path::PathBuf;

use crate::Progress;

const PROGRESS_PREFIX: &[u8] = b"yamp-progress ";
const FILE_PREFIX: &[u8] = b"yamp-file ";
const META_PREFIX: &[u8] = b"yamp-meta ";

/// `--progress-template`: status, downloaded, total, total estimate, speed (B/s), eta (s).
pub(super) const TEMPLATE: &str = "download:yamp-progress %(progress.status)s \
    %(progress.downloaded_bytes)s %(progress.total_bytes)s \
    %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s";
/// `--print` template for the final file path.
pub(super) const FILE_TEMPLATE: &str = "after_move:yamp-file %(filepath)s";
/// `--print` template for the raw metadata fields, as one JSON object (see `meta.rs`).
pub(super) const META_TEMPLATE: &str = "after_move:yamp-meta \
    %(.{title,uploader,channel,artist,artists,track,album,release_year,upload_date})j";

#[derive(Debug, PartialEq)]
pub(super) enum Line {
    Progress(Progress),
    File(PathBuf),
    /// The raw metadata JSON (unparsed).
    Meta(Vec<u8>),
    Other,
}

/// Parses one stdout line (without the trailing newline).
pub(super) fn parse_line(line: &[u8]) -> Line {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if let Some(path) = line.strip_prefix(FILE_PREFIX) {
        if path.is_empty() {
            return Line::Other;
        }
        // yt-dlp is instructed to emit UTF-8 on Windows. Lossy decoding keeps a malformed
        // third-party line from aborting the download parser.
        return Line::File(PathBuf::from(String::from_utf8_lossy(path).as_ref()));
    }
    if let Some(json) = line.strip_prefix(META_PREFIX) {
        return Line::Meta(json.to_vec());
    }
    let Some(rest) = line.strip_prefix(PROGRESS_PREFIX) else {
        return Line::Other;
    };
    let rest = String::from_utf8_lossy(rest);
    let mut f = rest.split_whitespace();
    let status = f.next().unwrap_or("");
    let mut num = || f.next().and_then(number);
    let (downloaded, total, estimate, speed, eta) = (num(), num(), num(), num(), num());
    let total = total.or(estimate);
    let percent = if status == "finished" {
        Some(100.0)
    } else {
        match (downloaded, total) {
            (Some(d), Some(t)) if t > 0 => Some((d as f64 / t as f64 * 100.0).min(100.0) as f32),
            _ => None,
        }
    };
    Line::Progress(Progress {
        percent,
        downloaded_bytes: downloaded,
        total_bytes: total,
        speed_bps: speed,
        eta_secs: eta,
    })
}

/// A non-negative finite number (int or float) → `u64`; `NA`/garbage → `None`.
fn number(s: &str) -> Option<u64> {
    let v: f64 = s.parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| v.round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<Line> {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path)
            .unwrap()
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(parse_line)
            .collect()
    }

    fn progress(l: &Line) -> &Progress {
        match l {
            Line::Progress(p) => p,
            other => panic!("not progress: {other:?}"),
        }
    }

    #[test]
    fn recorded_m4a_download() {
        let lines = fixture("download_m4a.stdout");
        let first = progress(&lines[0]);
        assert_eq!(first.downloaded_bytes, Some(1024));
        assert_eq!(first.total_bytes, Some(1_901_523));
        assert_eq!(first.speed_bps, Some(203_727));
        assert_eq!(first.eta_secs, Some(9));
        assert!(first.percent.unwrap() < 1.0);

        let finished = progress(&lines[lines.len() - 2]);
        assert_eq!(finished.percent, Some(100.0));
        assert_eq!(finished.eta_secs, None);
        assert_eq!(
            lines.last().unwrap(),
            &Line::File(PathBuf::from(
                "/music/downloads/Warner Classics - Rostropovich records the Prelude from \
                 Bach Cello Suite No.1 BWV 1007 [Ml14kGHCBg0].m4a"
            ))
        );
    }

    #[test]
    fn odd_lines_are_tolerated() {
        let lines = fixture("download_odd.stdout");
        assert_eq!(lines[0], Line::Other);
        assert_eq!(progress(&lines[1]), &Progress::default());

        // Estimate stands in for a missing total; float speed is rounded.
        let p = progress(&lines[2]);
        assert_eq!(p.total_bytes, Some(1000));
        assert_eq!(p.percent, Some(50.0));
        assert_eq!(p.speed_bps, Some(251));

        // Downloaded > total is capped at 100 %.
        assert_eq!(progress(&lines[3]).percent, Some(100.0));

        // Negative, garbage, NaN and inf are dropped.
        let p = progress(&lines[4]);
        assert_eq!(p.downloaded_bytes, None);
        assert_eq!(p.total_bytes, Some(1000));
        assert_eq!(p.speed_bps, None);
        assert_eq!(p.eta_secs, None);
        assert_eq!(p.percent, None);

        assert_eq!(
            parse_line(br#"yamp-meta {"title": "T"}"#),
            Line::Meta(br#"{"title": "T"}"#.to_vec())
        );
        // A bare prefix without the trailing space is just noise.
        assert_eq!(lines[5], Line::Other);
        assert_eq!(progress(&lines[6]).percent, Some(100.0));
        assert_eq!(
            lines[7],
            Line::File("/music/downloads/NA - Weird – title [abc_-1].mp3".into())
        );
    }

    #[test]
    fn crlf_and_empty_file_lines() {
        assert_eq!(
            parse_line(b"yamp-file /a/b.m4a\r"),
            Line::File("/a/b.m4a".into())
        );
        assert_eq!(parse_line(b"yamp-file "), Line::Other);
    }
}
