//! Output to a selected cpal device, re-opened after stream errors or device changes.
//!
//! Devices are identified by their cpal `DeviceId` string (`"<host>:<id>"`). A requested
//! value that is not an id of the current host is treated as a device name (old configs).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{DeviceId, FromSample, SampleFormat, SizedSample, StreamConfig, SupportedStreamConfig};

use super::{ActiveOutput, DeviceInfo, Output, Sink};
use crate::{Error, Result, StreamSpec};

/// How often a healthy stream checks whether a better device is available.
const POLL: Duration = Duration::from_secs(1);
/// Minimum time between re-open attempts after a failure.
const RETRY: Duration = Duration::from_secs(1);
/// While on the fallback, how often to try a requested device that could not be opened
/// (probing a busy ALSA device prints to stderr, so not every second).
const REQUESTED_RETRY: Duration = Duration::from_secs(5);

/// Plays through the requested device, or the host's default device.
pub struct CpalOutput {
    requested: Option<String>,
    device: cpal::Device,
    info: DeviceInfo,
    /// `device` is the requested one (not the default fallback).
    is_requested: bool,
    config: SupportedStreamConfig,
    stream: Option<cpal::Stream>,
    sink: Option<Arc<Mutex<Sink>>>,
    /// Set by the current stream's error callback; replaced for every new stream.
    failed: Arc<AtomicBool>,
    playing: bool,
    /// Format last reported to the engine (`spec()` at start, then `maintain` results).
    engine_spec: StreamSpec,
    last_poll: Instant,
    last_attempt: Option<Instant>,
    requested_failed_at: Option<Instant>,
}

impl CpalOutput {
    /// Opens the requested device, else the system default.
    pub fn open(requested: Option<String>) -> Result<Self> {
        let host = playback_host();
        let mut last_err = Error::Output("no output device".into());
        for (device, is_requested) in candidates(&host, requested.as_deref()) {
            match device.default_output_config() {
                Ok(config) => {
                    let info = info(&device);
                    let spec = StreamSpec::new(config.sample_rate(), config.channels());
                    return Ok(Self {
                        requested,
                        device,
                        info,
                        is_requested,
                        config,
                        stream: None,
                        sink: None,
                        failed: Arc::new(AtomicBool::new(false)),
                        playing: false,
                        engine_spec: spec,
                        last_poll: Instant::now(),
                        last_attempt: None,
                        requested_failed_at: None,
                    });
                }
                Err(e) => {
                    tracing::warn!("audio device {} unavailable: {e}", info(&device).id);
                    last_err = Error::Output(e.to_string());
                }
            }
        }
        Err(last_err)
    }

    fn build(&mut self) -> Result<()> {
        let sink = self
            .sink
            .clone()
            .ok_or_else(|| Error::Output("output not started".into()))?;
        let config: StreamConfig = self.config.config();
        // A fresh flag: a late error from a dropped stream must not hit the new one.
        self.failed = Arc::new(AtomicBool::new(false));
        let failed = self.failed.clone();
        let device = &self.device;
        let stream = match self.config.sample_format() {
            SampleFormat::F32 => build::<f32>(device, &config, sink, failed),
            SampleFormat::F64 => build::<f64>(device, &config, sink, failed),
            SampleFormat::I16 => build::<i16>(device, &config, sink, failed),
            SampleFormat::I32 => build::<i32>(device, &config, sink, failed),
            SampleFormat::U16 => build::<u16>(device, &config, sink, failed),
            SampleFormat::U8 => build::<u8>(device, &config, sink, failed),
            SampleFormat::I8 => build::<i8>(device, &config, sink, failed),
            other => Err(Error::Output(format!("unsupported sample format {other}"))),
        }?;
        if self.playing {
            stream.play().map_err(|e| Error::Output(e.to_string()))?;
        } else {
            // Some backends start on build; ignore hosts that cannot pause.
            let _ = stream.pause();
        }
        self.stream = Some(stream);
        Ok(())
    }

    fn healthy(&self) -> bool {
        self.stream.is_some() && !self.failed.load(Ordering::Acquire)
    }

    /// Moves to the best available device (requested, then default) unless already there.
    /// Returns the new format when it differs from what the engine uses.
    fn reopen(&mut self) -> Option<StreamSpec> {
        let host = playback_host();
        let skip_requested = !self.is_requested
            && self.healthy()
            && self
                .requested_failed_at
                .is_some_and(|t| t.elapsed() < REQUESTED_RETRY);
        for (device, is_requested) in candidates(&host, self.requested.as_deref()) {
            if is_requested && skip_requested {
                continue;
            }
            let info = info(&device);
            if info.id == self.info.id && self.healthy() {
                // Already there; don't probe a device we hold (ALSA would say busy).
                self.is_requested = is_requested;
                return None;
            }
            let prefer = Some(self.engine_spec.sample_rate);
            let config = match config_for(&device, prefer) {
                Ok(c) => c,
                Err(e) => {
                    tracing::debug!("audio device {} unavailable: {e}", info.id);
                    if is_requested {
                        self.requested_failed_at = Some(Instant::now());
                    }
                    continue;
                }
            };
            // Release the old stream first: re-opening the same hw device needs it.
            self.stream = None;
            self.device = device;
            self.info = info;
            self.is_requested = is_requested;
            self.config = config;
            if self.spec() != self.engine_spec {
                // Samples queued in the old format must not reach the new stream. The
                // engine re-seeks after `reconfigure`, which refills the ring.
                if let Some(sink) = &self.sink {
                    sink.lock().unwrap_or_else(|e| e.into_inner()).discard();
                }
            }
            match self.build() {
                Ok(()) => {
                    tracing::info!("audio device opened: {} {:?}", self.info.id, self.spec());
                    if is_requested {
                        self.requested_failed_at = None;
                    }
                    let spec = self.spec();
                    if spec == self.engine_spec {
                        return None;
                    }
                    self.engine_spec = spec;
                    return Some(spec);
                }
                Err(e) => {
                    tracing::warn!("opening audio device {} failed: {e}", self.info.id);
                    self.stream = None;
                    if is_requested {
                        self.requested_failed_at = Some(Instant::now());
                    }
                }
            }
        }
        if self.stream.is_none() {
            tracing::warn!("no audio device could be opened");
        }
        None
    }
}

impl Output for CpalOutput {
    fn spec(&self) -> StreamSpec {
        StreamSpec::new(self.config.sample_rate(), self.config.channels())
    }

    fn start(&mut self, sink: Sink) -> Result<()> {
        self.sink = Some(Arc::new(Mutex::new(sink)));
        self.engine_spec = self.spec();
        self.build()
    }

    fn play(&mut self) -> Result<()> {
        self.playing = true;
        let Some(s) = &self.stream else {
            return Ok(()); // maintain() will rebuild it
        };
        s.play().map_err(|e| {
            // E.g. the device vanished while paused, so no error callback ran: re-open.
            self.failed.store(true, Ordering::Release);
            Error::Output(e.to_string())
        })
    }

    fn pause(&mut self) -> Result<()> {
        self.playing = false;
        if let Some(s) = &self.stream {
            // Hosts that cannot pause keep running; the sink outputs silence then.
            let _ = s.pause();
        }
        Ok(())
    }

    fn maintain(&mut self) -> Option<StreamSpec> {
        if self.healthy() {
            if self.last_poll.elapsed() < POLL {
                return None;
            }
        } else if self.last_attempt.is_some_and(|t| t.elapsed() < RETRY) {
            return None;
        }
        self.last_poll = Instant::now();
        if !self.healthy() {
            self.last_attempt = Some(Instant::now());
        }
        self.reopen()
    }

    fn set_requested(&mut self, requested: Option<String>) -> Option<StreamSpec> {
        self.requested = requested;
        self.requested_failed_at = None;
        self.last_poll = Instant::now();
        self.last_attempt = Some(Instant::now());
        self.reopen()
    }

    fn active(&self) -> ActiveOutput {
        match (&self.stream, self.is_requested) {
            (None, _) => ActiveOutput::None,
            (Some(_), true) => ActiveOutput::Device(self.info.clone()),
            (Some(_), false) => ActiveOutput::Default(self.info.clone()),
        }
    }
}

fn info(device: &cpal::Device) -> DeviceInfo {
    DeviceInfo {
        id: device
            .id()
            .map_or_else(|_| device.to_string(), |id| id.to_string()),
        name: device.to_string(),
    }
}

/// The host playback uses. On Linux this stays ALSA: the `pulseaudio` feature (enabled for
/// recording) would otherwise make it cpal's default host and change saved device ids.
pub(crate) fn playback_host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(host) = cpal::host_from_id(cpal::HostId::Alsa) {
        return host;
    }
    cpal::default_host()
}

/// Devices to try, best first: the requested one(s) (`true`), then the host default.
fn candidates(host: &cpal::Host, requested: Option<&str>) -> Vec<(cpal::Device, bool)> {
    let mut out: Vec<(cpal::Device, bool)> = Vec::new();
    if let Some(req) = requested {
        match req.parse::<DeviceId>() {
            Ok(id) if id.host() == host.id() => {
                if let Some(d) = host.device_by_id(&id) {
                    out.push((d, true));
                }
            }
            // Not an id of this host: an old config naming the device.
            _ => {
                if let Ok(devices) = host.output_devices() {
                    out.extend(devices.filter(|d| d.to_string() == req).map(|d| (d, true)));
                }
            }
        }
    }
    if let Some(d) = host.default_output_device() {
        out.push((d, false));
    }
    out
}

/// Lists output devices that can be opened now, de-duplicated by name. Ids in `keep` are
/// always listed (a device yamp holds may report busy when probed).
pub fn devices(keep: &[&str]) -> Result<Vec<DeviceInfo>> {
    let host = playback_host();
    let all: Vec<_> = host
        .output_devices()
        .map_err(|e| Error::Output(e.to_string()))?
        .collect();
    let mut out: Vec<DeviceInfo> = Vec::new();
    for device in &all {
        let info = info(device);
        if keep.contains(&info.id.as_str()) && !out.iter().any(|d| d.id == info.id) {
            out.push(info);
        }
    }
    for device in &all {
        let info = info(device);
        if out.iter().any(|d| d.id == info.id || d.name == info.name) {
            continue;
        }
        if device.default_output_config().is_ok() {
            out.push(info);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

/// The device's default config, at `prefer_rate` when it supports that.
fn config_for(device: &cpal::Device, prefer_rate: Option<u32>) -> Result<SupportedStreamConfig> {
    let default = device
        .default_output_config()
        .map_err(|e| Error::Output(e.to_string()))?;
    let Some(rate) = prefer_rate.filter(|r| *r != default.sample_rate()) else {
        return Ok(default);
    };
    let same_rate = device
        .supported_output_configs()
        .ok()
        .and_then(|mut configs| {
            configs
                .find(|c| {
                    c.channels() == default.channels()
                        && c.sample_format() == default.sample_format()
                        && (c.min_sample_rate()..=c.max_sample_rate()).contains(&rate)
                })
                .and_then(|c| c.try_with_sample_rate(rate))
        });
    Ok(same_rate.unwrap_or(default))
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    sink: Arc<Mutex<Sink>>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    // Sized up front so the real-time callback does not allocate for usual period sizes.
    let mut scratch: Vec<f32> = Vec::with_capacity(16_384 * channels);
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                // Uncontended except while a re-opened stream replaces this one.
                let Ok(mut sink) = sink.try_lock() else {
                    data.fill(T::EQUILIBRIUM);
                    return;
                };
                if scratch.len() < data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                let buf = &mut scratch[..data.len()];
                sink.fill(buf, channels);
                for (d, s) in data.iter_mut().zip(buf.iter()) {
                    *d = T::from_sample(*s);
                }
            },
            move |err: cpal::Error| match err.kind() {
                // Recoverable or informational: the stream keeps running.
                cpal::ErrorKind::Xrun
                | cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::RealtimeDenied => tracing::debug!("audio stream: {err}"),
                _ => {
                    tracing::warn!("audio stream error: {err}");
                    failed.store(true, Ordering::Release);
                }
            },
            None,
        )
        .map_err(|e| Error::Output(e.to_string()))
}
