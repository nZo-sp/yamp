//! Audio capture for the recorder (spec 047): system loopback or an input device.
//!
//! Sources are identified by their cpal `DeviceId` string (`"<host>:<id>"`).
//! - Linux: the PulseAudio host (works on PipeWire). Monitor sources (`*.monitor`) are
//!   loopback, the other sources are inputs. Without a PulseAudio server, ALSA inputs.
//! - Windows (WASAPI): output devices opened as input streams are loopback; capture
//!   devices are inputs.
//!
//! [`Capture::start`] runs a thread that owns the cpal stream. The cpal callback pushes
//! samples into a lock-free ring; the thread drains it, keeps at most two channels, fills
//! stalls with silence from the wall clock (WASAPI loopback sends nothing while nothing
//! plays) and hands blocks to the caller's callback.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceId, FromSample, SampleFormat, SizedSample, StreamConfig};
use rtrb::{Consumer, RingBuffer};

use crate::{Error, Result};

/// Ring capacity between the cpal callback and the capture thread.
const RING_SECONDS: usize = 2;
/// How often the capture thread drains the ring.
const TICK: Duration = Duration::from_millis(10);
/// No data for this long counts as a stall, filled with silence. Longer than the
/// largest callback period seen (PulseAudio monitors: ~170 ms).
const STALL: Duration = Duration::from_millis(400);

/// What a source records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// What the computer plays (monitor / WASAPI loopback).
    Loopback,
    /// A capture device (line-in, mic).
    Input,
}

/// A recordable source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureSource {
    /// cpal `DeviceId` string.
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
}

/// The format of the delivered samples (interleaved f32, 1 or 2 channels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Delivered on the capture thread.
#[derive(Debug)]
pub enum CaptureEvent<'a> {
    /// Interleaved samples in the capture format (silence fill included).
    Data(&'a [f32]),
    /// A stream error; the capture keeps running (stalls are filled with silence).
    Error(String),
}

/// Lists the recordable sources, loopback first, each group sorted by name.
pub fn list_sources() -> Result<Vec<CaptureSource>> {
    let mut out = Vec::new();
    for host in capture_hosts() {
        for device in host.devices().map_err(|e| Error::Capture(e.to_string()))? {
            if let Some(source) = classify(&device) {
                out.push(source);
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out.sort_by(|a, b| {
        (a.kind != SourceKind::Loopback, &a.name).cmp(&(b.kind != SourceKind::Loopback, &b.name))
    });
    Ok(out)
}

/// The default source: the loopback of the current default output, else the default input.
pub fn default_source() -> Option<String> {
    let host = capture_hosts().into_iter().next()?;
    if let Some(out) = host.default_output_device() {
        let id = out.id().ok()?.to_string();
        if cfg!(windows) {
            return Some(id);
        }
        let monitor = format!("{id}.monitor");
        if find_device(&monitor).is_some() {
            return Some(monitor);
        }
    }
    host.default_input_device()
        .and_then(|d| d.id().ok())
        .map(|id| id.to_string())
}

/// A running capture. Dropping it stops the stream and joins the thread.
pub struct Capture {
    format: CaptureFormat,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Opens `source` (a [`CaptureSource::id`]) and starts delivering events to `on_event`
    /// on the capture thread. Fails if the source does not exist or can't be opened.
    pub fn start(
        source: &str,
        on_event: impl FnMut(CaptureEvent<'_>) + Send + 'static,
    ) -> Result<Self> {
        let source = source.to_owned();
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop2, dropped2) = (stop.clone(), dropped.clone());
        let thread = std::thread::Builder::new()
            .name("yamp-capture".into())
            .spawn(move || run(&source, stop2, dropped2, ready_tx, on_event))
            .map_err(|e| Error::Capture(e.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(format)) => Ok(Self {
                format,
                stop,
                dropped,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(Error::Capture("capture thread exited".into()))
            }
        }
    }

    pub fn format(&self) -> CaptureFormat {
        self.format
    }

    /// Frames lost because the capture thread fell behind (ring overruns).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Hosts to look for sources in, best first.
fn capture_hosts() -> Vec<cpal::Host> {
    let mut hosts = Vec::new();
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::PulseAudio) {
        hosts.push(h);
    }
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::Alsa) {
        hosts.push(h);
    }
    #[cfg(not(target_os = "linux"))]
    hosts.push(cpal::default_host());
    hosts
}

fn classify(device: &cpal::Device) -> Option<CaptureSource> {
    let id = device.id().ok()?.to_string();
    let name = device.to_string();
    let kind = if device.default_input_config().is_ok() {
        if id.ends_with(".monitor") {
            SourceKind::Loopback
        } else {
            SourceKind::Input
        }
    } else if cfg!(windows) && device.default_output_config().is_ok() {
        SourceKind::Loopback
    } else {
        return None;
    };
    Some(CaptureSource { id, name, kind })
}

fn find_device(id: &str) -> Option<cpal::Device> {
    let id: DeviceId = id.parse().ok()?;
    let host = cpal::host_from_id(id.host()).ok()?;
    host.device_by_id(&id)
}

/// The capture thread: opens the stream, then drains the ring until stopped.
fn run(
    source: &str,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    ready: mpsc::SyncSender<Result<CaptureFormat>>,
    mut on_event: impl FnMut(CaptureEvent<'_>),
) {
    let (errors_tx, errors_rx) = mpsc::channel::<String>();
    let opened = open(source, dropped, errors_tx);
    let (stream, mut consumer, in_channels, format) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(format));

    let in_ch = usize::from(in_channels);
    let out_ch = usize::from(format.channels);
    let mut fill = SilenceFill::new(format.sample_rate, Instant::now());
    let mut buf: Vec<f32> = Vec::with_capacity(format.sample_rate as usize * out_ch);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(TICK);
        for e in errors_rx.try_iter() {
            on_event(CaptureEvent::Error(e));
        }
        buf.clear();
        let frames = consumer.slots() / in_ch;
        if frames > 0 {
            let chunk = consumer
                .read_chunk(frames * in_ch)
                .expect("slots checked above");
            let (a, b) = chunk.as_slices();
            for (i, s) in a.iter().chain(b).enumerate() {
                if i % in_ch < out_ch {
                    buf.push(*s);
                }
            }
            chunk.commit_all();
        }
        let now = Instant::now();
        let silence = fill.update(now, frames as u64);
        buf.resize(buf.len() + silence as usize * out_ch, 0.0);
        if !buf.is_empty() {
            on_event(CaptureEvent::Data(&buf));
        }
    }
    drop(stream);
}

type Opened = (cpal::Stream, Consumer<f32>, u16, CaptureFormat);

fn open(source: &str, dropped: Arc<AtomicU64>, errors: mpsc::Sender<String>) -> Result<Opened> {
    let device =
        find_device(source).ok_or_else(|| Error::Capture(format!("no such source: {source}")))?;
    let supported = device
        .default_input_config()
        .or_else(|_| device.default_output_config())
        .map_err(|e| Error::Capture(e.to_string()))?;
    let config: StreamConfig = supported.config();
    let in_channels = config.channels.max(1);
    let format = CaptureFormat {
        sample_rate: config.sample_rate,
        channels: in_channels.min(2),
    };
    let cap = config.sample_rate as usize * usize::from(in_channels) * RING_SECONDS;
    let d = &device;
    let c = &config;
    // Ask for f32 first (PulseAudio converts); else the device's native format.
    let built = build::<f32>(d, c, cap, dropped.clone(), errors.clone()).or_else(|e| {
        let (dropped, errors) = (dropped.clone(), errors.clone());
        match supported.sample_format() {
            SampleFormat::I16 => build::<i16>(d, c, cap, dropped, errors),
            SampleFormat::I32 => build::<i32>(d, c, cap, dropped, errors),
            SampleFormat::U16 => build::<u16>(d, c, cap, dropped, errors),
            SampleFormat::U8 => build::<u8>(d, c, cap, dropped, errors),
            SampleFormat::F64 => build::<f64>(d, c, cap, dropped, errors),
            _ => Err(e),
        }
    });
    let (stream, consumer) = built.map_err(Error::Capture)?;
    stream.play().map_err(|e| Error::Capture(e.to_string()))?;
    Ok((stream, consumer, in_channels, format))
}

/// Builds an input stream converting `T` samples to f32 into a new ring of `cap` samples.
fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    cap: usize,
    dropped: Arc<AtomicU64>,
    errors: mpsc::Sender<String>,
) -> std::result::Result<(cpal::Stream, Consumer<f32>), String>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let (mut producer, consumer) = RingBuffer::<f32>::new(cap);
    let channels = u64::from(config.channels.max(1));
    let data = move |data: &[T], _: &cpal::InputCallbackInfo| {
        let n = producer.slots().min(data.len());
        if let Ok(chunk) = producer.write_chunk_uninit(n) {
            chunk.fill_from_iter(data[..n].iter().map(|d| d.to_sample::<f32>()));
        }
        if n < data.len() {
            dropped.fetch_add((data.len() - n) as u64 / channels, Ordering::Relaxed);
        }
    };
    let err = move |e: cpal::Error| match e.kind() {
        cpal::ErrorKind::Xrun
        | cpal::ErrorKind::DeviceChanged
        | cpal::ErrorKind::RealtimeDenied => {
            tracing::debug!("capture stream: {e}");
        }
        _ => {
            let _ = errors.send(e.to_string());
        }
    };
    device
        .build_input_stream::<T, _, _>(*config, data, err, None)
        .map(|s| (s, consumer))
        .map_err(|e| e.to_string())
}

/// Wall-clock silence fill (spec 047 D5). Counts delivered frames; when no data has
/// arrived for [`STALL`] and the delivered total is behind the wall clock, it returns the
/// frames of silence that bring the timeline back to real time. While data flows it never
/// fills, so device/wall clock drift doesn't insert glitches.
#[derive(Debug)]
pub(crate) struct SilenceFill {
    rate: u64,
    start: Instant,
    last_data: Instant,
    /// Frames delivered so far (data + silence).
    total: u64,
}

impl SilenceFill {
    pub(crate) fn new(rate: u32, now: Instant) -> Self {
        Self {
            rate: u64::from(rate),
            start: now,
            last_data: now,
            total: 0,
        }
    }

    /// Records `frames` of data received at `now`; returns the frames of silence to append.
    pub(crate) fn update(&mut self, now: Instant, frames: u64) -> u64 {
        self.total += frames;
        if frames > 0 {
            self.last_data = now;
            return 0;
        }
        if now.duration_since(self.last_data) < STALL {
            return 0;
        }
        let expected = (now.duration_since(self.start).as_nanos() * u128::from(self.rate)
            / 1_000_000_000) as u64;
        let fill = expected.saturating_sub(self.total);
        self.total += fill;
        fill
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn no_fill_while_data_flows() {
        let t0 = Instant::now();
        let mut f = SilenceFill::new(1000, t0);
        // 170 ms bursts arriving on time, and slightly late (drift).
        for i in 1..=50u32 {
            assert_eq!(f.update(t0 + MS * (i * 171), 170), 0);
        }
    }

    #[test]
    fn short_gaps_are_not_filled() {
        let t0 = Instant::now();
        let mut f = SilenceFill::new(1000, t0);
        assert_eq!(f.update(t0 + MS * 100, 100), 0);
        assert_eq!(f.update(t0 + MS * 450, 0), 0);
    }

    #[test]
    fn stall_is_filled_to_wall_clock() {
        let t0 = Instant::now();
        let mut f = SilenceFill::new(1000, t0);
        assert_eq!(f.update(t0 + MS * 100, 100), 0);
        assert_eq!(f.update(t0 + MS * 500, 0), 400);
        // Keeps up while the stall lasts.
        assert_eq!(f.update(t0 + MS * 510, 0), 10);
        assert_eq!(f.update(t0 + MS * 1000, 0), 490);
        // Data resumes: counted, no fill.
        assert_eq!(f.update(t0 + MS * 1010, 10), 0);
        assert_eq!(f.total, 1010);
    }

    #[test]
    fn nothing_at_all_from_the_start() {
        let t0 = Instant::now();
        let mut f = SilenceFill::new(48_000, t0);
        assert_eq!(f.update(t0 + MS * 300, 0), 0);
        assert_eq!(f.update(t0 + MS * 400, 0), 19_200);
    }
}
