//! The node pipeline: the expansion point for effects.

/// Format of an interleaved f32 stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSpec {
    pub sample_rate: u32,
    pub channels: u16,
}

impl StreamSpec {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
        }
    }

    /// Converts a frame count at this rate to milliseconds.
    pub fn frames_to_ms(&self, frames: u64) -> u64 {
        frames * 1000 / u64::from(self.sample_rate.max(1))
    }
}

/// One processing step. Runs on the engine thread, never in the audio callback.
pub trait AudioNode: Send {
    /// Called before the first `process` and whenever the output format changes.
    fn configure(&mut self, spec: StreamSpec);
    /// Processes interleaved samples in place. `buf` always holds whole frames.
    fn process(&mut self, buf: &mut [f32]);
    /// Drops internal state (on seek / track change).
    fn reset(&mut self) {}
}

/// An ordered list of nodes run after the resampler.
#[derive(Default)]
pub struct Pipeline {
    nodes: Vec<Box<dyn AudioNode>>,
    spec: Option<StreamSpec>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a node, configuring it at once if the format is already known.
    pub fn push(&mut self, mut node: Box<dyn AudioNode>) {
        if let Some(spec) = self.spec {
            node.configure(spec);
        }
        self.nodes.push(node);
    }

    pub fn configure(&mut self, spec: StreamSpec) {
        self.spec = Some(spec);
        for node in &mut self.nodes {
            node.configure(spec);
        }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for node in &mut self.nodes {
            node.process(buf);
        }
    }

    pub fn reset(&mut self) {
        for node in &mut self.nodes {
            node.reset();
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Gain(f32, Arc<Mutex<Vec<&'static str>>>);
    impl AudioNode for Gain {
        fn configure(&mut self, _: StreamSpec) {
            self.1.lock().unwrap().push("configure");
        }
        fn process(&mut self, buf: &mut [f32]) {
            buf.iter_mut().for_each(|s| *s *= self.0);
        }
        fn reset(&mut self) {
            self.1.lock().unwrap().push("reset");
        }
    }

    #[test]
    fn nodes_run_in_order_and_get_configured() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut p = Pipeline::new();
        p.push(Box::new(Gain(2.0, log.clone())));
        p.configure(StreamSpec::new(48_000, 2));
        p.push(Box::new(Gain(0.25, log.clone()))); // configured on push
        let mut buf = [1.0, -1.0];
        p.process(&mut buf);
        assert_eq!(buf, [0.5, -0.5]);
        p.reset();
        assert_eq!(
            *log.lock().unwrap(),
            ["configure", "configure", "reset", "reset"]
        );
    }
}
