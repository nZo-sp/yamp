//! The live spectrum (spec 006): the daemon's 64 bands grouped into screen columns, drawn
//! as the small equalizer of the player box.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use yamp_proto::PlaybackState;

use super::anim;

/// The bands grouped into `width` columns, each the max of its group (S4). With more
/// columns than bands, neighbouring columns repeat a band.
pub fn columns(bands: &[u8], width: u16) -> Vec<u8> {
    let (n, w) = (bands.len(), usize::from(width));
    if n == 0 {
        return vec![0; w];
    }
    (0..w)
        .map(|c| {
            let start = c * n / w;
            let end = ((c + 1) * n / w).max(start + 1);
            bands[start..end].iter().copied().max().unwrap_or(0)
        })
        .collect()
}

/// The small equalizer from real bands (0..=255), `width` × `height` cells, top row first,
/// in braille dots (two bars per cell, so bars stay apart when all are full): moving while
/// playing (at least one dot per bar) with one dot for each bar's `peaks` (0..=255, same
/// layout as `bands`; empty = no peak dots) above it, flat while paused, empty (no lines) when stopped.
pub fn equalizer(
    bands: &[u8],
    peaks: &[u8],
    width: u16,
    height: u16,
    state: PlaybackState,
) -> Vec<Line<'static>> {
    let Some(levels) = levels(bands, width, height, state) else {
        return Vec::new();
    };
    let peaks = match state {
        PlaybackState::Playing => to_dots(peaks, width, height),
        _ => Vec::new(),
    };
    braille(&levels, &peaks, height, anim::eq_color)
}

/// Dot rows per cell, and the bits of a braille cell's left / right dot column, bottom dot
/// first (U+2800 + bits).
const DOTS: u32 = 4;
const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];

/// Bar heights in dots, two bars per cell: the bands while playing, 1 while paused,
/// `None` when stopped or with no room.
fn levels(bands: &[u8], width: u16, height: u16, state: PlaybackState) -> Option<Vec<u32>> {
    if state == PlaybackState::Stopped || width == 0 || height == 0 {
        return None;
    }
    Some(match state {
        PlaybackState::Playing => to_dots(bands, width, height),
        _ => vec![1; usize::from(width.saturating_mul(2))],
    })
}

/// Values (0..=255) as heights in dots, two columns per cell.
fn to_dots(values: &[u8], width: u16, height: u16) -> Vec<u32> {
    let max = u32::from(height) * DOTS;
    columns(values, width.saturating_mul(2))
        .into_iter()
        .map(|v| (u32::from(v) * max + 127) / 255)
        .collect()
}

/// Braille bars: `levels` (in dots, two per cell) over `height` rows, top row first, plus
/// a single dot at each bar's `peaks` height when it is above the bar (missing = none);
/// `color(row, height)` colors each row.
fn braille(
    levels: &[u32],
    peaks: &[u32],
    height: u16,
    color: fn(u16, u16) -> Color,
) -> Vec<Line<'static>> {
    // The bits of one bar in this row: `level` and `peak` are counted from the row's bottom.
    let dots = |bits: &[u32; 4], level: u32, peak: u32| -> u32 {
        let bar: u32 = bits[..level.min(DOTS) as usize].iter().sum();
        let cap = if peak > level && (1..=DOTS).contains(&peak) {
            bits[peak as usize - 1]
        } else {
            0
        };
        bar | cap
    };
    (0..height)
        .map(|row| {
            // Dots already covered by the rows below this one.
            let below = u32::from(height - 1 - row) * DOTS;
            let rel = |v: &[u32], i: usize| v.get(i).map_or(0, |x| x.saturating_sub(below));
            let text: String = (0..levels.len())
                .step_by(2)
                .map(|i| {
                    let code = dots(&LEFT, rel(levels, i), rel(peaks, i))
                        | dots(&RIGHT, rel(levels, i + 1), rel(peaks, i + 1));
                    // Nothing in the cell: a space, so empty space isn't a blank glyph.
                    if code == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + code).unwrap_or(' ')
                    }
                })
                .collect();
            Line::from(Span::styled(text, Style::new().fg(color(row, height))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use PlaybackState::{Paused, Playing, Stopped};

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn columns_take_the_max_of_each_group() {
        let bands: Vec<u8> = (0..64).collect();
        assert_eq!(columns(&bands, 4), [15, 31, 47, 63]);
        assert_eq!(columns(&bands, 64), bands);
        // Wider than the bands: each band spans neighbouring columns.
        assert_eq!(columns(&[1, 2], 4), [1, 1, 2, 2]);
        assert_eq!(columns(&[], 3), [0, 0, 0]);
    }

    #[test]
    fn equalizer_draws_real_levels_in_braille() {
        // 2 cells = 4 bars over 2 rows (8 dots): silence (still one dot), half, full, quarter.
        let mut bands = [0u8; 64];
        bands[16..32].fill(128);
        bands[32..48].fill(255);
        bands[48..64].fill(64);
        assert_eq!(
            text(&equalizer(&bands, &bands, 2, 2, Playing)),
            [" ⡇", "⢸⣧"].map(String::from)
        );
        assert_eq!(text(&equalizer(&bands, &bands, 2, 2, Paused)), ["  ", "⣀⣀"]);
        assert!(equalizer(&bands, &bands, 2, 2, Stopped).is_empty());
    }

    #[test]
    fn peaks_draw_one_dot_above_the_bar() {
        // 1 cell = 2 bars over 2 rows: bar 1 silent with its peak at dot 7; bar 2 full, its
        // peak no higher (no extra dot).
        let mut bands = [0u8; 64];
        bands[32..].fill(255);
        let mut peaks = bands;
        peaks[..32].fill(223);
        // Top row: left dot 3 (peak 7 - 4 below) + right full; bottom: right full only.
        assert_eq!(text(&equalizer(&bands, &peaks, 1, 2, Playing)), ["⢺", "⢸"]);
        // No peaks given: none drawn.
        assert_eq!(text(&equalizer(&bands, &[], 1, 2, Playing)), ["⢸", "⢸"]);
        // Paused: no peaks.
        assert_eq!(text(&equalizer(&bands, &peaks, 1, 2, Paused)), [" ", "⣀"]);
    }
}
