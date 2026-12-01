//! Output that discards samples in real time (tests, headless use).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Output, Sink};
use crate::{Result, StreamSpec};

/// Simulated device period.
const PERIOD: Duration = Duration::from_millis(10);

/// Consumes the ring at the stream's sample rate on its own thread. Parks while paused.
pub struct NullOutput {
    spec: StreamSpec,
    state: Arc<State>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    running: AtomicBool,
    quit: AtomicBool,
}

impl NullOutput {
    pub fn new(spec: StreamSpec) -> Self {
        Self {
            spec,
            state: Arc::default(),
            thread: None,
        }
    }

    fn wake(&self) {
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }
}

impl Output for NullOutput {
    fn spec(&self) -> StreamSpec {
        self.spec
    }

    fn start(&mut self, mut sink: Sink) -> Result<()> {
        let state = self.state.clone();
        let channels = usize::from(self.spec.channels);
        let frames = (u64::from(self.spec.sample_rate) * PERIOD.as_millis() as u64 / 1000) as usize;
        let mut buf = vec![0.0f32; frames * channels];
        let thread = std::thread::Builder::new()
            .name("yamp-null-output".into())
            .spawn(move || {
                let mut next = Instant::now();
                while !state.quit.load(Ordering::Acquire) {
                    if !state.running.load(Ordering::Acquire) {
                        std::thread::park();
                        next = Instant::now();
                        continue;
                    }
                    sink.fill(&mut buf, channels);
                    next += PERIOD;
                    if let Some(wait) = next.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                }
            })
            .map_err(|e| crate::Error::Output(e.to_string()))?;
        self.thread = Some(thread);
        Ok(())
    }

    fn play(&mut self) -> Result<()> {
        self.state.running.store(true, Ordering::Release);
        self.wake();
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        self.state.running.store(false, Ordering::Release);
        Ok(())
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.state.quit.store(true, Ordering::Release);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
