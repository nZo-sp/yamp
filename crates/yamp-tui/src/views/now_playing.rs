//! Now playing (song, progress, volume, loop) above the queue.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, LineGauge, List, ListItem, ListState, Paragraph};
use yamp_proto::{PlaybackState, Song};

use super::fmt_ms;
use crate::app::App;

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let [top, queue] = Layout::vertical([Constraint::Length(6), Constraint::Min(0)]).areas(area);
    draw_player(f, top, app);
    draw_queue(f, queue, app);
}

fn draw_player(f: &mut Frame, area: Rect, app: &App) {
    let Some(status) = &app.store.status else {
        return;
    };
    let block = Block::bordered().title(" Now playing ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [title, sub, gauge, info] = Layout::vertical([Constraint::Length(1); 4]).areas(inner);

    let (icon, color) = match status.state {
        PlaybackState::Playing => ("▶", Color::Green),
        PlaybackState::Paused => ("⏸", Color::Yellow),
        PlaybackState::Stopped => ("■", Color::DarkGray),
    };
    let song = app.store.current_song();
    let name = song.map_or("nothing playing", |s| s.title.as_str());
    f.render_widget(
        Line::from(vec![
            Span::styled(format!(" {icon} "), Style::new().fg(color).bold()),
            Span::raw(name).bold(),
        ]),
        title,
    );
    if let Some(s) = song {
        f.render_widget(Line::from(format!("   {}", artist_album(s))).dim(), sub);
    }

    let duration = status.duration_ms.unwrap_or(0);
    let ratio = if duration > 0 {
        (status.position_ms as f64 / duration as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let label = format!(
        " {} / {} ",
        fmt_ms(status.position_ms),
        status.duration_ms.map_or_else(|| "--:--".into(), fmt_ms)
    );
    f.render_widget(
        LineGauge::default()
            .ratio(ratio)
            .label(label)
            .filled_style(Style::new().fg(color))
            .unfilled_style(Style::new().fg(Color::DarkGray)),
        gauge,
    );

    let loop_span = if status.loop_on {
        Span::styled("loop on", Style::new().fg(Color::Cyan))
    } else {
        Span::raw("loop off").dim()
    };
    f.render_widget(
        Line::from(vec![
            Span::raw(format!(" vol {:>3}%   ", status.volume)),
            loop_span,
        ]),
        info,
    );
}

fn artist_album(s: &Song) -> String {
    match (&s.artist, &s.album) {
        (Some(a), Some(b)) => format!("{a} — {b}"),
        (Some(a), None) => a.clone(),
        (None, Some(b)) => b.clone(),
        (None, None) => s.path.clone(),
    }
}

fn draw_queue(f: &mut Frame, area: Rect, app: &App) {
    let queue = &app.store.queue;
    let block = Block::bordered().title(format!(" Queue ({}) ", queue.songs.len()));
    if queue.songs.is_empty() {
        let hint = Paragraph::new(" empty: space plays the whole library shuffled").dim();
        f.render_widget(hint.block(block), area);
        return;
    }
    let width = queue.songs.len().to_string().len();
    let items = queue.songs.iter().enumerate().map(|(i, s)| {
        let mut spans = vec![
            Span::raw(format!(" {:>width$}  ", i + 1)).dim(),
            Span::raw(s.title.clone()),
        ];
        if let Some(a) = &s.artist {
            spans.push(Span::raw(format!(" — {a}")).dim());
        }
        if let Some(d) = s.duration_ms {
            spans.push(Span::raw(format!("  {}", fmt_ms(d))).dim());
        }
        if s.missing {
            spans.push(Span::styled("  (missing)", Style::new().fg(Color::Red)));
        }
        ListItem::new(Line::from(spans))
    });
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::new().fg(Color::Green).bold())
        .highlight_symbol("▶");
    // Selecting the current entry keeps it in view.
    let mut state = ListState::default().with_selected(queue.current);
    f.render_stateful_widget(list, area, &mut state);
}
