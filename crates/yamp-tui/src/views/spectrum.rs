//! The live spectrum (spec 006): the daemon's 64 bands grouped into screen columns, drawn
//! as the small equalizer of the player box.

use ratatui::text::Line;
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

/// The small equalizer from real bands (0..=255), `width` × `height`, top row first:
/// moving while playing (at least a sliver per column), flat while paused, empty (no
/// lines) when stopped, like the fake one.
pub fn equalizer(
    bands: &[u8],
    width: u16,
    height: u16,
    state: PlaybackState,
) -> Vec<Line<'static>> {
    if state == PlaybackState::Stopped || width == 0 || height == 0 {
        return vec![];
    }
    let max = u32::from(height) * 8;
    let levels: Vec<u32> = columns(bands, width)
        .into_iter()
        .map(|v| match state {
            PlaybackState::Playing => ((u32::from(v) * max + 127) / 255).max(1),
            _ => 1,
        })
        .collect();
    anim::bars(&levels, height)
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
    fn equalizer_draws_real_levels_by_state() {
        // 4 columns over 2 rows (16 eighths): silence, half, full, quarter.
        let mut bands = [0u8; 64];
        bands[16..32].fill(128);
        bands[32..48].fill(255);
        bands[48..64].fill(64);
        assert_eq!(
            text(&equalizer(&bands, 4, 2, Playing)),
            ["  █ ", "▁██▄"].map(String::from)
        );
        assert_eq!(text(&equalizer(&bands, 4, 2, Paused)), ["    ", "▁▁▁▁"]);
        assert!(equalizer(&bands, 4, 2, Stopped).is_empty());
    }
}
