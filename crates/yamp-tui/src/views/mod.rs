//! Rendering. Views only read the [`App`]; all changes go through the app's handlers.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::PlaybackState;

use crate::app::App;
use crate::state::Conn;

pub fn draw(f: &mut Frame, app: &App) {
    let [main, bar] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(f.area());
    draw_main(f, main, app);
    draw_status_bar(f, bar, app);
}

fn draw_main(f: &mut Frame, area: ratatui::layout::Rect, app: &App) {
    let Some(status) = &app.store.status else {
        f.render_widget(Paragraph::new("waiting for the daemon…").dim(), area);
        return;
    };
    let state = match status.state {
        PlaybackState::Playing => "▶ playing",
        PlaybackState::Paused => "⏸ paused",
        PlaybackState::Stopped => "■ stopped",
    };
    let title = app
        .store
        .current_song()
        .map_or_else(|| "—".to_string(), |s| s.title.clone());
    let lines = vec![
        Line::from(vec![
            Span::raw(state).bold(),
            Span::raw("  "),
            Span::raw(title),
        ]),
        Line::from(format!(
            "{} / {}   vol {}%   loop {}",
            fmt_ms(status.position_ms),
            status.duration_ms.map_or_else(|| "--:--".into(), fmt_ms),
            status.volume,
            if status.loop_on { "on" } else { "off" },
        )),
        Line::from(format!("queue: {} songs", app.store.queue.songs.len())),
    ];
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_status_bar(f: &mut Frame, area: ratatui::layout::Rect, app: &App) {
    let conn = match &app.store.conn {
        Conn::Connecting => Span::styled("connecting…", Style::new().fg(Color::Yellow)),
        Conn::Connected => Span::styled("connected", Style::new().fg(Color::Green)),
        Conn::Disconnected { error, retry_in } => Span::styled(
            format!(
                "disconnected ({error}), retry in {:.1}s",
                retry_in.as_secs_f32()
            ),
            Style::new().fg(Color::Red),
        ),
    };
    let mut spans = vec![conn];
    if let Some(n) = app.notice.as_ref().or(app.store.last_error.as_ref()) {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(n.clone(), Style::new().fg(Color::Red)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)).reversed(), area);
}

/// `m:ss` (or `h:mm:ss`).
pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::fmt_ms;

    #[test]
    fn formats_durations() {
        assert_eq!(fmt_ms(0), "0:00");
        assert_eq!(fmt_ms(65_999), "1:05");
        assert_eq!(fmt_ms(3_725_000), "1:02:05");
    }
}
