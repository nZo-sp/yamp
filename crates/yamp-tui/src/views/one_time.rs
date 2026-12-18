//! One-time notices (spec 048 D5): a modal with a title, a body and "⏎/Esc close", shown
//! once per id. The ids seen are kept in `tui.toml` (`seen_notices`); the app adds the id
//! and saves when a notice closes.
//!
//! A requested notice waits in a queue until no other popup is open, then opens; only one
//! is open at a time. A notice closed this session is never requested again, even when
//! saving `tui.toml` failed.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Margin, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;

use crate::route::{Binding, KeyPat, Phase, lookup};
use crate::theme::Theme;

/// A notice's fixed content.
#[derive(Debug, PartialEq, Eq)]
pub struct OneTimeNotice {
    /// Stored in `seen_notices`; never change it once released.
    pub id: &'static str,
    pub title: &'static str,
    /// Paragraphs, separated by blank lines when drawn.
    pub body: &'static [&'static str],
}

/// How to record what's playing without a loopback source.
#[cfg(target_os = "macos")]
const LOOPBACK_HOWTO: &str = "To record what's playing, install a virtual audio device such \
     as BlackHole, create a Multi-Output Device in Audio MIDI Setup with your speakers and \
     the virtual device, and make it the system output. Then pick the virtual device as the \
     source with o.";
#[cfg(not(target_os = "macos"))]
const LOOPBACK_HOWTO: &str = "To record what's playing, route it to a virtual input device \
     and pick that device as the source with o.";

/// The Recorder's source list arrived without a loopback source (spec 048 D4).
pub static RECORDER_NO_LOOPBACK: OneTimeNotice = OneTimeNotice {
    id: "recorder-no-loopback",
    title: "No system audio source",
    body: &[
        "This system offers no loopback source, so the Recorder can't capture what's \
         playing by itself. Input devices (microphone, line in) still work.",
        LOOPBACK_HOWTO,
    ],
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKey {
    Close,
}

/// The modal's table (no help section: the modal says it). Other keys are blocked.
pub const NOTICE_KEYS: &[Binding<NoticeKey>] = &[Binding {
    pats: &[
        (KeyPat::any(KeyCode::Enter), NoticeKey::Close),
        (KeyPat::any(KeyCode::Esc), NoticeKey::Close),
    ],
    keys: "⏎  Esc",
    help: "close the notice",
    bar: None,
}];

/// The due and open notices.
#[derive(Debug, Default)]
pub struct OneTimeNotices {
    due: Vec<&'static OneTimeNotice>,
    open: Option<&'static OneTimeNotice>,
    /// Ids closed this session.
    closed: Vec<&'static str>,
}

impl OneTimeNotices {
    /// Queues `n` unless `seen` (from `tui.toml`) has its id, it was closed this session,
    /// or it is already due or open.
    pub fn request(&mut self, n: &'static OneTimeNotice, seen: &[String]) {
        let id = n.id;
        if seen.iter().any(|s| s == id)
            || self.closed.contains(&id)
            || self.open.is_some_and(|o| o.id == id)
            || self.due.iter().any(|d| d.id == id)
        {
            return;
        }
        self.due.push(n);
    }

    /// Opens the first due notice when none is open and `popup_open` (another modal) is
    /// false. Returns whether one opened.
    pub fn promote(&mut self, popup_open: bool) -> bool {
        if popup_open || self.open.is_some() || self.due.is_empty() {
            return false;
        }
        self.open = Some(self.due.remove(0));
        true
    }

    pub fn open(&self) -> Option<&'static OneTimeNotice> {
        self.open
    }

    /// Closes the open notice and returns it (the caller marks it seen).
    pub fn close(&mut self) -> Option<&'static OneTimeNotice> {
        let n = self.open.take()?;
        self.closed.push(n.id);
        Some(n)
    }

    /// The modal's answer to `key`: `Some` closes; other keys (`None`) are blocked.
    pub fn key(key: KeyEvent) -> Option<NoticeKey> {
        lookup(&[NOTICE_KEYS], key, Phase::Bubble)
    }
}

/// Draws `n` centred in `area`, over the backdrop.
pub fn draw(f: &mut Frame, area: Rect, n: &OneTimeNotice, theme: &Theme) {
    let width = 64.min(area.width);
    // Inside the border and a 1-cell margin each side.
    let inner_w = usize::from(width.saturating_sub(4).max(1));
    let mut text: Vec<Line> = Vec::new();
    for (i, p) in n.body.iter().enumerate() {
        if i > 0 {
            text.push(Line::raw(""));
        }
        text.extend(super::wrap(p, inner_w).into_iter().map(Line::raw));
    }
    text.push(Line::raw(""));
    text.push(theme.hints(&[("⏎/Esc", "close")]).centered());
    let height = (text.len() as u16 + 2).min(area.height);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(r);
    let inner = theme.floating(f, area, r, &format!(" {} ", n.title));
    let inner = inner.inner(Margin::new(1, 0));
    f.render_widget(Paragraph::new(text), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    static A: OneTimeNotice = OneTimeNotice {
        id: "a",
        title: "A",
        body: &["a"],
    };
    static B: OneTimeNotice = OneTimeNotice {
        id: "b",
        title: "B",
        body: &["b"],
    };

    #[test]
    fn seen_and_closed_notices_are_not_queued_again() {
        let mut q = OneTimeNotices::default();
        q.request(&A, &["a".into()]);
        assert!(!q.promote(false));
        q.request(&A, &["other".into()]);
        q.request(&A, &[]);
        assert!(q.promote(false));
        assert_eq!(q.open(), Some(&A));
        // Open: a repeat request doesn't queue it twice.
        q.request(&A, &[]);
        assert_eq!(q.close(), Some(&A));
        assert!(!q.promote(false));
        // Closed this session (saving may have failed): still not shown again.
        q.request(&A, &[]);
        assert!(!q.promote(false));
        assert_eq!(q.close(), None);
    }

    #[test]
    fn waits_for_other_popups_and_opens_one_at_a_time() {
        let mut q = OneTimeNotices::default();
        q.request(&A, &[]);
        q.request(&B, &[]);
        assert!(!q.promote(true));
        assert_eq!(q.open(), None);
        assert!(q.promote(false));
        assert!(!q.promote(false));
        assert_eq!(q.open(), Some(&A));
        q.close();
        assert!(q.promote(false));
        assert_eq!(q.open(), Some(&B));
    }

    #[test]
    fn enter_and_esc_close_other_keys_are_blocked() {
        let k = |c| KeyEvent::new(c, KeyModifiers::NONE);
        assert_eq!(
            OneTimeNotices::key(k(KeyCode::Enter)),
            Some(NoticeKey::Close)
        );
        assert_eq!(OneTimeNotices::key(k(KeyCode::Esc)), Some(NoticeKey::Close));
        assert_eq!(OneTimeNotices::key(k(KeyCode::Char('q'))), None);
    }
}
