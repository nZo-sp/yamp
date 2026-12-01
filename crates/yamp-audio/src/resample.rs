//! Format conversion: channel remap + rubato resampling to the output format.

use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};

use crate::{Error, Result, StreamSpec};

/// Frames per resampler call.
const CHUNK_FRAMES: usize = 1024;

/// Converts interleaved f32 from a source format to the output format.
pub struct Converter {
    input: StreamSpec,
    output: StreamSpec,
    resampler: Option<Fft<f32>>,
    /// Channel-remapped input waiting for a full resampler chunk.
    staged: Vec<f32>,
    scratch: Vec<f32>,
    /// Output frames still to drop (resampler delay) after a reset.
    skip_out: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Converter {
    pub fn new(input: StreamSpec, output: StreamSpec) -> Result<Self> {
        if input.channels == 0 || output.channels == 0 || input.sample_rate == 0 {
            return Err(Error::Unsupported(format!(
                "bad stream format {input:?} -> {output:?}"
            )));
        }
        let resampler = if input.sample_rate == output.sample_rate {
            None
        } else {
            let r = Fft::<f32>::new(
                input.sample_rate as usize,
                output.sample_rate as usize,
                CHUNK_FRAMES,
                usize::from(output.channels),
                FixedSync::Input,
            )
            .map_err(|e| Error::Unsupported(format!("resampler: {e}")))?;
            Some(r)
        };
        let mut this = Self {
            input,
            output,
            resampler,
            staged: Vec::new(),
            scratch: Vec::new(),
            skip_out: 0,
            frames_in: 0,
            frames_out: 0,
        };
        this.reset();
        Ok(this)
    }

    pub fn input(&self) -> StreamSpec {
        self.input
    }

    pub fn output(&self) -> StreamSpec {
        self.output
    }

    /// Converts `input` and appends the result to `out`. Resampled output lags behind by up
    /// to one chunk; `flush` releases the tail at end of stream.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let staged_from = self.staged.len();
        remap_channels(
            input,
            self.input.channels,
            self.output.channels,
            &mut self.staged,
        );
        let ch = usize::from(self.output.channels);
        self.frames_in += ((self.staged.len() - staged_from) / ch) as u64;
        if self.resampler.is_none() {
            out.append(&mut self.staged);
            return;
        }
        let mut consumed = 0;
        loop {
            let need = self.resampler.as_ref().map_or(0, |r| r.input_frames_next());
            if (self.staged.len() - consumed) / ch < need {
                break;
            }
            self.run_chunk(consumed, None, out);
            consumed += need * ch;
        }
        self.staged.drain(..consumed);
    }

    /// Pushes out everything still buffered (end of stream).
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        let Some(r) = self.resampler.as_ref() else {
            return;
        };
        let ratio = r.resample_ratio();
        let expected = (self.frames_in as f64 * ratio).round() as u64;
        let ch = usize::from(self.output.channels);
        let start = out.len();
        let partial = self.staged.len() / ch;
        if partial > 0 {
            let need = r.input_frames_next();
            self.staged.resize(need * ch, 0.0);
            self.run_chunk(0, Some(partial), out);
        }
        self.staged.clear();
        // Feed silence until the delayed tail has come out.
        let mut guard = 0;
        while self.frames_out < expected && guard < 16 {
            let need = self.resampler.as_ref().map_or(0, |r| r.input_frames_next());
            self.staged.resize(need * ch, 0.0);
            self.run_chunk(0, Some(0), out);
            self.staged.clear();
            guard += 1;
        }
        if self.frames_out > expected {
            let extra = (self.frames_out - expected) as usize * ch;
            let keep = out.len().saturating_sub(extra).max(start);
            out.truncate(keep);
            self.frames_out = expected;
        }
    }

    /// Drops buffered audio and filter state (seek / new track).
    pub fn reset(&mut self) {
        self.staged.clear();
        self.frames_in = 0;
        self.frames_out = 0;
        self.skip_out = 0;
        if let Some(r) = self.resampler.as_mut() {
            r.reset();
            self.skip_out = r.output_delay();
            let max = r.output_frames_max() * usize::from(self.output.channels);
            self.scratch.resize(max, 0.0);
        }
    }

    /// Runs one resampler call on `staged[offset..]` and appends the output to `out`.
    fn run_chunk(&mut self, offset: usize, partial: Option<usize>, out: &mut Vec<f32>) {
        let Some(r) = self.resampler.as_mut() else {
            return;
        };
        let ch = usize::from(self.output.channels);
        let need = r.input_frames_next();
        let max_out = r.output_frames_max();
        let input = &self.staged[offset..offset + need * ch];
        let (Ok(inp), Ok(mut outp)) = (
            InterleavedSlice::new(input, ch, need),
            InterleavedSlice::new_mut(&mut self.scratch[..max_out * ch], ch, max_out),
        ) else {
            return;
        };
        let indexing = Indexing {
            input_offset: 0,
            output_offset: 0,
            partial_len: partial,
            active_channels_mask: None,
        };
        let produced = match r.process_into_buffer(&inp, &mut outp, Some(&indexing)) {
            Ok((_, produced)) => produced,
            Err(e) => {
                tracing::warn!("resampler error: {e}");
                return;
            }
        };
        let skip = self.skip_out.min(produced);
        self.skip_out -= skip;
        out.extend_from_slice(&self.scratch[skip * ch..produced * ch]);
        self.frames_out += (produced - skip) as u64;
    }
}

/// Appends `input` remapped from `from` to `to` channels. A mono target gets the average;
/// mono and stereo sources go to the front left/right (other speakers silent); surround to
/// stereo is a proper downmix; other cases keep the leading channels and pad with silence.
fn remap_channels(input: &[f32], from: u16, to: u16, out: &mut Vec<f32>) {
    let (from, to) = (usize::from(from), usize::from(to));
    if from == to {
        out.extend_from_slice(input);
        return;
    }
    out.reserve(input.len() / from * to);
    for frame in input.chunks_exact(from) {
        if to == 1 {
            out.push(frame.iter().sum::<f32>() / from as f32);
        } else if from == 1 {
            // Mono: front left and right, other speakers silent.
            out.extend((0..to).map(|c| if c < 2 { frame[0] } else { 0.0 }));
        } else if to == 2 {
            out.extend_from_slice(&downmix_stereo(frame));
        } else {
            // Up-mix or surround → other surround: keep the shared leading channels.
            out.extend((0..to).map(|c| frame.get(c).copied().unwrap_or(0.0)));
        }
    }
}

/// Surround (WAV/SMPTE order: FL FR FC LFE BL BR SL SR ...) to stereo: centre and
/// surrounds at -3 dB, LFE dropped, normalized so a full-scale input cannot clip.
fn downmix_stereo(frame: &[f32]) -> [f32; 2] {
    const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let (mut l, mut r, mut wl, mut wr) = (0.0, 0.0, 0.0, 0.0);
    for (c, &s) in frame.iter().enumerate() {
        let (gl, gr) = match c {
            0 => (1.0, 0.0),
            1 => (0.0, 1.0),
            2 => (K, K),
            3 => (0.0, 0.0),
            c if c % 2 == 0 => (K, 0.0),
            _ => (0.0, K),
        };
        l += s * gl;
        r += s * gr;
        wl += gl;
        wr += gr;
    }
    [l / wl, r / wr]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaps_channels() {
        let mut out = Vec::new();
        remap_channels(&[0.1, 0.2], 1, 2, &mut out);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2]);
        out.clear();
        remap_channels(&[0.2, 0.4, 1.0, 0.0], 2, 1, &mut out);
        assert_eq!(out, [0.3, 0.5]);
        out.clear();
        // 5.1 → stereo: the centre reaches both sides, LFE is dropped.
        remap_channels(&[0.0, 0.0, 1.0, 1.0, 0.0, 0.0], 6, 2, &mut out);
        let k = std::f32::consts::FRAC_1_SQRT_2 / (1.0 + 2.0 * std::f32::consts::FRAC_1_SQRT_2);
        assert!(
            (out[0] - k).abs() < 1e-6 && (out[1] - k).abs() < 1e-6,
            "{out:?}"
        );
        out.clear();
        remap_channels(&[1.0; 6], 6, 2, &mut out);
        assert!(out.iter().all(|s| (s - 1.0).abs() < 1e-6), "{out:?}");
        out.clear();
        // Stereo → 5.1: front left/right only.
        remap_channels(&[0.1, 0.2], 2, 6, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.0, 0.0, 0.0, 0.0]);
        out.clear();
        remap_channels(&[0.3], 1, 4, &mut out);
        assert_eq!(out, [0.3, 0.3, 0.0, 0.0]);
    }

    #[test]
    fn same_rate_passes_through() {
        let mut c = Converter::new(StreamSpec::new(48_000, 2), StreamSpec::new(48_000, 2)).unwrap();
        let mut out = Vec::new();
        c.process(&[0.5; 10], &mut out);
        c.flush(&mut out);
        assert_eq!(out, [0.5; 10]);
    }

    #[test]
    fn resampling_keeps_duration_and_level() {
        let input = StreamSpec::new(44_100, 1);
        let mut c = Converter::new(input, StreamSpec::new(48_000, 2)).unwrap();
        let mut out = Vec::new();
        // 0.5 s of a 440 Hz sine, fed in odd-sized chunks like a decoder would.
        let sine: Vec<f32> = (0..22_050)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5)
            .collect();
        for chunk in sine.chunks(1_152) {
            c.process(chunk, &mut out);
        }
        c.flush(&mut out);
        assert_eq!(out.len(), 24_000 * 2);
        let peak = out[4_000..44_000].iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
    }

    #[test]
    fn reset_restarts_counting() {
        let mut c = Converter::new(StreamSpec::new(32_000, 1), StreamSpec::new(48_000, 1)).unwrap();
        let mut out = Vec::new();
        c.process(&[0.1; 5_000], &mut out);
        c.reset();
        out.clear();
        c.process(&[0.1; 3_200], &mut out);
        c.flush(&mut out);
        assert_eq!(out.len(), 4_800);
    }
}
