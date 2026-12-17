//! `peaks.bin`: per 10 ms block and per channel, the sample min, max and RMS.
//!
//! Block `i` covers frames `[i * rate / 100, (i + 1) * rate / 100)` (exact at any rate).
//! A record is `channels × [min: i16, max: i16, rms: u16]`, little endian (6 bytes per
//! channel). Values are scaled from -1..1 to the i16 range (RMS to 0..=65535).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Milliseconds per block.
pub const BLOCK_MS: u64 = 10;
/// Bytes per channel in a record.
pub const BYTES_PER_CHANNEL: usize = 6;

/// One block of one channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Peak {
    pub min: i16,
    pub max: i16,
    pub rms: u16,
}

impl Peak {
    fn to_bytes(self) -> [u8; BYTES_PER_CHANNEL] {
        let mut b = [0u8; BYTES_PER_CHANNEL];
        b[0..2].copy_from_slice(&self.min.to_le_bytes());
        b[2..4].copy_from_slice(&self.max.to_le_bytes());
        b[4..6].copy_from_slice(&self.rms.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8]) -> Self {
        Self {
            min: i16::from_le_bytes([b[0], b[1]]),
            max: i16::from_le_bytes([b[2], b[3]]),
            rms: u16::from_le_bytes([b[4], b[5]]),
        }
    }
}

/// Accumulates one block per channel.
#[derive(Debug, Clone, Copy)]
struct Acc {
    min: f32,
    max: f32,
    sum_sq: f64,
}

impl Acc {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
        sum_sq: 0.0,
    };

    fn peak(&self, frames: u64) -> Peak {
        let scale = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        if frames == 0 {
            return Peak::default();
        }
        let rms = (self.sum_sq / frames as f64).sqrt().min(1.0);
        Peak {
            min: scale(self.min),
            max: scale(self.max),
            rms: (rms * 65535.0).round() as u16,
        }
    }
}

/// Builds peaks from interleaved samples and appends finished blocks to a file.
pub struct PeaksWriter {
    file: BufWriter<File>,
    rate: u64,
    channels: usize,
    acc: Vec<Acc>,
    /// Frames seen so far (all blocks).
    frames: u64,
    /// Index of the block being accumulated.
    block: u64,
    /// Frame index where `block` ends.
    block_end: u64,
    /// Frames in the current block so far.
    in_block: u64,
}

impl PeaksWriter {
    /// Creates (truncates) `path`.
    pub fn create(path: &Path, sample_rate: u32, channels: u16) -> std::io::Result<Self> {
        let channels = usize::from(channels.max(1));
        let rate = u64::from(sample_rate.max(1));
        Ok(Self {
            file: BufWriter::new(File::create(path)?),
            rate,
            channels,
            acc: vec![Acc::EMPTY; channels],
            frames: 0,
            block: 0,
            block_end: block_start(1, rate),
            in_block: 0,
        })
    }

    /// Adds interleaved samples (a trailing partial frame is ignored).
    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        for frame in samples.chunks_exact(self.channels) {
            for (acc, &s) in self.acc.iter_mut().zip(frame) {
                acc.min = acc.min.min(s);
                acc.max = acc.max.max(s);
                acc.sum_sq += f64::from(s) * f64::from(s);
            }
            self.frames += 1;
            self.in_block += 1;
            if self.frames >= self.block_end {
                self.emit()?;
            }
        }
        Ok(())
    }

    /// Blocks written to the file (complete ones).
    pub fn blocks(&self) -> u64 {
        self.block
    }

    /// Flushes buffered records to the file.
    pub fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }

    /// Writes the partial last block (if any) and flushes.
    pub fn finish(mut self) -> std::io::Result<u64> {
        if self.in_block > 0 {
            self.emit()?;
        }
        self.file.flush()?;
        Ok(self.block)
    }

    fn emit(&mut self) -> std::io::Result<()> {
        for acc in &mut self.acc {
            self.file.write_all(&acc.peak(self.in_block).to_bytes())?;
            *acc = Acc::EMPTY;
        }
        self.block += 1;
        self.block_end = block_start(self.block + 1, self.rate);
        self.in_block = 0;
        Ok(())
    }
}

/// First frame of block `i`.
pub fn block_start(i: u64, rate: u64) -> u64 {
    i * rate / (1000 / BLOCK_MS)
}

/// Number of complete records in a peaks file of `len` bytes.
pub fn blocks_in(len: u64, channels: u16) -> u64 {
    len / (u64::from(channels.max(1)) * BYTES_PER_CHANNEL as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path, channels: usize) -> Vec<Vec<Peak>> {
        let b = std::fs::read(path).unwrap();
        b.chunks_exact(channels * BYTES_PER_CHANNEL)
            .map(|r| {
                r.as_chunks::<BYTES_PER_CHANNEL>()
                    .0
                    .iter()
                    .map(|c| Peak::from_bytes(c))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn blocks_of_10_ms_per_channel() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("peaks.bin");
        let mut w = PeaksWriter::create(&p, 1000, 2).unwrap();
        // Block 0 (10 frames): L ramps -0.5..0.4, R constant 0.5. Written in odd pieces.
        let mut s = Vec::new();
        for i in 0..10 {
            s.extend([-0.5 + i as f32 * 0.1, 0.5]);
        }
        // Block 1 starts: a partial block of 3 frames of silence.
        s.extend([0.0; 6]);
        w.write(&s[..8]).unwrap();
        w.write(&s[8..]).unwrap();
        assert_eq!(w.blocks(), 1);
        assert_eq!(w.finish().unwrap(), 2);
        let r = read(&p, 2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0][0].min, -16384);
        assert_eq!(r[0][0].max, 13107);
        assert_eq!(
            r[0][1],
            Peak {
                min: 16384,
                max: 16384,
                rms: 32768
            }
        );
        assert_eq!(r[1][0], Peak::default());
    }

    #[test]
    fn block_boundaries_are_exact_at_odd_rates() {
        // 22050 Hz: blocks alternate 220 / 221 frames; 100 blocks = 1 s exactly.
        assert_eq!(block_start(1, 22_050), 220);
        assert_eq!(block_start(2, 22_050), 441);
        assert_eq!(block_start(100, 22_050), 22_050);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("peaks.bin");
        let mut w = PeaksWriter::create(&p, 22_050, 1).unwrap();
        w.write(&vec![0.25; 22_050]).unwrap();
        assert_eq!(w.blocks(), 100);
        assert_eq!(w.finish().unwrap(), 100);
        assert_eq!(blocks_in(std::fs::metadata(&p).unwrap().len(), 1), 100);
    }
}
