//! Animation helpers, all pure functions of the time since the app started (`t`), so
//! they render the same for the same `t` and are easy to test.

use std::time::Duration;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yamp_proto::PlaybackState;

use crate::theme::{Palette, Theme};

/// Bar glyphs by eighths, 0 (empty) to 8 (full cell).
const EIGHTHS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// A fake equalizer, `width` columns × `height` rows (top row first). It moves while
/// playing, is a row of flat bars while paused and is empty (no lines) when stopped.
/// Not real audio: each column mixes two sine waves with its own speeds and phases.
/// Rows are coloured by [`level_style`]; filled, empty cells show the [`floor`].
pub fn equalizer(
    width: u16,
    height: u16,
    state: PlaybackState,
    t: Duration,
    theme: &Theme,
) -> Vec<Line<'static>> {
    if state == PlaybackState::Stopped || width == 0 || height == 0 {
        return vec![];
    }
    let max = u32::from(height) * 8;
    let secs = t.as_secs_f64();
    let levels: Vec<u32> = (0..width)
        .map(|i| match state {
            PlaybackState::Playing => {
                let i = f64::from(i);
                // Cheap per-column variety: speeds and phases from the column index.
                let (w1, w2) = (5.0 + (i * 1.7) % 4.0, 9.0 + (i * 2.3) % 6.0);
                let (p1, p2) = (i * 0.9, i * 2.1);
                let v = 0.5 + 0.25 * (secs * w1 + p1).sin() + 0.25 * (secs * w2 + p2).sin();
                // A slow "beat" that lifts all columns together.
                let beat = 0.8 + 0.2 * (secs * 4.0).sin();
                ((v * beat * f64::from(max)).round() as u32).clamp(1, max)
            }
            _ => 1,
        })
        .collect();
    let floor = floor(theme).map(|s| ('▁', s));
    (0..height)
        .map(|row| {
            // Eighths already covered by the rows below this one.
            let below = u32::from(height - 1 - row) * 8;
            let cells = levels
                .iter()
                .map(|&l| EIGHTHS[l.saturating_sub(below).min(8) as usize]);
            bar_row(cells, level_style(row, height, theme.palette), floor)
        })
        .collect()
}

/// The style of an unlit bar cell: a faint `disabled` floor in the filled style, none
/// (blank) in the classic one.
pub fn floor(theme: &Theme) -> Option<Style> {
    theme.is_filled().then_some(theme.palette.disabled)
}

/// One row of bar `cells` (`' '` = unlit) in `style`; with a `floor`, unlit cells show
/// its glyph in its style.
pub fn bar_row(
    cells: impl Iterator<Item = char>,
    style: Style,
    floor: Option<(char, Style)>,
) -> Line<'static> {
    let Some((glyph, faint)) = floor else {
        return Line::from(Span::styled(cells.collect::<String>(), style));
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut lit = true;
    for c in cells {
        let is_lit = c != ' ';
        if is_lit != lit && !run.is_empty() {
            let s = if lit { style } else { faint };
            spans.push(Span::styled(std::mem::take(&mut run), s));
        }
        lit = is_lit;
        run.push(if is_lit { c } else { glyph });
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if lit { style } else { faint }));
    }
    Line::from(spans)
}

/// Row styles, top row = 0: up to 2 rows, the top one `level_mid` over `level_low`;
/// taller (the big spectra), a meter gradient: the top fifth `level_high`, the next three
/// tenths `level_mid`, the bottom half `level_low`.
pub fn level_style(row: u16, height: u16, p: &Palette) -> Style {
    if height <= 2 {
        return if height > 1 && row == 0 {
            p.level_mid
        } else {
            p.level_low
        };
    }
    // Tenths from the top.
    match u32::from(row) * 10 / u32::from(height) {
        0..=1 => p.level_high,
        2..=4 => p.level_mid,
        _ => p.level_low,
    }
}

/// Whether a pulsing/blinking icon is in its bright phase: `▶` pulses every 0.5 s while
/// playing, `⏸` blinks every 0.8 s while paused; otherwise always bright.
pub fn icon_bright(state: PlaybackState, t: Duration) -> bool {
    let ms = t.as_millis();
    match state {
        PlaybackState::Playing => (ms / 500).is_multiple_of(2),
        PlaybackState::Paused => (ms / 800).is_multiple_of(2),
        PlaybackState::Stopped => true,
    }
}

/// Gap between the end and the restart of a scrolling title.
const MARQUEE_GAP: &str = "   •   ";
/// Time per scrolled cell.
const MARQUEE_STEP: Duration = Duration::from_millis(250);

/// `text` fitted to `width` cells: as is when it fits; otherwise scrolling left one
/// character per [`MARQUEE_STEP`] when `scroll`, else cut with `…`.
pub fn marquee(text: &str, width: usize, scroll: bool, t: Duration) -> String {
    if str_width(text) <= width {
        return text.to_string();
    }
    if !scroll {
        return fit(text.chars(), width.saturating_sub(1)) + "…";
    }
    let ring: Vec<char> = text.chars().chain(MARQUEE_GAP.chars()).collect();
    let start = (t.as_millis() / MARQUEE_STEP.as_millis()) as usize % ring.len();
    fit(ring.iter().cycle().skip(start).copied(), width)
}

/// The longest prefix of `chars` that fits in `width` cells.
fn fit(chars: impl Iterator<Item = char>, width: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in chars {
        let w = char_width(c);
        if used + w > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

fn char_width(c: char) -> usize {
    let mut buf = [0; 4];
    str_width(c.encode_utf8(&mut buf))
}

fn str_width(s: &str) -> usize {
    Span::raw(s).width()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{AMBER, TERMINAL, UiStyle};
    use ratatui::style::Color;

    #[test]
    fn level_style_is_a_meter_gradient_when_tall() {
        let color = |r, h| level_style(r, h, &TERMINAL).fg.unwrap();
        assert_eq!([color(0, 1)], [Color::Green]);
        assert_eq!([color(0, 2), color(1, 2)], [Color::Yellow, Color::Green]);
        let tall: Vec<Color> = (0..10).map(|r| color(r, 10)).collect();
        use Color::{Green as G, Red as R, Yellow as Y};
        assert_eq!(tall, [R, R, Y, Y, Y, G, G, G, G, G]);
    }

    #[test]
    fn filled_bars_show_a_faint_floor() {
        let style = Style::new().fg(Color::Green);
        let row = |floor| bar_row("▁  █".chars(), style, floor).spans;
        // Classic: one span, blanks stay blank.
        assert_eq!(row(None), [Span::styled("▁  █", style)]);
        let faint = Style::new().fg(Color::DarkGray);
        assert_eq!(
            row(Some(('▁', faint))),
            [
                Span::styled("▁", style),
                Span::styled("▁▁", faint),
                Span::styled("█", style)
            ]
        );
        let filled = Theme {
            style: UiStyle::Filled,
            palette: &AMBER,
        };
        assert_eq!(floor(&Theme::default()), None);
        assert_eq!(floor(&filled), Some(AMBER.disabled));
        let t = Duration::from_millis(1234);
        let paused = equalizer(4, 2, Paused, t, &filled);
        assert_eq!(text(&paused), ["▁▁▁▁", "▁▁▁▁"]);
        assert_eq!(paused[0].spans[0].style, AMBER.disabled);
        assert_eq!(paused[1].spans[0].style, AMBER.level_low);
    }
    use PlaybackState::{Paused, Playing, Stopped};

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn equalizer_by_state() {
        let t = Duration::from_millis(1234);
        assert!(equalizer(8, 2, Stopped, t, &Theme::default()).is_empty());
        assert_eq!(
            text(&equalizer(4, 2, Paused, t, &Theme::default())),
            ["    ", "▁▁▁▁"]
        );
        let a = equalizer(16, 2, Playing, t, &Theme::default());
        assert_eq!(a.len(), 2);
        assert!(a.iter().all(|l| l.width() == 16));
        // It moves, and it is deterministic.
        assert_ne!(
            text(&a),
            text(&equalizer(
                16,
                2,
                Playing,
                t + Duration::from_millis(100),
                &Theme::default()
            ))
        );
        assert_eq!(
            text(&a),
            text(&equalizer(16, 2, Playing, t, &Theme::default()))
        );
        // Every column shows at least a sliver at the bottom.
        assert!(!a[1].to_string().contains(' '));
    }

    #[test]
    fn icon_pulses_while_playing_blinks_while_paused() {
        let ms = Duration::from_millis;
        assert!(icon_bright(Playing, ms(0)) && !icon_bright(Playing, ms(600)));
        assert!(icon_bright(Paused, ms(600)) && !icon_bright(Paused, ms(900)));
        assert!(icon_bright(Stopped, ms(600)));
    }

    #[test]
    fn marquee_fits_cuts_or_scrolls() {
        let t0 = Duration::ZERO;
        assert_eq!(marquee("short", 10, true, t0), "short");
        assert_eq!(marquee("a long title", 6, false, t0), "a lon…");
        assert_eq!(marquee("a long title", 6, true, t0), "a long");
        assert_eq!(marquee("a long title", 6, true, MARQUEE_STEP * 2), "long t");
        // Wraps around through the gap.
        assert_eq!(marquee("abcdefgh", 4, true, MARQUEE_STEP * 7), "h   ");
        // Wide characters count as two cells.
        assert_eq!(marquee("日本語の歌", 5, false, t0), "日本…");
    }
}
