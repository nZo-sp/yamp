//! Waveform query (spec 047 D6): per-bucket min/max per channel from `peaks.bin`.
//!
//! Values are on the u8 scale: `0` = -1.0, `128` = 0.0, `255` = +1.0. A bucket covers
//! whole 10 ms blocks; when there are more buckets than blocks, a bucket repeats the block
//! under it. Buckets past the end of the peaks (live tail not yet written, crash) are flat
//! (`128`).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::peaks::{BLOCK_MS, BYTES_PER_CHANNEL, Peak, blocks_in};
use crate::{Recorder, Result};

/// Most buckets one query may ask for.
pub const MAX_BUCKETS: usize = 4096;
/// The u8 value of silence.
pub const CENTER: u8 = 128;

/// One channel's buckets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelWave {
    pub min: Vec<u8>,
    pub max: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waveform {
    /// The range actually covered (clamped to the recording).
    pub from_ms: u64,
    pub to_ms: u64,
    /// Length of the recording (live: what is on disk now).
    pub duration_ms: u64,
    pub channels: Vec<ChannelWave>,
}

impl Recorder {
    /// The waveform of session `id` between `from_ms` and `to_ms` (`None`: the end) in
    /// `buckets` buckets (1..=[`MAX_BUCKETS`]). Works on a running recording.
    pub fn waveform(
        &self,
        id: &str,
        from_ms: u64,
        to_ms: Option<u64>,
        buckets: usize,
    ) -> Result<Waveform> {
        let session = self.session(id)?;
        self.flush_live(id);
        let path = self.store().peaks_path(id);
        compute(
            &path,
            session.channels,
            session.duration_ms,
            from_ms,
            to_ms,
            buckets,
        )
    }
}

fn compute(
    path: &Path,
    channels: u16,
    duration_ms: u64,
    from_ms: u64,
    to_ms: Option<u64>,
    buckets: usize,
) -> Result<Waveform> {
    let ch = usize::from(channels.max(1));
    let buckets = buckets.clamp(1, MAX_BUCKETS);
    let to_ms = to_ms.unwrap_or(duration_ms).min(duration_ms);
    let from_ms = from_ms.min(to_ms);
    let mut out = Waveform {
        from_ms,
        to_ms,
        duration_ms,
        channels: vec![
            ChannelWave {
                min: Vec::with_capacity(buckets),
                max: Vec::with_capacity(buckets),
            };
            ch
        ],
    };
    if to_ms == from_ms {
        return Ok(out);
    }

    let first = from_ms / BLOCK_MS;
    let last = to_ms.div_ceil(BLOCK_MS); // exclusive
    let peaks = read_blocks(path, channels, first, last)?;
    let span = last - first;
    for b in 0..buckets as u64 {
        let lo = b * span / buckets as u64;
        let hi = ((b + 1) * span / buckets as u64).max(lo + 1);
        for (c, wave) in out.channels.iter_mut().enumerate() {
            let mut mn = i16::MAX;
            let mut mx = i16::MIN;
            for blk in lo..hi {
                if let Some(p) = peaks.get(blk as usize * ch + c) {
                    mn = mn.min(p.min);
                    mx = mx.max(p.max);
                }
            }
            if mn > mx {
                wave.min.push(CENTER);
                wave.max.push(CENTER);
            } else {
                wave.min.push(to_u8(mn));
                wave.max.push(to_u8(mx));
            }
        }
    }
    Ok(out)
}

/// Reads blocks `[first, last)` (fewer if the file is shorter), flattened per channel.
pub(crate) fn read_blocks(path: &Path, channels: u16, first: u64, last: u64) -> Result<Vec<Peak>> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let rec = u64::from(channels.max(1)) * BYTES_PER_CHANNEL as u64;
    let available = blocks_in(f.metadata()?.len(), channels);
    let last = last.min(available);
    if first >= last {
        return Ok(Vec::new());
    }
    f.seek(SeekFrom::Start(first * rec))?;
    let mut buf = vec![0u8; ((last - first) * rec) as usize];
    f.read_exact(&mut buf)?;
    Ok(buf
        .as_chunks::<BYTES_PER_CHANNEL>()
        .0
        .iter()
        .map(|c| Peak::from_bytes(c))
        .collect())
}

/// i16 sample → u8 (0 = -1, 128 = 0, 255 = +1).
fn to_u8(v: i16) -> u8 {
    let f = (f32::from(v) / 32767.0).clamp(-1.0, 1.0);
    ((f + 1.0) * 127.5).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PeaksWriter;

    #[test]
    fn u8_scale() {
        assert_eq!(to_u8(0), CENTER);
        assert_eq!(to_u8(i16::MIN), 0);
        assert_eq!(to_u8(-32767), 0);
        assert_eq!(to_u8(i16::MAX), 255);
    }

    /// 1 s at 1 kHz stereo: block i has left = ±i/100, right = 0.
    fn file(dir: &Path) -> std::path::PathBuf {
        let p = dir.join("peaks.bin");
        let mut w = PeaksWriter::create(&p, 1000, 2).unwrap();
        for i in 0..100 {
            let a = i as f32 / 100.0;
            let mut s = Vec::new();
            for k in 0..10 {
                s.extend_from_slice(&[if k == 0 { -a } else { a }, 0.0]);
            }
            w.write(&s).unwrap();
        }
        w.finish().unwrap();
        p
    }

    #[test]
    fn buckets_take_min_and_max() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(dir.path());
        let w = compute(&p, 2, 1000, 0, None, 4).unwrap();
        assert_eq!((w.from_ms, w.to_ms, w.duration_ms), (0, 1000, 1000));
        assert_eq!(w.channels.len(), 2);
        // Bucket 3 covers blocks 75..100: max 0.99, min -0.99.
        assert_eq!(
            w.channels[0].max[3],
            to_u8((0.99f32 * 32767.0).round() as i16)
        );
        assert_eq!(
            w.channels[0].min[3],
            to_u8((-0.99f32 * 32767.0).round() as i16)
        );
        assert_eq!(
            w.channels[0].max[0],
            to_u8((0.24f32 * 32767.0).round() as i16)
        );
        assert_eq!(w.channels[1].max, [CENTER; 4]);
        assert_eq!(w.channels[1].min, [CENTER; 4]);
    }

    #[test]
    fn zoomed_in_repeats_blocks_and_clamps() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(dir.path());
        // 20 ms (2 blocks) over 4 buckets.
        let w = compute(&p, 2, 1000, 500, Some(520), 4).unwrap();
        let b50 = to_u8((0.5f32 * 32767.0).round() as i16);
        let b51 = to_u8((0.51f32 * 32767.0).round() as i16);
        assert_eq!(w.channels[0].max, [b50, b50, b51, b51]);
        // Past the end: clamped.
        let w = compute(&p, 2, 1000, 900, Some(5000), 10).unwrap();
        assert_eq!((w.from_ms, w.to_ms), (900, 1000));
        let w = compute(&p, 2, 1000, 2000, None, 10).unwrap();
        assert_eq!((w.from_ms, w.to_ms), (1000, 1000));
        assert!(w.channels[0].max.is_empty());
    }

    #[test]
    fn live_tail_of_a_running_recording() {
        use crate::recorder::fake::FakeBackend;
        use crate::{Recorder, SessionStore};
        let dir = tempfile::tempdir().unwrap();
        let cap = FakeBackend::default();
        let rec = Recorder::new(
            SessionStore::new(dir.path()),
            Box::new(cap.clone()),
            std::sync::Arc::new(|_| {}),
        );
        let id = rec.start(None).unwrap().session_id.unwrap();
        cap.push(&[0.5; 2 * 300]); // 300 ms at 1 kHz
        let w = rec.waveform(&id, 0, None, 3).unwrap();
        assert_eq!(w.duration_ms, 300);
        assert_eq!(w.channels[1].max, [to_u8(16384); 3]);
        rec.stop().unwrap();
        let w = rec.waveform(&id, 0, None, 3).unwrap();
        assert_eq!(w.channels[0].max, [to_u8(16384); 3]);
        assert!(matches!(
            rec.waveform("nope", 0, None, 3),
            Err(crate::Error::NoSuchSession(_))
        ));
    }

    #[test]
    fn missing_tail_is_flat() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(dir.path());
        // The session says 2 s but the peaks hold 1 s (crash).
        let w = compute(&p, 2, 2000, 0, None, 2).unwrap();
        assert_ne!(w.channels[0].max[0], CENTER);
        assert_eq!(w.channels[0].max[1], CENTER);
        let w = compute(&dir.path().join("none"), 2, 2000, 0, None, 2).unwrap();
        assert_eq!(w.channels[0].max, [CENTER; 2]);
    }
}
