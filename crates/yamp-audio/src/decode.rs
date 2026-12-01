//! symphonia wrapper: file → interleaved f32 chunks.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use crate::{Error, Result, StreamSpec};

/// Consecutive bad packets tolerated before the stream counts as broken.
const MAX_BAD_PACKETS: u32 = 64;

/// Decodes one audio file. Not `Send`: create and use it on the engine thread.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    spec: StreamSpec,
    duration_ms: Option<u64>,
    /// First chunk, decoded in `open` to learn the real spec and validate the file.
    pending: Option<Vec<f32>>,
    /// Source frames still to drop after an accurate seek landed early.
    skip_frames: u64,
}

impl Decoder {
    /// Opens the file and decodes the first packet (so broken files fail here).
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| Error::Open(path.to_path_buf(), e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| Error::Unsupported(e.to_string()))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| Error::Unsupported("no audio track".into()))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| Error::Unsupported("no audio codec parameters".into()))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| Error::Unsupported(e.to_string()))?;

        let time_base = track.time_base;
        let duration_ms = match (time_base, track.duration) {
            (Some(tb), Some(d)) => tb.calc_duration(d).map(|t| t.as_millis().max(0) as u64),
            _ => None,
        }
        .or_else(|| {
            let rate = u64::from(params.sample_rate?);
            track.num_frames.map(|n| n * 1000 / rate.max(1))
        });
        let fallback = StreamSpec::new(
            params.sample_rate.unwrap_or(0),
            params.channels.as_ref().map_or(0, |c| c.count() as u16),
        );
        let track_id = track.id;

        let mut this = Self {
            format,
            decoder,
            track_id,
            time_base,
            spec: fallback,
            duration_ms,
            pending: None,
            skip_frames: 0,
        };
        let mut first = Vec::new();
        if !this.decode_next(&mut first)? {
            return Err(Error::Decode("stream has no audio".into()));
        }
        if this.spec.sample_rate == 0 || this.spec.channels == 0 {
            return Err(Error::Unsupported(
                "unknown sample rate or channel count".into(),
            ));
        }
        this.pending = Some(first);
        Ok(this)
    }

    /// Source format. May change after `next_chunk` (rare; the engine re-checks it).
    pub fn spec(&self) -> StreamSpec {
        self.spec
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Replaces `out` with the next decoded chunk (interleaved f32, whole frames).
    /// Returns `Ok(false)` at end of stream.
    pub fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        if let Some(first) = self.pending.take() {
            *out = first;
            return Ok(true);
        }
        loop {
            if !self.decode_next(out)? {
                return Ok(false);
            }
            if self.skip_frames == 0 {
                return Ok(true);
            }
            let ch = usize::from(self.spec.channels.max(1));
            let frames = (out.len() / ch) as u64;
            let skip = self.skip_frames.min(frames);
            self.skip_frames -= skip;
            out.drain(..skip as usize * ch);
            if !out.is_empty() {
                return Ok(true);
            }
        }
    }

    /// Seeks to `ms` (callers clamp it). Returns the position actually reached in ms.
    pub fn seek(&mut self, ms: u64) -> Result<u64> {
        self.pending = None;
        self.skip_frames = 0;
        let time = Time::try_from_secs_f64(ms as f64 / 1000.0)
            .ok_or_else(|| Error::Decode(format!("bad seek position {ms}")))?;
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| Error::Decode(e.to_string()))?;
        self.decoder.reset();
        let (Some(tb), rate) = (self.time_base, u64::from(self.spec.sample_rate)) else {
            return Ok(ms);
        };
        let to_ms = |ts: Timestamp| tb.calc_time(ts).map(|t| t.as_millis().max(0) as u64);
        let (Some(required), Some(actual)) = (to_ms(seeked.required_ts), to_ms(seeked.actual_ts))
        else {
            return Ok(ms);
        };
        if required > actual {
            self.skip_frames = (required - actual) * rate / 1000;
        }
        Ok(required.max(actual))
    }

    /// Decodes the next packet of our track into `out`. `Ok(false)` at end of stream.
    fn decode_next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        let mut bad = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                // Chained streams would need a new decoder; treat as the end of the song.
                Err(SymError::ResetRequired) => return Ok(false),
                Err(e) => return Err(Error::Decode(e.to_string())),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    if buf.frames() == 0 {
                        continue;
                    }
                    let spec = buf.spec();
                    self.spec = StreamSpec::new(spec.rate(), spec.channels().count() as u16);
                    out.clear();
                    out.resize(buf.samples_interleaved(), 0.0);
                    buf.copy_to_slice_interleaved(&mut out[..]);
                    return Ok(true);
                }
                Err(e @ (SymError::DecodeError(_) | SymError::IoError(_)))
                    if bad < MAX_BAD_PACKETS =>
                {
                    bad += 1;
                    tracing::debug!("skipping bad packet: {e}");
                }
                Err(e) => return Err(Error::Decode(e.to_string())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::write_wav;

    #[test]
    fn decodes_all_frames_of_a_wav() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 44_100, 2, 4_410); // 100 ms
        let mut d = Decoder::open(&path).unwrap();
        assert_eq!(d.spec(), StreamSpec::new(44_100, 2));
        assert_eq!(d.duration_ms(), Some(100));
        let mut buf = Vec::new();
        let mut total = 0;
        while d.next_chunk(&mut buf).unwrap() {
            total += buf.len();
        }
        assert_eq!(total, 4_410 * 2);
    }

    #[test]
    fn seek_skips_to_the_requested_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 8_000, 1, 8_000); // 1 s
        let mut d = Decoder::open(&path).unwrap();
        assert_eq!(d.seek(250).unwrap(), 250);
        let mut buf = Vec::new();
        let mut total = 0;
        while d.next_chunk(&mut buf).unwrap() {
            total += buf.len();
        }
        assert_eq!(total, 6_000);
    }

    #[test]
    fn garbage_file_fails_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.mp3");
        std::fs::write(&path, b"definitely not audio").unwrap();
        assert!(Decoder::open(&path).is_err());
    }
}
