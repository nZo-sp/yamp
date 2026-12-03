//! Output to a selected cpal device, re-opened after stream errors or device changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig, SupportedStreamConfig};

use super::{Output, Sink};
use crate::{Error, Result, StreamSpec};

/// Minimum time between re-open attempts.
const RETRY: Duration = Duration::from_secs(1);

/// Plays through the default output device of the default host.
pub struct CpalOutput {
    requested: Option<String>,
    device: cpal::Device,
    config: SupportedStreamConfig,
    stream: Option<cpal::Stream>,
    sink: Option<Arc<Mutex<Sink>>>,
    failed: Arc<AtomicBool>,
    playing: bool,
    last_attempt: Option<Instant>,
}

impl CpalOutput {
    /// Opens the requested device, or the system default when no device is requested.
    pub fn open(requested: Option<String>) -> Result<Self> {
        let (device, config) = config_for(requested.as_deref(), None)?;
        Ok(Self {
            requested,
            device,
            config,
            stream: None,
            sink: None,
            failed: Arc::new(AtomicBool::new(false)),
            playing: false,
            last_attempt: None,
        })
    }

    fn build(&mut self) -> Result<()> {
        let sink = self
            .sink
            .clone()
            .ok_or_else(|| Error::Output("output not started".into()))?;
        let config: StreamConfig = self.config.config();
        self.failed.store(false, Ordering::Release);
        let stream = match self.config.sample_format() {
            SampleFormat::F32 => build::<f32>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::F64 => build::<f64>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::I16 => build::<i16>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::I32 => build::<i32>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::U16 => build::<u16>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::U8 => build::<u8>(&self.device, &config, sink, self.failed.clone()),
            SampleFormat::I8 => build::<i8>(&self.device, &config, sink, self.failed.clone()),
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
}

impl Output for CpalOutput {
    fn spec(&self) -> StreamSpec {
        StreamSpec::new(self.config.sample_rate(), self.config.channels())
    }

    fn start(&mut self, sink: Sink) -> Result<()> {
        self.sink = Some(Arc::new(Mutex::new(sink)));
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
        if !self.failed.load(Ordering::Acquire) && self.stream.is_some() {
            let target = self
                .requested
                .as_deref()
                .and_then(|name| {
                    cpal::default_host()
                        .output_devices()
                        .ok()?
                        .find(|d| d.to_string() == name)
                })
                .or_else(|| cpal::default_host().default_output_device());
            if target.is_some_and(|d| d.to_string() == self.device.to_string()) {
                return None;
            }
        }
        if self.last_attempt.is_some_and(|t| t.elapsed() < RETRY) {
            return None;
        }
        self.last_attempt = Some(Instant::now());
        self.stream = None;
        let old = self.spec();
        match config_for(self.requested.as_deref(), Some(old.sample_rate)) {
            Ok((device, config)) => {
                self.device = device;
                self.config = config;
            }
            Err(e) => {
                tracing::warn!("audio device unavailable: {e}");
                return None;
            }
        }
        if self.spec() != old {
            // Samples queued in the old format must not reach the new stream. The engine
            // re-seeks after `reconfigure`, which refills the ring.
            if let Some(sink) = &self.sink {
                sink.lock().unwrap_or_else(|e| e.into_inner()).discard();
            }
        }
        match self.build() {
            Ok(()) => tracing::info!("audio device re-opened: {:?}", self.spec()),
            Err(e) => {
                tracing::warn!("re-opening audio device failed: {e}");
                self.stream = None;
                return None;
            }
        }
        let new = self.spec();
        (new != old).then_some(new)
    }
}

/// Lists output device names, de-duplicated for the picker.
pub fn devices() -> Result<Vec<String>> {
    let host = cpal::default_host();
    let mut names = Vec::new();
    for device in host
        .output_devices()
        .map_err(|e| Error::Output(e.to_string()))?
    {
        let name = device.to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Finds a requested device, or the host default when the request is absent.
fn config_for(
    requested: Option<&str>,
    prefer_rate: Option<u32>,
) -> Result<(cpal::Device, SupportedStreamConfig)> {
    let host = cpal::default_host();
    let device = match requested {
        Some(name) => host
            .output_devices()
            .map_err(|e| Error::Output(e.to_string()))?
            .find(|d| d.to_string() == name)
            .or_else(|| host.default_output_device())
            .ok_or_else(|| Error::Output(format!("output device not found: {name}")))?,
        None => host
            .default_output_device()
            .ok_or_else(|| Error::Output("no output device".into()))?,
    };
    let default = device
        .default_output_config()
        .map_err(|e| Error::Output(e.to_string()))?;
    let Some(rate) = prefer_rate.filter(|r| *r != default.sample_rate()) else {
        return Ok((device, default));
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
    Ok((device, same_rate.unwrap_or(default)))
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
