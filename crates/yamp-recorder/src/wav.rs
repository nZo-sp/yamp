//! 24-bit PCM WAV writer whose header is kept valid while recording.
//!
//! The 44-byte header's sizes are rewritten every [`HEADER_INTERVAL`] and on
//! [`WavWriter::finish`], so after a crash the file holds everything up to the last
//! rewrite; [`repair`] fixes the header from the file size.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// How often the header sizes are rewritten while recording.
pub const HEADER_INTERVAL: Duration = Duration::from_secs(5);
/// Size of the header written by [`WavWriter`]; the data follows it.
pub const HEADER_LEN: u64 = 44;
const BYTES_PER_SAMPLE: u16 = 3;
/// Largest data chunk a RIFF header can describe.
pub const MAX_DATA_BYTES: u64 = u32::MAX as u64 - (HEADER_LEN - 8);

/// Writes interleaved f32 samples as 24-bit PCM.
pub struct WavWriter {
    file: BufWriter<File>,
    channels: u16,
    data_bytes: u64,
    last_header: Instant,
    scratch: Vec<u8>,
}

impl WavWriter {
    /// Creates (truncates) `path` and writes a header for an empty data chunk.
    pub fn create(path: &Path, sample_rate: u32, channels: u16) -> std::io::Result<Self> {
        let mut file = BufWriter::new(File::create(path)?);
        file.write_all(&header(sample_rate, channels, 0))?;
        file.flush()?;
        Ok(Self {
            file,
            channels,
            data_bytes: 0,
            last_header: Instant::now(),
            scratch: Vec::new(),
        })
    }

    /// Appends samples (clamped to -1..1); rewrites the header if it is due.
    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        self.scratch.clear();
        for s in samples {
            let v = (s.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            self.scratch.extend_from_slice(&v.to_le_bytes()[..3]);
        }
        self.file.write_all(&self.scratch)?;
        self.data_bytes += self.scratch.len() as u64;
        if self.last_header.elapsed() >= HEADER_INTERVAL {
            self.update_header()?;
        }
        Ok(())
    }

    /// Frames written so far.
    pub fn frames(&self) -> u64 {
        self.data_bytes / u64::from(self.channels * BYTES_PER_SAMPLE)
    }

    /// Bytes of the data chunk written so far.
    pub fn data_bytes(&self) -> u64 {
        self.data_bytes
    }

    /// Flushes the data and writes the current sizes into the header.
    pub fn update_header(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        let f = self.file.get_mut();
        write_sizes(f, self.data_bytes)?;
        f.seek(SeekFrom::End(0))?;
        self.last_header = Instant::now();
        Ok(())
    }

    /// Writes the final header and syncs the file. Returns the frames written.
    pub fn finish(mut self) -> std::io::Result<u64> {
        self.update_header()?;
        self.file.get_ref().sync_all()?;
        Ok(self.frames())
    }
}

/// Fixes the header sizes of a WAV written by [`WavWriter`] from the file length (drops a
/// trailing partial frame). Returns the frames in the file.
pub fn repair(path: &Path, channels: u16) -> std::io::Result<u64> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    let frame = u64::from(channels.max(1) * BYTES_PER_SAMPLE);
    let data = (len.saturating_sub(HEADER_LEN) / frame * frame).min(MAX_DATA_BYTES / frame * frame);
    if len < HEADER_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "wav shorter than its header",
        ));
    }
    f.set_len(HEADER_LEN + data)?;
    write_sizes(&mut f, data)?;
    f.sync_all()?;
    Ok(data / frame)
}

fn write_sizes(f: &mut File, data_bytes: u64) -> std::io::Result<()> {
    let data = data_bytes.min(MAX_DATA_BYTES) as u32;
    f.seek(SeekFrom::Start(4))?;
    f.write_all(&(data + (HEADER_LEN as u32 - 8)).to_le_bytes())?;
    f.seek(SeekFrom::Start(40))?;
    f.write_all(&data.to_le_bytes())?;
    Ok(())
}

fn header(rate: u32, channels: u16, data_bytes: u32) -> [u8; HEADER_LEN as usize] {
    let block_align = channels * BYTES_PER_SAMPLE;
    let mut h = [0u8; HEADER_LEN as usize];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, b"RIFF");
    put(4, &(data_bytes + HEADER_LEN as u32 - 8).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &1u16.to_le_bytes()); // PCM
    put(22, &channels.to_le_bytes());
    put(24, &rate.to_le_bytes());
    put(28, &(rate * u32::from(block_align)).to_le_bytes());
    put(32, &block_align.to_le_bytes());
    put(34, &(BYTES_PER_SAMPLE * 8).to_le_bytes());
    put(36, b"data");
    put(40, &data_bytes.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn writes_24_bit_samples_and_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 48_000, 2).unwrap();
        w.write(&[0.0, 1.0, -1.0, 0.5]).unwrap();
        assert_eq!(w.frames(), 2);
        assert_eq!(w.finish().unwrap(), 2);
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 44 + 12);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32_at(&b, 4), 36 + 12);
        assert_eq!(u32_at(&b, 24), 48_000);
        assert_eq!(u16::from_le_bytes([b[34], b[35]]), 24);
        assert_eq!(u32_at(&b, 40), 12);
        assert_eq!(&b[44..47], &[0, 0, 0]);
        assert_eq!(&b[47..50], &[0xff, 0xff, 0x7f]);
        assert_eq!(&b[50..53], &[0x01, 0x00, 0x80]);
    }

    #[test]
    fn header_is_stale_until_updated_then_repair_fixes_it() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 44_100, 1).unwrap();
        w.write(&[0.1; 100]).unwrap();
        w.update_header().unwrap();
        w.write(&[0.1; 50]).unwrap();
        // Simulate a crash: flush the data but skip the final header.
        w.file.flush().unwrap();
        drop(w);
        // Plus half a frame of garbage at the end.
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(&[1, 2]).unwrap();
        drop(f);
        let b = std::fs::read(&p).unwrap();
        assert_eq!(u32_at(&b, 40), 300);
        assert_eq!(repair(&p, 1).unwrap(), 150);
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 44 + 450);
        assert_eq!(u32_at(&b, 40), 450);
        assert_eq!(u32_at(&b, 4), 36 + 450);
    }

    #[test]
    fn decodes_with_the_playback_decoder() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 44_100, 2).unwrap();
        let samples: Vec<f32> = (0..44_100 * 2)
            .map(|i| (i as f32 * 0.001).sin() * 0.5)
            .collect();
        w.write(&samples).unwrap();
        w.finish().unwrap();
        let mut d = yamp_audio::Decoder::open(&p).unwrap();
        assert_eq!(d.spec().sample_rate, 44_100);
        assert_eq!(d.spec().channels, 2);
        assert_eq!(d.duration_ms(), Some(1000));
        let mut out = Vec::new();
        let mut all = Vec::new();
        while d.next_chunk(&mut out).unwrap() {
            all.extend_from_slice(&out);
        }
        assert_eq!(all.len(), samples.len());
        let err = all
            .iter()
            .zip(&samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(err < 1e-6, "max error {err}");
    }
}
