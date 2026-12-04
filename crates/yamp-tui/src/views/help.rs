//! `?` help overlay: the layers' binding tables, grouped by view.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{MAIN_KEYS, NOW_PLAYING_KEYS, ROOT_KEYS};
use crate::route::{Row, rows};

/// (section, help rows). View sections are named after `View::title`.
type Section = (&'static str, Vec<Row>);

/// The mouse help: static text (no table; spec 024 K7).
const MOUSE: &[Row] = &[
    ("click a key", "⏮ ⏹ ▶ ⏸ ⏭ ↻ in Now playing", None),
    ("click  wheel", "on VOL: set the volume / ±5", None),
    ("click − +", "volume ±5", None),
    ("click the bar", "seek there", None),
    ("click a section", "open it (nav pane at the top)", None),
    ("click a pane", "focus it", None),
    ("click a key", "in the bottom bar: press it", None),
    ("click a row", "select it (lists and popups)", None),
    ("double-click", "what ⏎ does there", None),
    ("wheel", "move / scroll 3 rows", None),
    ("Shift+drag", "select text (terminal)", None),
];

/// The help sections, in order: each layer's binding table (spec 024 K6), grouped as the
/// `?` overlay shows them. Keep in sync with `docs/modules/tui.md`.
pub fn sections() -> Vec<Section> {
    use super::{download, input, library, list_pane, logs, meta_form, now_playing, queue};
    use super::{settings, song};
    let concat = |a: Vec<Row>, b: Vec<Row>| a.into_iter().chain(b).collect();
    vec![
        ("Global", concat(rows(&[MAIN_KEYS]), rows(&[ROOT_KEYS]))),
        (
            "Now playing",
            concat(rows(&[now_playing::LYRICS_KEYS]), rows(&[NOW_PLAYING_KEYS])),
        ),
        ("Output", rows(&[now_playing::OUTPUT_KEYS])),
        ("Queue", rows(&[queue::QUEUE_KEYS])),
        ("Library", rows(&[library::LIBRARY_KEYS])),
        ("Song", rows(&[song::SONG_KEYS])),
        (
            "Song form",
            concat(
                rows(&[meta_form::FIELD_KEYS]),
                rows(&[input::FORM_TEXT_KEYS]),
            ),
        ),
        ("Search", rows(&[download::SEARCH_KEYS])),
        ("Search field", rows(&[list_pane::SEARCH_FIELD_KEYS])),
        (
            "Download",
            concat(
                rows(&[download::INSTALL_KEYS]),
                rows(&[download::JOBS_KEYS]),
            ),
        ),
        ("Logs", rows(&[logs::LOGS_KEYS])),
        ("Settings", rows(&[settings::SETTINGS_KEYS])),
        ("Filter", rows(&[list_pane::FILTER_KEYS])),
        ("Prompts", rows(&[input::PROMPT_KEYS])),
        ("Mouse", MOUSE.to_vec()),
    ]
}

/// One key bar entry: its key tokens (e.g. `["⏎", "a", "A"]`) and label.
pub type BarEntry = (Vec<&'static str>, &'static str);

/// The key bar entries for `section` (K1): its bindings with a hint label, then `? help`.
pub fn bar_entries(section: &str) -> Vec<BarEntry> {
    sections()
        .into_iter()
        .filter(|s| s.0 == section)
        .flat_map(|s| s.1)
        .filter_map(|(keys, _, hint)| hint.map(|h| (keys.split_whitespace().collect(), h)))
        .chain(std::iter::once((vec!["?"], "help")))
        .collect()
}

/// Width of an entry drawn as `keys label` (tokens one space apart).
pub fn entry_width((keys, label): &BarEntry) -> usize {
    let tokens: usize = keys.iter().map(|k| k.chars().count()).sum();
    tokens + keys.len().saturating_sub(1) + 1 + label.chars().count()
}

/// The leading entries that fit in `width` cells with 2-cell gaps (whole entries only).
pub fn fit(entries: Vec<BarEntry>, width: usize) -> Vec<BarEntry> {
    let mut used = 0;
    let mut out = Vec::new();
    for e in entries {
        let w = entry_width(&e) + if out.is_empty() { 0 } else { 2 };
        if used + w > width {
            break;
        }
        used += w;
        out.push(e);
    }
    out
}

/// The key event a key token stands for, when it is one key (`↑↓` or `1…4` are not).
pub fn parse_key(token: &str) -> Option<KeyEvent> {
    let plain = |code| Some(KeyEvent::new(code, KeyModifiers::NONE));
    match token {
        "⏎" => plain(KeyCode::Enter),
        "Esc" => plain(KeyCode::Esc),
        "Del" => plain(KeyCode::Delete),
        "Ins" => plain(KeyCode::Insert),
        "A-↑" => Some(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)),
        "A-↓" => Some(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT)),
        "Tab" => plain(KeyCode::Tab),
        "S-Tab" => Some(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)),
        "PgUp" => plain(KeyCode::PageUp),
        "PgDn" => plain(KeyCode::PageDown),
        "space" => plain(KeyCode::Char(' ')),
        "↑" => plain(KeyCode::Up),
        "↓" => plain(KeyCode::Down),
        "←" => plain(KeyCode::Left),
        "→" => plain(KeyCode::Right),
        _ => {
            let mut chars = token.chars();
            match (chars.next(), chars.next(), chars.next(), chars.next()) {
                (Some(c), None, ..) if c.is_ascii_graphic() => plain(KeyCode::Char(c)),
                (Some('C'), Some('-'), Some(c), None) => {
                    Some(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
                }
                _ => None,
            }
        }
    }
}

const KEY_WIDTH: usize = 16;
/// Sections in the left column when there is room for two (the rest go right).
const LEFT: &[&str] = &[
    "Global",
    "Now playing",
    "Output",
    "Queue",
    "Logs",
    "Settings",
    "Filter",
    "Prompts",
];

fn lines<'a>(sections: impl Iterator<Item = &'a Section>) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (section, keys) in sections {
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        lines.push(Line::from(Span::styled(
            *section,
            Style::new().bold().fg(Color::Cyan),
        )));
        for (k, what, _) in keys {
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
    let sections = sections();
    let left = lines(sections.iter().filter(|s| LEFT.contains(&s.0)));
    let right = lines(sections.iter().filter(|s| !LEFT.contains(&s.0)));
    let (lw, rw) = (width(&left), width(&right));
    // Two columns if they fit, else one (clipped at the bottom on tiny terminals).
    let columns = if lw + rw + 2 <= area.width {
        vec![(left, lw), (right, rw)]
    } else {
        let all = lines(sections.iter());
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
    let inner = super::floating(f, area, popup, " Keys (any key closes) ");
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

    /// The fitted entries as text, the way the key bar draws them.
    fn hints(section: &str, width: usize) -> String {
        fit(bar_entries(section), width)
            .iter()
            .map(|(keys, label)| format!("{} {label}", keys.join(" ")))
            .collect::<Vec<_>>()
            .join("  ")
    }

    #[test]
    fn every_pane_has_hints_that_fit() {
        use crate::app::Pane;
        let modals = ["Song", "Song form", "Search field", "Prompts", "Filter"];
        let panes = [
            Pane::Queue,
            Pane::Lyrics,
            Pane::Library,
            Pane::Search,
            Pane::Jobs,
            Pane::Logs,
            Pane::Settings,
        ];
        for title in panes.iter().map(|p| p.section()).chain(modals) {
            assert!(
                sections().iter().any(|s| s.0 == title),
                "no help section for {title}"
            );
            let full = hints(title, 500);
            assert!(full.ends_with("? help"), "{title}: {full}");
            for w in [0, 6, 20, 40] {
                let h = hints(title, w);
                assert!(h.chars().count() <= w, "{title} at {w}: {h}");
            }
            // Every entry has at least one clickable key.
            for (keys, label) in bar_entries(title) {
                assert!(
                    keys.iter().any(|k| parse_key(k).is_some()),
                    "{title}: {keys:?} {label}"
                );
            }
        }
    }

    #[test]
    fn hints_truncate_whole_entries_from_the_right() {
        assert_eq!(
            hints("Library", 500),
            "⏎ a A play/end/next  o sort  i info  R rescan  ? help"
        );
        assert_eq!(hints("Library", 27), "⏎ a A play/end/next  o sort");
        assert_eq!(hints("Library", 5), "");
        assert_eq!(hints("Queue", 26), "⏎ play  Del remove");
    }

    #[test]
    fn parses_key_tokens() {
        let k = |c| KeyEvent::new(c, KeyModifiers::NONE);
        assert_eq!(parse_key("⏎"), Some(k(KeyCode::Enter)));
        assert_eq!(parse_key("Del"), Some(k(KeyCode::Delete)));
        assert_eq!(parse_key("Ins"), Some(k(KeyCode::Insert)));
        assert_eq!(
            parse_key("A-↑"),
            Some(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT))
        );
        assert_eq!(parse_key("A"), Some(k(KeyCode::Char('A'))));
        assert_eq!(parse_key("?"), Some(k(KeyCode::Char('?'))));
        assert_eq!(
            parse_key("C-e"),
            Some(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL))
        );
        assert_eq!(parse_key("S-Tab").map(|e| e.code), Some(KeyCode::BackTab));
        assert_eq!(parse_key("↓"), Some(k(KeyCode::Down)));
        assert_eq!(parse_key("↑↓"), None);
        assert_eq!(parse_key("jk"), None);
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
