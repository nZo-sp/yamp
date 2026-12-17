//! Gap detection (spec 047 D8): proposed segments from the 10 ms RMS blocks of `peaks.bin`.
//!
//! A block is silent when every channel's RMS is below the threshold. A run of silent
//! blocks lasting at least `min_gap_ms` is a gap; the audio is split in the middle of each
//! gap. Silence at the very start and end is trimmed (any length). Blocks missing from
//! `peaks.bin` (crash) count as sound, so they are kept.

use crate::peaks::{BLOCK_MS, Peak};
use crate::session::Segment;
use crate::waveform::read_blocks;
use crate::{Recorder, Result};

pub const DEFAULT_THRESHOLD_DB: f32 = -50.0;
pub const DEFAULT_MIN_GAP_MS: u64 = 1500;

impl Recorder {
    /// Proposed segments of the stopped session `id` (titles and overrides empty).
    /// `SessionBusy` while it is being recorded.
    pub fn detect_gaps(
        &self,
        id: &str,
        threshold_db: f32,
        min_gap_ms: u64,
    ) -> Result<Vec<Segment>> {
        self.check_not_busy(id)?;
        let session = self.session(id)?;
        let ch = usize::from(session.channels.max(1));
        let blocks = session.duration_ms.div_ceil(BLOCK_MS);
        let peaks = read_blocks(&self.store().peaks_path(id), session.channels, 0, blocks)?;
        let silent: Vec<bool> = (0..blocks as usize)
            .map(|b| {
                peaks
                    .get(b * ch..(b + 1) * ch)
                    .is_some_and(|p| is_silent(p, threshold_db))
            })
            .collect();
        Ok(segments(&silent, session.duration_ms, min_gap_ms)
            .into_iter()
            .map(|(start_ms, end_ms)| Segment {
                start_ms,
                end_ms,
                ..Segment::default()
            })
            .collect())
    }
}

fn is_silent(block: &[Peak], threshold_db: f32) -> bool {
    let limit = 10f64.powf(f64::from(threshold_db) / 20.0) * 65535.0;
    block.iter().all(|p| f64::from(p.rms) < limit)
}

/// `(start_ms, end_ms)` ranges from per-block silence flags.
fn segments(silent: &[bool], duration_ms: u64, min_gap_ms: u64) -> Vec<(u64, u64)> {
    let ms = |b: usize| (b as u64 * BLOCK_MS).min(duration_ms);
    let min_blocks = min_gap_ms.div_ceil(BLOCK_MS).max(1) as usize;
    let Some(first) = silent.iter().position(|s| !s) else {
        return Vec::new();
    };
    let last = silent.iter().rposition(|s| !s).unwrap_or(first) + 1; // exclusive
    let mut out = Vec::new();
    let mut start_ms = ms(first);
    let mut b = first;
    while b < last {
        if !silent[b] {
            b += 1;
            continue;
        }
        let run = b;
        while silent[b] {
            b += 1; // block `last - 1` is sound, so this stops before `last`
        }
        if b - run >= min_blocks {
            let mid = ms(run) + (ms(b) - ms(run)) / 2;
            out.push((start_ms, mid));
            start_ms = mid;
        }
    }
    out.push((start_ms, ms(last)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flags from a pattern: `#` = sound, `.` = silence, one char per block.
    fn flags(p: &str) -> Vec<bool> {
        p.chars().map(|c| c == '.').collect()
    }

    #[test]
    fn splits_in_the_middle_and_trims() {
        // 30 ms silence, 50 ms sound, 40 ms gap, 30 ms sound, 20 ms silence.
        let f = flags("...#####....###..");
        assert_eq!(segments(&f, 170, 40), [(30, 100), (100, 150)]);
        // A shorter run than min_gap is kept inside the segment.
        assert_eq!(segments(&f, 170, 50), [(30, 150)]);
    }

    #[test]
    fn edge_cases() {
        assert!(segments(&flags("....."), 50, 10).is_empty());
        assert!(segments(&[], 0, 10).is_empty());
        assert_eq!(segments(&flags("###"), 30, 10), [(0, 30)]);
        // The last block is partial: clamp to the duration.
        assert_eq!(segments(&flags("##.#"), 35, 10), [(0, 25), (25, 35)]);
        // min_gap 0 still needs one block.
        assert_eq!(segments(&flags("#.#"), 30, 0), [(0, 15), (15, 30)]);
    }

    #[test]
    fn silence_uses_the_loudest_channel() {
        let quiet = Peak {
            min: 0,
            max: 0,
            rms: 100,
        }; // ≈ -56 dB
        let loud = Peak {
            min: 0,
            max: 0,
            rms: 1000,
        }; // ≈ -36 dB
        assert!(is_silent(&[quiet, quiet], -50.0));
        assert!(!is_silent(&[quiet, loud], -50.0));
        assert!(!is_silent(&[quiet], -60.0));
    }

    #[test]
    fn detects_on_a_session() {
        use crate::recorder::fake::FakeBackend;
        use crate::{Error, SessionStore};
        let dir = tempfile::tempdir().unwrap();
        let cap = FakeBackend::default();
        let rec = Recorder::new(
            SessionStore::new(dir.path()),
            Box::new(cap.clone()),
            std::sync::Arc::new(|_| {}),
        );
        let id = rec.start(None).unwrap().session_id.unwrap();
        // 1 kHz stereo: 0.2 s silence, 1 s tone, 2 s silence, 0.5 s tone, 0.3 s silence.
        let tone = |ms: usize| [0.5f32, -0.5].repeat(ms);
        let quiet = |ms: usize| vec![0.0f32; 2 * ms];
        for part in [quiet(200), tone(1000), quiet(2000), tone(500), quiet(300)] {
            cap.push(&part);
        }
        assert!(matches!(
            rec.detect_gaps(&id, -50.0, 1500),
            Err(Error::SessionBusy(_))
        ));
        rec.stop().unwrap();
        let segs = rec.detect_gaps(&id, -50.0, 1500).unwrap();
        let ranges: Vec<_> = segs.iter().map(|s| (s.start_ms, s.end_ms)).collect();
        assert_eq!(ranges, [(200, 2200), (2200, 3700)]);
        assert!(segs.iter().all(|s| s.title.is_none()));
        // A longer min gap keeps one segment.
        let segs = rec.detect_gaps(&id, -50.0, 2500).unwrap();
        assert_eq!((segs[0].start_ms, segs[0].end_ms), (200, 3700));
    }
}
