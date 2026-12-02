//! `?` help overlay: the keymap, grouped by view.

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// One key binding: keys, what they do, and the short label shown in the status bar's
/// hints (`None` = only in the `?` overlay).
type Binding = (&'static str, &'static str, Option<&'static str>);
/// (section, bindings). View sections are named after `View::title`.
type Section = (&'static str, &'static [Binding]);

/// Keep in sync with `docs/modules/tui.md`.
pub const KEYMAP: &[Section] = &[
    (
        "Global",
        &[
            ("space", "play / pause", None),
            ("n  p", "next / previous", None),
            ("+  -", "volume ±5", None),
            ("←  →", "seek ±5 s", None),
            ("L", "toggle loop", None),
            ("s", "stop", None),
            ("/", "search the library and the provider", None),
            ("C-p", "find a song (fuzzy, as you type)", None),
            ("Tab  S-Tab", "next / previous pane", None),
            ("A-1…4  A-← A-→", "open a section / previous / next", None),
            ("?", "this help", None),
            (
                "q  C-c",
                "quit (asks whether to stop a daemon this yamp started)",
                None,
            ),
        ],
    ),
    (
        "Now playing",
        &[
            ("v", "spectrum visualizer on / off", Some("visualizer")),
            ("r", "spectrum rate 10 / 20 / 30 fps", None),
        ],
    ),
    (
        "Queue",
        &[
            ("↑↓ jk  g G", "select a queue entry", None),
            ("⏎", "play the selected entry", Some("play")),
            ("d  Del", "remove it from the queue", Some("remove")),
            ("J  K", "move it down / up", Some("move")),
            ("C", "clear the queue", Some("clear")),
            ("i", "its song details", Some("info")),
        ],
    ),
    (
        "Library",
        &[
            ("↑↓ jk  g G", "move", None),
            ("[ ]  PgUp PgDn", "page", None),
            (
                "⏎  a  A",
                "play now / add at end / add next",
                Some("play/end/next"),
            ),
            (
                "f  t  x",
                "text filter / tag expression / clear filters",
                Some("filter"),
            ),
            ("u", "never played only on / off", None),
            ("o", "sort: default → recent → most played", Some("sort")),
            ("P", "play tags (replaces the queue)", Some("play tags")),
            ("i", "song details", Some("info")),
            ("R", "rescan the library", Some("rescan")),
        ],
    ),
    (
        "Song",
        &[
            ("⏎", "play now", Some("play")),
            ("↑↓ jk", "select tag", None),
            ("t  d", "add / remove tag", Some("tag +/-")),
            ("e", "edit lyrics in $EDITOR", Some("lyrics")),
            ("F", "fetch lyrics (lrclib.net)", Some("fetch")),
            ("S", "mark lyrics as synced", None),
            ("X", "reset play stats (asks first)", None),
            (
                "E",
                "edit title / artist / album / year / genre",
                Some("edit"),
            ),
            ("J K  PgUp PgDn", "scroll lyrics", None),
            ("Esc", "close", Some("close")),
        ],
    ),
    (
        "Song form",
        &[
            ("Tab ↑↓  S-Tab", "next / previous field", Some("field")),
            (
                "⏎  Esc",
                "save / cancel (empty clears a field)",
                Some("save/cancel"),
            ),
            ("C-u  C-w", "clear / delete word", None),
        ],
    ),
    (
        "Search",
        &[
            ("/", "edit the query (⏎ searches)", Some("query")),
            ("o", "next provider (searches again)", Some("provider")),
            ("↑↓ jk  g G", "move", None),
            (
                "⏎  a  A",
                "play now / end / next (remote: after download)",
                Some("play/end/next"),
            ),
            ("d", "remote: download only", Some("download")),
            ("i", "library or ✓ hit: song details", Some("info")),
            ("Esc", "close", Some("close")),
        ],
    ),
    (
        "Finder",
        &[
            ("type", "filter (fzf syntax: ^ $ ' !)", None),
            ("↑↓  C-k C-j", "move", None),
            ("⏎", "play now and close", Some("play")),
            ("Tab  C-e", "add next / at the end", Some("next/end")),
            ("C-o", "song details", Some("info")),
            ("Esc  C-p", "close", Some("close")),
        ],
    ),
    (
        "Download",
        &[
            ("↑↓ jk  g G", "move", None),
            (
                "⏎  a  A",
                "finished: play now / add at end / next",
                Some("play/end/next"),
            ),
            ("i", "finished: song details", Some("info")),
        ],
    ),
    (
        "Logs",
        &[
            ("↑↓ jk", "scroll", Some("scroll")),
            ("g G", "top / bottom (follow)", Some("top/follow")),
        ],
    ),
    (
        "Prompts",
        &[
            ("⏎  Esc", "submit / cancel", Some("submit/cancel")),
            ("C-u  C-w", "clear / delete word", None),
        ],
    ),
    (
        "Mouse",
        &[
            ("click a key", "⏮ ⏹ ▶ ⏸ ⏭ ↻ in Now playing", None),
            ("click  wheel", "on VOL: set the volume / ±5", None),
            ("click − +", "volume ±5", None),
            ("click the bar", "seek there", None),
            ("click a section", "open it (nav pane at the top)", None),
            ("click a row", "select it (lists and popups)", None),
            ("double-click", "what ⏎ does there", None),
            ("wheel", "move / scroll 3 rows", None),
            ("Shift+drag", "select text (terminal)", None),
        ],
    ),
];

/// The status bar's key hints for `section`: its hinted bindings, then `? help`, as one
/// line of at most `width` cells (whole entries are dropped from the right).
pub fn hints(section: &str, width: usize) -> String {
    let entries = KEYMAP
        .iter()
        .filter(|s| s.0 == section)
        .flat_map(|s| s.1.iter())
        .filter_map(|(keys, _, hint)| {
            let keys = keys.split_whitespace().collect::<Vec<_>>().join(" ");
            hint.map(|h| format!("{keys} {h}"))
        })
        .chain(std::iter::once("? help".to_string()));
    let mut out = String::new();
    for e in entries {
        let sep = if out.is_empty() { 0 } else { 2 };
        if out.chars().count() + sep + e.chars().count() > width {
            break;
        }
        if sep > 0 {
            out.push_str("  ");
        }
        out.push_str(&e);
    }
    out
}

const KEY_WIDTH: usize = 16;
/// Sections in the left column when there is room for two (the rest go right).
const LEFT: &[&str] = &[
    "Global",
    "Now playing",
    "Queue",
    "Search",
    "Logs",
    "Prompts",
];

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
        for (k, what, _) in *keys {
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
    let inner = super::floating(f, popup, " Keys (any key closes) ");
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
    fn every_pane_has_hints_that_fit() {
        use crate::app::Pane;
        let modals = ["Song", "Song form", "Search", "Finder"];
        let panes = [
            Pane::Queue,
            Pane::Lyrics,
            Pane::Library,
            Pane::Jobs,
            Pane::Logs,
        ];
        for title in panes.iter().map(|p| p.section()).chain(modals) {
            assert!(
                KEYMAP.iter().any(|s| s.0 == title),
                "no KEYMAP section for {title}"
            );
            let full = hints(title, 500);
            assert!(full.ends_with("? help"), "{title}: {full}");
            for w in [0, 6, 20, 40] {
                let h = hints(title, w);
                assert!(h.chars().count() <= w, "{title} at {w}: {h}");
            }
        }
    }

    #[test]
    fn hints_truncate_whole_entries_from_the_right() {
        assert_eq!(
            hints("Library", 500),
            "⏎ a A play/end/next  f t x filter  o sort  P play tags  i info  R rescan  ? help"
        );
        assert_eq!(hints("Library", 33), "⏎ a A play/end/next  f t x filter");
        assert_eq!(hints("Library", 5), "");
        assert_eq!(hints("Queue", 22), "⏎ play  d Del remove");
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
