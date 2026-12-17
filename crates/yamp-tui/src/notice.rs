//! The toast (spec 011 T1): a message with a level and an expiry time.

use std::time::Duration;

use tokio::time::Instant;

/// How long an info toast stays.
pub const INFO_TTL: Duration = Duration::from_secs(3);
/// How long an error toast stays.
pub const ERROR_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub level: Level,
    /// When it disappears.
    pub until: Instant,
}

impl Notice {
    pub fn new(level: Level, text: String, now: Instant) -> Self {
        let ttl = match level {
            Level::Info => INFO_TTL,
            Level::Error => ERROR_TTL,
        };
        Self {
            text,
            level,
            until: now + ttl,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        now >= self.until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_lasts_3s_errors_5s() {
        let now = Instant::now();
        let e = Notice::new(Level::Error, "boom".into(), now);
        assert!(!e.expired(now + ERROR_TTL - Duration::from_millis(1)));
        assert!(e.expired(now + ERROR_TTL));
        let i = Notice::new(Level::Info, "hi".into(), now);
        assert!(!i.expired(now + INFO_TTL - Duration::from_millis(1)));
        assert!(i.expired(now + INFO_TTL));
    }
}
