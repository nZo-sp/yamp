//! `?` help overlay: the keymap, grouped by view.

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

/// (section, [(keys, what they do)]).
type Section = (&'static str, &'static [(&'static str, &'static str)]);

/// Keep in sync with `docs/modules/tui.md`.
pub const KEYMAP: &[Section] = &[
    (
        "Global",
        &[
            ("space", "play / pause"),
            ("n  p", "next / previous"),
            ("+  -", "volume ±5"),
            ("←  →", "seek ±5 s"),
            ("L", "toggle loop"),
            ("s", "stop"),
            ("C", "clear queue"),
            ("/", "search the library"),
            ("Tab  S-Tab", "switch view"),
            ("?", "this help"),
            (
                "q  C-c",
                "quit (asks whether to stop a daemon this yamp started)",
            ),
        ],
    ),
    ("Now playing", &[("i", "current song details")]),
    (
        "Library",
        &[
            ("↑↓ jk  g G", "move"),
            ("[ ]  PgUp PgDn", "page"),
            ("⏎  a  A", "play now / add at end / add next"),
            ("/  t  x", "search / tag expression / clear both"),
            ("P", "play tags (replaces the queue)"),
            ("i", "song details"),
            ("R", "rescan the library"),
        ],
    ),
    (
        "Song",
        &[
            ("⏎", "play now"),
            ("↑↓ jk", "select tag"),
            ("t  d", "add / remove tag"),
            ("e", "edit lyrics in $EDITOR"),
            ("J K  PgUp PgDn", "scroll lyrics"),
        ],
    ),
    (
        "Download",
        &[
            ("/", "search the provider"),
            ("o", "next provider"),
            ("w", "switch results / downloads"),
            ("↑↓ jk  g G", "move"),
            ("⏎  d", "download the result"),
            ("⏎  a  A", "finished: play now / add at end / next"),
            ("i", "finished: song details"),
        ],
    ),
    (
        "Prompts",
        &[
            ("⏎  Esc", "submit / cancel"),
            ("C-u  C-w", "clear / delete word"),
        ],
    ),
];

const KEY_WIDTH: usize = 16;
/// Sections in the left column when there is room for two (the rest go right).
const LEFT: &[&str] = &["Global", "Now playing", "Prompts"];

fn lines(sections: impl Iterator<Item = &'static Section>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (section, keys) in sections {
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        lines.push(Line::from(Span::styled(
            *section,
            Style::new().bold().fg(Color::Cyan),
        )));
        for (k, what) in *keys {
            lines.push(Line::from(vec![
                Span::raw(format!("  {k:<KEY_WIDTH$}")).bold(),
                Span::raw(*what),
            ]));
        }
    }
    lines
}

/// Column width, with a 2-cell gap on the right.
fn width(lines: &[Line]) -> u16 {
    lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2
}

pub fn draw(f: &mut Frame, area: Rect) {
    let left = lines(KEYMAP.iter().filter(|s| LEFT.contains(&s.0)));
    let right = lines(KEYMAP.iter().filter(|s| !LEFT.contains(&s.0)));
    let (lw, rw) = (width(&left), width(&right));
    // Two columns if they fit, else one (clipped at the bottom on tiny terminals).
    let columns = if lw + rw + 2 <= area.width {
        vec![(left, lw), (right, rw)]
    } else {
        let all = lines(KEYMAP.iter());
        let w = width(&all);
        vec![(all, w)]
    };
    let width = columns.iter().map(|c| c.1).sum::<u16>() + 2;
    let height = columns.iter().map(|c| c.0.len() as u16).max().unwrap_or(0) + 2;
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);
    let block = Block::bordered().title(" Keys (any key closes) ");
    let inner = block.inner(popup);
    f.render_widget(Clear, popup);
    f.render_widget(block, popup);
    let areas = Layout::horizontal(columns.iter().map(|c| Constraint::Length(c.1))).split(inner);
    for ((lines, _), a) in columns.into_iter().zip(areas.iter()) {
        f.render_widget(Paragraph::new(lines), *a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, f.area())).unwrap();
        let buf = t.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect()
    }

    #[test]
    fn two_columns_when_wide_one_when_narrow() {
        let wide = render(140, 40);
        let row = wide.lines().find(|l| l.contains("Global")).unwrap();
        assert!(row.contains("Library"), "Library beside Global: {row}");
        assert!(wide.contains("next provider"));

        let narrow = render(70, 80);
        let row = narrow.lines().find(|l| l.contains("Global")).unwrap();
        assert!(!row.contains("Library"));
        assert!(narrow.contains("next provider"));
    }
}
