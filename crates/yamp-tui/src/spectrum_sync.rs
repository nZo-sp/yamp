//! The spectrum subscription (spec 006 S7): which rate this TUI wants, and when to send
//! `spectrum.subscribe`. It never holds the client: [`SpectrumSync::sync`] returns the
//! rate for `App` to send.

use ratatui::layout::Rect;

use crate::app::View;
use crate::state::Conn;
use crate::views;

/// The spectrum rate wanted now: `fps` while the spectrum is shown (Now playing in the
/// full layout, Library's mini-player with room for its one-row spectrum, always on the
/// EQ view), else 0. Always 0 for a daemon without spectrum. `area` is the main area of
/// the last frame.
pub fn wanted_fps(view: View, area: Rect, fps: u32, unsupported: bool) -> u32 {
    let shown = match view {
        View::NowPlaying => !views::now_playing::compact(area),
        // Always shown on the EQ page (D13).
        View::Eq => true,
        // The mini player's spectrum (spec 046 D6).
        View::Library
        | View::Playlists
        | View::Download
        | View::Recorder
        | View::Logs
        | View::Settings => views::now_playing::mini_spectrum_width(area.width) > 0,
    };
    if shown && !unsupported { fps } else { 0 }
}

#[derive(Debug, Default)]
pub struct SpectrumSync {
    /// The last `spectrum.subscribe` sent: (fps, connect count).
    sent: Option<(u32, u64)>,
}

impl SpectrumSync {
    /// The rate to send in `spectrum.subscribe`, if any: when connected to a daemon with
    /// spectrum and `wanted` differs from what this connection (`connects`) last got.
    pub fn sync(
        &mut self,
        conn: &Conn,
        connects: u64,
        wanted: u32,
        unsupported: bool,
    ) -> Option<u32> {
        if *conn != Conn::Connected || unsupported {
            return None;
        }
        // The daemon's rate for this connection: the last one sent on it, else 0 (a new
        // connection starts unsubscribed).
        let current = match self.sent {
            Some((f, c)) if c == connects => f,
            _ => 0,
        };
        if wanted == current {
            return None;
        }
        self.sent = Some((wanted, connects));
        Some(wanted)
    }

    #[cfg(test)]
    pub fn sent(&self) -> Option<(u32, u64)> {
        self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn wanted_fps_by_view_and_layout() {
        let full = Rect::new(0, 3, 80, 30);
        let compact = Rect::new(0, 3, 80, 19);
        let narrow = Rect::new(0, 3, 69, 19);
        let none = Rect::default();
        let cases = [
            (View::NowPlaying, full, false, 10),
            (View::NowPlaying, compact, false, 0),
            (View::NowPlaying, none, false, 0),
            (View::Library, full, false, 10),
            (View::Library, compact, false, 10),
            (View::Library, narrow, false, 0),
            (View::Eq, none, false, 10),
            (View::Download, full, false, 10),
            (View::Logs, compact, false, 10),
            (View::Settings, narrow, false, 0),
            (View::NowPlaying, full, true, 0),
            (View::Eq, full, true, 0),
        ];
        for (view, area, unsupported, want) in cases {
            assert_eq!(
                wanted_fps(view, area, 10, unsupported),
                want,
                "{view:?} {area:?} unsupported={unsupported}"
            );
        }
    }

    #[test]
    fn sync_sends_changes_per_connection() {
        let on = Conn::Connected;
        let off = Conn::Disconnected {
            error: "x".into(),
            retry_in: Duration::from_secs(1),
        };
        let mut s = SpectrumSync::default();
        // (conn, connects, wanted, unsupported, sent)
        let steps = [
            (&on, 1, 0, false, None), // a new connection starts at 0
            (&on, 1, 10, false, Some(10)),
            (&on, 1, 10, false, None), // unchanged
            (&on, 1, 30, false, Some(30)),
            (&on, 1, 0, false, Some(0)), // turned off
            (&off, 1, 30, false, None),  // not connected
            (&Conn::Connecting, 2, 30, false, None),
            (&on, 2, 0, false, None), // reconnect: nothing to turn off
            (&on, 2, 30, false, Some(30)),
            (&on, 3, 30, false, Some(30)), // reconnect: sent again
            (&on, 3, 0, true, None),       // older daemon: never asked
        ];
        for (i, (conn, connects, wanted, unsupported, sent)) in steps.into_iter().enumerate() {
            assert_eq!(
                s.sync(conn, connects, wanted, unsupported),
                sent,
                "step {i}"
            );
        }
        assert_eq!(s.sent(), Some((30, 3)));
    }
}
