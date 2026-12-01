//! The live spectrum (spec 006): the daemon's 64 bands grouped into screen columns, drawn
//! as the small equalizer of the player box or the big visualizer.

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
/// playing (at least one dot per bar), flat while paused, empty (no lines) when stopped.
pub fn equalizer(
    bands: &[u8],
    width: u16,
    height: u16,
    state: PlaybackState,
) -> Vec<Line<'static>> {
    levels(bands, width, height, state)
        .map_or_else(Vec::new, |l| braille(&l, height, anim::eq_color))
}

/// The big visualizer's bars (S5): like [`equalizer`], full size, each row colored green →
/// yellow → red by its height (like the LED volume).
pub fn visualizer(
    bands: &[u8],
    width: u16,
    height: u16,
    state: PlaybackState,
) -> Vec<Line<'static>> {
    levels(bands, width, height, state).map_or_else(Vec::new, |l| braille(&l, height, height_color))
}

/// Dot rows per cell, and the bits of a braille cell's left / right dot column, bottom dot
/// first (U+2800 + bits).
const DOTS: u32 = 4;
const LEFT: [u32; 4] = [0x40, 0x04, 0x02, 0x01];
const RIGHT: [u32; 4] = [0x80, 0x20, 0x10, 0x08];

/// Bar heights in dots, two bars per cell: the bands while playing (at least one dot), 1
/// while paused, `None` when stopped or with no room.
fn levels(bands: &[u8], width: u16, height: u16, state: PlaybackState) -> Option<Vec<u32>> {
    if state == PlaybackState::Stopped || width == 0 || height == 0 {
        return None;
    }
    let max = u32::from(height) * DOTS;
    let levels = columns(bands, width.saturating_mul(2))
        .into_iter()
        .map(|v| match state {
            PlaybackState::Playing => ((u32::from(v) * max + 127) / 255).max(1),
            _ => 1,
        })
        .collect();
    Some(levels)
}

/// Braille bars: `levels` (in dots, two per cell) over `height` rows, top row first;
/// `color(row, height)` colors each row.
fn braille(levels: &[u32], height: u16, color: fn(u16, u16) -> Color) -> Vec<Line<'static>> {
    let dots =
        |bits: &[u32; 4], level: u32| -> u32 { bits[..level.min(DOTS) as usize].iter().sum() };
    (0..height)
        .map(|row| {
            // Dots already covered by the rows below this one.
            let below = u32::from(height - 1 - row) * DOTS;
            let text: String = levels
                .chunks(2)
                .map(|pair| {
                    let l = pair[0].saturating_sub(below);
                    let r = pair.get(1).map_or(0, |r| r.saturating_sub(below));
                    let code = dots(&LEFT, l) + dots(&RIGHT, r);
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

/// Rows up to 60 % of the height green, up to 80 % yellow, the rest red (the LED volume's
/// 12/16/20 segments).
fn height_color(row: u16, height: u16) -> Color {
    // Rows from the bottom, this one included, over the height.
    let top = u32::from(height - row) * 100 / u32::from(height.max(1));
    match top {
        0..=60 => Color::Green,
        61..=80 => Color::Yellow,
        _ => Color::Red,
    }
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
            text(&equalizer(&bands, 2, 2, Playing)),
            [" ⡇", "⣸⣧"].map(String::from)
        );
        assert_eq!(text(&equalizer(&bands, 2, 2, Paused)), ["  ", "⣀⣀"]);
        assert!(equalizer(&bands, 2, 2, Stopped).is_empty());
    }

    #[test]
    fn visualizer_is_full_size_and_colored_by_height() {
        let v = visualizer(&[255; 64], 3, 10, Playing);
        assert_eq!(text(&v), vec!["⣿⣿⣿".to_string(); 10]);
        let colors: Vec<_> = v.iter().map(|l| l.spans[0].style.fg).collect();
        let (g, y, r) = (Some(Color::Green), Some(Color::Yellow), Some(Color::Red));
        assert_eq!(colors, [r, r, y, y, g, g, g, g, g, g]);
        assert!(visualizer(&[255; 64], 3, 10, Stopped).is_empty());
    }
}
