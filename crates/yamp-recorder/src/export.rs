//! Export of one segment to a tagged 24-bit FLAC file (spec 047 D7, D9, D11).
//!
//! The segment's boundaries snap to the nearest zero crossing within [`SNAP_MS`] (on the
//! channel sum) and get a linear [`FADE_MS`] fade in and out, so the cut doesn't click.
//! The FLAC is encoded frame by frame while reading the WAV (memory stays small for long
//! segments); STREAMINFO is rewritten at the end. It is written to a hidden temporary file
//! next to the target, tagged with lofty, then renamed.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream, StreamInfo};
use flacenc::error::Verify;
use flacenc::source::{Context, Fill, FrameBuf};
use lofty::config::WriteOptions;
use lofty::prelude::*;
use lofty::tag::items::Timestamp;
use lofty::tag::{Tag, TagType};

use crate::session::Session;
use crate::wav::HEADER_LEN;
use crate::{Error, Result};

/// Boundaries move to a zero crossing at most this far away.
pub const SNAP_MS: u64 = 5;
/// Fade in/out length.
pub const FADE_MS: u64 = 5;
/// The default `recorder.subdir` of the library.
pub const DEFAULT_SUBDIR: &str = "recordings";
const BYTES_PER_SAMPLE: usize = 3;
const BITS: usize = 24;
const BLOCK_SIZE: usize = 4096;
/// Longest file or folder name part, in bytes (before ` (2)` and the extension).
const MAX_NAME: usize = 120;

/// The resolved metadata of one exported track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackMeta {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    /// yamp tags (shared, then the segment's own; no duplicates).
    pub tags: Vec<String>,
    /// 1-based position among the segments, and the segment count.
    pub track: u32,
    pub track_total: u32,
}

impl Session {
    /// The metadata of segment `index` (0-based): the shared values replaced by its
    /// overrides, its tags added to the shared ones, title `Track N` when unset.
    /// `None` if there is no such segment.
    pub fn track_meta(&self, index: usize) -> Option<TrackMeta> {
        let seg = self.segments.get(index)?;
        let (s, o) = (&self.shared, &seg.overrides);
        let mut tags = s.tags.clone();
        for t in &o.tags {
            if !tags.contains(t) {
                tags.push(t.clone());
            }
        }
        let n = index as u32 + 1;
        Some(TrackMeta {
            title: seg.title.clone().unwrap_or_else(|| format!("Track {n}")),
            artist: o.artist.clone().or_else(|| s.artist.clone()),
            album: o.album.clone().or_else(|| s.album.clone()),
            album_artist: o.album_artist.clone().or_else(|| s.album_artist.clone()),
            year: o.year.or(s.year),
            genre: o.genre.clone().or_else(|| s.genre.clone()),
            tags,
            track: n,
            track_total: self.segments.len() as u32,
        })
    }
}

/// A free target path for `meta` under `dir` (the library's recordings folder):
/// `<album artist|artist|Unknown Artist>/<album|session name>/<NN> <title>.flac`, names
/// made safe, ` (2)`, ` (3)`, … appended if the file exists.
pub fn track_path(dir: &Path, session_name: &str, meta: &TrackMeta) -> PathBuf {
    let artist = meta
        .album_artist
        .as_deref()
        .or(meta.artist.as_deref())
        .unwrap_or("Unknown Artist");
    let album = meta.album.as_deref().unwrap_or(session_name);
    let folder = dir
        .join(safe_name(artist, "Unknown Artist"))
        .join(safe_name(album, "Recording"));
    let width = meta.track_total.to_string().len().max(2);
    let stem = format!("{:0width$} {}", meta.track, safe_name(&meta.title, "Track"));
    let mut path = folder.join(format!("{stem}.flac"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{stem} ({n}).flac"));
        n += 1;
    }
    path
}

/// `name` as a file or folder name, valid on Linux and Windows: no separators,
/// Windows-invalid or control characters, no leading `.`, no trailing spaces/dots, not a
/// reserved device name, at most [`MAX_NAME`] bytes. `fallback` if nothing is left.
fn safe_name(name: &str, fallback: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect();
    let mut s = s
        .trim()
        .trim_start_matches('.')
        .trim_end_matches([' ', '.'])
        .trim_start()
        .to_owned();
    if s.len() > MAX_NAME {
        let mut end = MAX_NAME;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.truncate(s.trim_end_matches([' ', '.']).len());
    }
    if s.is_empty() {
        return fallback.to_owned();
    }
    let upper = s.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    s
}

/// Encodes `[start_ms, end_ms)` of the 24-bit `wav` to the FLAC file `dest` and tags it.
pub fn export(
    wav: &Path,
    sample_rate: u32,
    channels: u16,
    start_ms: u64,
    end_ms: u64,
    dest: &Path,
    meta: &TrackMeta,
) -> Result<()> {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dest.with_file_name(format!(".{name}.part.flac"));
    let r = encode(wav, sample_rate, channels, start_ms, end_ms, &tmp)
        .and_then(|()| write_tags(&tmp, meta))
        .and_then(|()| Ok(std::fs::rename(&tmp, dest)?));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

struct WavReader {
    file: File,
    channels: usize,
    frames: u64,
}

impl WavReader {
    fn open(path: &Path, channels: u16) -> Result<Self> {
        let file = File::open(path)?;
        let channels = usize::from(channels.max(1));
        let data = file.metadata()?.len().saturating_sub(HEADER_LEN);
        Ok(Self {
            file,
            channels,
            frames: data / (BYTES_PER_SAMPLE * channels) as u64,
        })
    }

    /// Reads frames `[from, from + n)` as interleaved 24-bit samples into `out`.
    fn read(&mut self, from: u64, n: usize, buf: &mut Vec<u8>, out: &mut Vec<i32>) -> Result<()> {
        let frame_bytes = BYTES_PER_SAMPLE * self.channels;
        self.file
            .seek(SeekFrom::Start(HEADER_LEN + from * frame_bytes as u64))?;
        buf.resize(n * frame_bytes, 0);
        self.file.read_exact(buf)?;
        out.clear();
        out.extend(
            buf.as_chunks::<BYTES_PER_SAMPLE>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8),
        );
        Ok(())
    }

    /// The frame nearest `at` within `radius` where the channel sum crosses zero (the
    /// cut goes before that frame); `at` if there is none.
    fn snap(&mut self, at: u64, radius: u64) -> Result<u64> {
        let lo = at.saturating_sub(radius).max(1) - 1;
        let hi = (at + radius).min(self.frames);
        if hi <= lo + 1 {
            return Ok(at);
        }
        let (mut buf, mut s) = (Vec::new(), Vec::new());
        self.read(lo, (hi - lo) as usize, &mut buf, &mut s)?;
        let sums: Vec<i64> = s
            .chunks_exact(self.channels)
            .map(|f| f.iter().map(|&v| i64::from(v)).sum())
            .collect();
        let best = (1..sums.len())
            .filter(|&i| {
                let (a, b) = (sums[i - 1], sums[i]);
                b == 0 || (a < 0) != (b < 0)
            })
            .map(|i| lo + i as u64)
            .min_by_key(|&f| f.abs_diff(at));
        Ok(best.unwrap_or(at))
    }
}

fn encode(
    wav: &Path,
    sample_rate: u32,
    channels: u16,
    start_ms: u64,
    end_ms: u64,
    dest: &Path,
) -> Result<()> {
    let enc_err = |e: &dyn std::fmt::Display| Error::Export(format!("FLAC encoder: {e}"));
    let rate = u64::from(sample_rate.max(1));
    let mut wav = WavReader::open(wav, channels)?;
    let ch = wav.channels;
    let to_frame = |ms: u64| (ms * rate / 1000).min(wav.frames);
    let (mut start, mut end) = (to_frame(start_ms), to_frame(end_ms));
    let radius = SNAP_MS * rate / 1000;
    let (s, e) = (wav.snap(start, radius)?, wav.snap(end, radius)?);
    if s < e {
        (start, end) = (s, e);
    }
    if start >= end {
        return Err(Error::Export("the segment is empty".into()));
    }
    let len = end - start;
    let fade = (FADE_MS * rate / 1000).min(len / 2).max(1);

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| enc_err(&e))?;
    let mut info = StreamInfo::new(sample_rate as usize, ch, BITS).map_err(|e| enc_err(&e))?;
    let header = |info: &StreamInfo| -> Result<Vec<u8>> {
        let mut stream = Stream::new(sample_rate as usize, ch, BITS).map_err(|e| enc_err(&e))?;
        *stream.stream_info_mut() = info.clone();
        let mut sink = ByteSink::new();
        stream.write(&mut sink).map_err(|e| enc_err(&e))?;
        Ok(sink.as_slice().to_vec())
    };

    let mut out = BufWriter::new(File::create(dest)?);
    let first = header(&info)?;
    out.write_all(&first)?;
    let mut fb = (
        FrameBuf::with_size(ch, BLOCK_SIZE).map_err(|e| enc_err(&e))?,
        Context::new(BITS, ch),
    );
    let (mut buf, mut samples, mut sink) = (Vec::new(), Vec::new(), ByteSink::new());
    let mut pos = 0u64; // frames done, relative to `start`
    while pos < len {
        let n = (len - pos).min(BLOCK_SIZE as u64) as usize;
        wav.read(start + pos, n, &mut buf, &mut samples)?;
        for (i, frame) in samples.chunks_exact_mut(ch).enumerate() {
            let k = pos + i as u64;
            let from_end = len - 1 - k;
            let edge = k.min(from_end);
            if edge < fade {
                let g = edge as f64 / fade as f64;
                for v in frame {
                    *v = (f64::from(*v) * g).round() as i32;
                }
            }
        }
        fb.fill_interleaved(&samples).map_err(|e| enc_err(&e))?;
        let frame = flacenc::encode_fixed_size_frame(
            &config,
            &fb.0,
            fb.1.current_frame_number().unwrap_or(0),
            &info,
        )
        .map_err(|e| enc_err(&e))?;
        info.update_frame_info(&frame);
        sink.clear();
        frame.write(&mut sink).map_err(|e| enc_err(&e))?;
        out.write_all(sink.as_slice())?;
        pos += n as u64;
    }
    info.set_md5_digest(&fb.1.md5_digest());
    info.set_total_samples(len as usize);
    let block = BLOCK_SIZE.min(len as usize);
    info.set_block_sizes(block, block)
        .map_err(|e| enc_err(&e))?;
    let last = header(&info)?;
    debug_assert_eq!(first.len(), last.len());
    let mut file = out.into_inner().map_err(|e| e.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&last)?;
    file.sync_all()?;
    Ok(())
}

fn write_tags(path: &Path, meta: &TrackMeta) -> Result<()> {
    let err = |e: &dyn std::fmt::Display| Error::Export(format!("writing tags: {e}"));
    let mut tag = Tag::new(TagType::VorbisComments);
    tag.set_title(meta.title.clone());
    if let Some(v) = &meta.artist {
        tag.set_artist(v.clone());
    }
    if let Some(v) = &meta.album {
        tag.set_album(v.clone());
    }
    if let Some(v) = &meta.album_artist {
        tag.insert_text(ItemKey::AlbumArtist, v.clone());
    }
    if let Some(y) = meta.year.and_then(|y| u16::try_from(y).ok()) {
        tag.set_date(Timestamp {
            year: y,
            ..Default::default()
        });
    }
    if let Some(v) = &meta.genre {
        tag.set_genre(v.clone());
    }
    tag.set_track(meta.track);
    tag.set_track_total(meta.track_total);
    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| err(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Recorder;
    use crate::recorder::fake::FakeBackend;
    use crate::session::{Segment, SegmentMeta};
    use crate::{SessionStore, WavWriter};
    use yamp_audio::capture::CaptureFormat;

    fn meta(title: &str, track: u32, total: u32) -> TrackMeta {
        TrackMeta {
            title: title.into(),
            track,
            track_total: total,
            ..TrackMeta::default()
        }
    }

    #[test]
    fn track_meta_merges_shared_and_overrides() {
        let seg = |title: Option<&str>, o: SegmentMeta| Segment {
            start_ms: 0,
            end_ms: 1,
            title: title.map(Into::into),
            overrides: o,
        };
        let s = Session {
            id: "a".into(),
            name: "Radio".into(),
            source: String::new(),
            source_name: String::new(),
            created_ms: 0,
            duration_ms: 10,
            sample_rate: 1000,
            channels: 2,
            state: crate::SessionState::Stopped,
            saved: false,
            segments: vec![
                seg(None, SegmentMeta::default()),
                seg(
                    Some("Live"),
                    SegmentMeta {
                        artist: Some("Guest".into()),
                        year: Some(2001),
                        tags: vec!["live".into(), "radio".into()],
                        ..SegmentMeta::default()
                    },
                ),
            ],
            shared: SegmentMeta {
                artist: Some("DJ".into()),
                album: Some("Show".into()),
                year: Some(1999),
                tags: vec!["radio".into()],
                ..SegmentMeta::default()
            },
        };
        let a = s.track_meta(0).unwrap();
        assert_eq!(a.title, "Track 1");
        assert_eq!((a.artist.as_deref(), a.year), (Some("DJ"), Some(1999)));
        assert_eq!((a.track, a.track_total), (1, 2));
        let b = s.track_meta(1).unwrap();
        assert_eq!(b.title, "Live");
        assert_eq!(b.artist.as_deref(), Some("Guest"));
        assert_eq!(b.album.as_deref(), Some("Show"));
        assert_eq!(b.year, Some(2001));
        assert_eq!(b.tags, ["radio", "live"]);
        assert!(s.track_meta(2).is_none());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe_name("AC/DC: Live?", "x"), "AC_DC_ Live_");
        assert_eq!(safe_name(" ..hidden. ", "x"), "hidden");
        assert_eq!(safe_name("a\nb", "x"), "ab");
        assert_eq!(safe_name(" . ", "x"), "x");
        assert_eq!(safe_name("con", "x"), "_con");
        assert_eq!(safe_name("LPT1", "x"), "_LPT1");
        assert_eq!(safe_name("Lpt", "x"), "Lpt");
        let long = safe_name(&"è".repeat(100), "x");
        assert!(long.len() <= MAX_NAME && long.len() >= MAX_NAME - 1);
    }

    #[test]
    fn paths_and_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = meta("Intro", 3, 12);
        let p = track_path(dir.path(), "Radio", &m);
        assert_eq!(p, dir.path().join("Unknown Artist/Radio/03 Intro.flac"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        let p2 = track_path(dir.path(), "Radio", &m);
        assert_eq!(
            p2,
            dir.path().join("Unknown Artist/Radio/03 Intro (2).flac")
        );
        std::fs::write(&p2, b"x").unwrap();
        assert!(track_path(dir.path(), "Radio", &m).ends_with("03 Intro (3).flac"));

        m.artist = Some("DJ".into());
        m.album = Some("Show".into());
        m.track_total = 120;
        assert!(track_path(dir.path(), "Radio", &m).ends_with("DJ/Show/003 Intro.flac"));
        m.album_artist = Some("Various".into());
        assert!(track_path(dir.path(), "Radio", &m).ends_with("Various/Show/003 Intro.flac"));
    }

    #[test]
    fn snaps_to_the_nearest_zero_crossing() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 1000, 2).unwrap();
        // The channel sum changes sign before frames 103 and 110.
        let s: Vec<f32> = (0..200)
            .flat_map(|i| {
                let v = if (103..110).contains(&i) { -0.5 } else { 0.5 };
                [v, v * 0.5]
            })
            .collect();
        w.write(&s).unwrap();
        w.finish().unwrap();
        let mut r = WavReader::open(&p, 2).unwrap();
        assert_eq!(r.frames, 200);
        assert_eq!(r.snap(100, 5).unwrap(), 103);
        assert_eq!(r.snap(108, 5).unwrap(), 110);
        assert_eq!(r.snap(100, 2).unwrap(), 100);
        assert_eq!(r.snap(0, 5).unwrap(), 0);
        assert_eq!(r.snap(199, 5).unwrap(), 199);
    }

    #[test]
    fn exports_a_tagged_faded_flac() {
        let dir = tempfile::tempdir().unwrap();
        let cap = FakeBackend::default();
        *cap.format.lock().unwrap() = Some(CaptureFormat {
            sample_rate: 48_000,
            channels: 2,
        });
        let rec = Recorder::new(
            SessionStore::new(dir.path().join("rec")),
            Box::new(cap.clone()),
            std::sync::Arc::new(|_| {}),
        );
        let id = rec.start(None).unwrap().session_id.unwrap();
        // 1 s of a 100 Hz sine at 0.5: zero crossings every 5 ms.
        let tone: Vec<f32> = (0..48_000)
            .flat_map(|n| {
                let v = (std::f32::consts::TAU * 100.0 * n as f32 / 48_000.0).sin() * 0.5;
                [v, v]
            })
            .collect();
        cap.push(&tone);
        rec.stop().unwrap();
        let mut s = rec.session(&id).unwrap();
        s.name = "Radio".into();
        s.shared.artist = Some("DJ".into());
        s.shared.album_artist = Some("Various".into());
        s.shared.year = Some(2004);
        s.segments = vec![
            Segment {
                start_ms: 0,
                end_ms: 100,
                ..Segment::default()
            },
            Segment {
                start_ms: 102,
                end_ms: 603,
                title: Some("Song: B".into()),
                ..Segment::default()
            },
        ];
        rec.save_session(&s).unwrap();

        let lib = dir.path().join("lib");
        let job = rec.begin_save(&id).unwrap();
        let (path, m) = job.export(1, &lib).unwrap();
        assert_eq!(path, lib.join("Various/Radio/02 Song_ B.flac"));
        assert_eq!((m.track, m.track_total), (2, 2));
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "{leftovers:?}");

        // Decode: snapped to the crossings at 100 and 605 ms (within 5 ms), faded.
        let mut d = yamp_audio::Decoder::open(&path).unwrap();
        assert_eq!((d.spec().sample_rate, d.spec().channels), (48_000, 2));
        let (mut out, mut all) = (Vec::new(), Vec::new());
        while d.next_chunk(&mut out).unwrap() {
            all.extend_from_slice(&out);
        }
        let frames = all.len() / 2;
        assert!(
            frames.abs_diff(24_240) <= 2,
            "{frames} frames, expected about 24240 (505 ms)"
        );
        assert!(all[0].abs() < 1e-6 && all[all.len() - 1].abs() < 1e-6);
        // Full level in the middle, lower inside the fade.
        let peak = |r: std::ops::Range<usize>| {
            all[r.start * 2..r.end * 2]
                .iter()
                .fold(0f32, |m, v| m.max(v.abs()))
        };
        assert!((peak(1000..2000) - 0.5).abs() < 1e-3);
        assert!(peak(0..60) < 0.1);
        assert!(peak(frames - 60..frames) < 0.1);

        // Tags.
        let tf = lofty::read_from_path(&path).unwrap();
        let tag = tf.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Song: B"));
        assert_eq!(tag.artist().as_deref(), Some("DJ"));
        assert_eq!(tag.get_string(ItemKey::AlbumArtist), Some("Various"));
        assert_eq!(tag.album(), None);
        assert_eq!((tag.track(), tag.track_total()), (Some(2), Some(2)));
        assert_eq!(tag.date().map(|d| d.year), Some(2004));
        assert_eq!(tf.properties().bit_depth(), Some(24));

        assert!(matches!(job.export(5, &lib), Err(Error::Export(_))));
    }
}
