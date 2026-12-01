//! The status bar's message: a level and, for errors, an expiry time.

use std::time::Duration;

use tokio::time::Instant;

/// How long an error stays in the status bar.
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
    /// When it disappears; `None` (info) = when replaced.
    pub until: Option<Instant>,
}

impl Notice {
    pub fn new(level: Level, text: String, now: Instant) -> Self {
        let until = (level == Level::Error).then(|| now + ERROR_TTL);
        Self { text, level, until }
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.until.is_some_and(|u| now >= u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_expire_info_does_not() {
        let now = Instant::now();
        let e = Notice::new(Level::Error, "boom".into(), now);
        assert!(!e.expired(now + ERROR_TTL - Duration::from_millis(1)));
        assert!(e.expired(now + ERROR_TTL));
        let i = Notice::new(Level::Info, "hi".into(), now);
        assert_eq!(i.until, None);
        assert!(!i.expired(now + Duration::from_secs(3600)));
    }
}
