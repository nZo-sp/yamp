//! The Recorder editor's waveform (spec 047 D12), drawn in text. Pure: the same inputs
//! give the same lines.
//!
//! Rows, top to bottom: a segment strip (segments as alternating coloured spans with
//! their numbers, the cursor as `▼`), the wave in braille (two min/max dot columns per
//! cell; left channel above right when there are at least two rows per channel, mixed
//! otherwise) and a time ruler. Gaps (outside every segment) are dimmed, the cursor
//! column is reversed, the playhead column is green and a detection proposal's
//! boundaries are dashed `┆` markers. With fewer than 3 rows the ruler, then the strip,
//! are left out.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use yamp_proto::{Segment, Waveform};

use super::fmt_ms;

/// Segment colours, alternating; the selected segment uses the bright variant.
const SEGMENT: [Color; 2] = [Color::Cyan, Color::Blue];
const SEGMENT_SELECTED: [Color; 2] = [Color::LightCyan, Color::LightBlue];
const GAP: Color = Color::Indexed(240);
const PROPOSAL: Color = Color::Yellow;
const PLAYHEAD: Color = Color::Green;
const RULER: Color = Color::Indexed(245);

/// Braille dot bits by dot row (top first), for the left and right dot column.
const LEFT: [u32; 4] = [0x01, 0x02, 0x04, 0x40];
const RIGHT: [u32; 4] = [0x08, 0x10, 0x20, 0x80];
const DOTS: usize = 4;

/// Ruler steps, in ms: the first one that keeps labels [`LABEL_GAP`] cells apart is used.
const STEPS: [u64; 14] = [
    1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000,
    1_800_000, 3_600_000, 7_200_000,
];
const LABEL_GAP: u64 = 10;

/// What the waveform shows. `from_ms..to_ms` is the visible range; `data` may cover a
/// different range (a fetch for the new range still running): each dot column reads the
/// bucket at its own time, and has no dots outside `data`.
#[derive(Debug, Clone, Copy)]
pub struct Wave<'a> {
    pub data: &'a Waveform,
    pub from_ms: u64,
    pub to_ms: u64,
    pub cursor_ms: u64,
    pub playhead_ms: Option<u64>,
    pub segments: &'a [Segment],
    /// The selected segment (index into `segments`).
    pub selected: Option<usize>,
    /// A gap detection proposal, drawn as boundary markers.
    pub proposal: &'a [Segment],
}

/// The column showing `ms`, if it is in `from_ms..=to_ms` (`to_ms` is drawn in the last
/// column, so the end of the recording shows).
pub fn col_of(ms: u64, from_ms: u64, to_ms: u64, width: u16) -> Option<u16> {
    let span = to_ms.saturating_sub(from_ms);
    if span == 0 || width == 0 || ms < from_ms || ms > to_ms {
        return None;
    }
    let col = (ms - from_ms) as u128 * u128::from(width) / u128::from(span);
    Some((col as u16).min(width - 1))
}

/// The first ms shown in column `col` (`to_ms` for `col == width`).
pub fn ms_of(col: u16, from_ms: u64, to_ms: u64, width: u16) -> u64 {
    if width == 0 {
        return from_ms;
    }
    let span = to_ms.saturating_sub(from_ms);
    from_ms + (u128::from(span) * u128::from(col)).div_ceil(u128::from(width)) as u64
}

/// The waveform as `height` lines of `width` cells.
pub fn draw(w: &Wave, width: u16, height: u16) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (strip, ruler) = match height {
        1 => (false, false),
        2 => (true, false),
        _ => (true, true),
    };
    let wave_rows = usize::from(height) - usize::from(strip) - usize::from(ruler);
    let cols = usize::from(width);
    // Per column: the segment it falls in (by its middle time).
    let seg_of: Vec<Option<usize>> = (0..width)
        .map(|c| {
            let mid =
                (ms_of(c, w.from_ms, w.to_ms, width) + ms_of(c + 1, w.from_ms, w.to_ms, width)) / 2;
            w.segments
                .iter()
                .position(|s| s.start_ms <= mid && mid < s.end_ms)
        })
        .collect();
    let cursor = col_of(w.cursor_ms, w.from_ms, w.to_ms, width).map(usize::from);
    let playhead = w
        .playhead_ms
        .and_then(|p| col_of(p, w.from_ms, w.to_ms, width))
        .map(usize::from);
    let mut marks = vec![false; cols];
    for s in w.proposal {
        for ms in [s.start_ms, s.end_ms] {
            if let Some(c) = col_of(ms, w.from_ms, w.to_ms, width) {
                marks[usize::from(c)] = true;
            }
        }
    }

    let mut lines = Vec::with_capacity(usize::from(height));
    if strip {
        lines.push(strip_line(w, &seg_of, cursor));
    }
    let wave_color = |c: usize| match seg_of[c] {
        Some(i) if w.selected == Some(i) => SEGMENT_SELECTED[i % 2],
        Some(i) => SEGMENT[i % 2],
        None => GAP,
    };
    for row in wave_rows_cells(w, width, wave_rows) {
        let cells = row
            .into_iter()
            .enumerate()
            .map(|(c, ch)| {
                let mut style = Style::new().fg(wave_color(c));
                let mut ch = ch;
                if marks[c] {
                    ch = '┆';
                    style = style.fg(PROPOSAL);
                }
                if playhead == Some(c) {
                    style = style.fg(Color::Black).bg(PLAYHEAD);
                } else if cursor == Some(c) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                (ch, style)
            })
            .collect();
        lines.push(merge(cells));
    }
    if ruler {
        lines.push(ruler_line(w.from_ms, w.to_ms, width));
    }
    lines
}

/// The segment strip: coloured spans with the segment number at their first column,
/// `▼` at the cursor.
fn strip_line(w: &Wave, seg_of: &[Option<usize>], cursor: Option<usize>) -> Line<'static> {
    let mut cells: Vec<(char, Style)> = seg_of
        .iter()
        .map(|s| match s {
            Some(i) => {
                let bg = if w.selected == Some(*i) {
                    SEGMENT_SELECTED[i % 2]
                } else {
                    SEGMENT[i % 2]
                };
                (' ', Style::new().fg(Color::Black).bg(bg))
            }
            None => (' ', Style::new()),
        })
        .collect();
    let mut c = 0;
    while c < seg_of.len() {
        if let Some(i) = seg_of[c] {
            let label = (i + 1).to_string();
            for (k, ch) in label.chars().enumerate() {
                if c + k < seg_of.len() && seg_of[c + k] == Some(i) {
                    cells[c + k].0 = ch;
                }
            }
            if w.selected == Some(i) {
                let style = cells[c].1.add_modifier(Modifier::BOLD);
                for cell in cells[c..].iter_mut().take(label.len()) {
                    cell.1 = style;
                }
            }
            while c < seg_of.len() && seg_of[c] == Some(i) {
                c += 1;
            }
        } else {
            c += 1;
        }
    }
    if let Some(c) = cursor {
        cells[c].0 = '▼';
        cells[c].1 = cells[c].1.fg(Color::White).add_modifier(Modifier::BOLD);
    }
    merge(cells)
}

/// A channel band of the wave: first row, rows, per-dot-column peaks.
type Band = (usize, usize, Vec<(u8, u8)>);

/// The wave's braille characters, `rows` rows of `width` cells.
fn wave_rows_cells(w: &Wave, width: u16, rows: usize) -> Vec<Vec<char>> {
    let cols = usize::from(width);
    let mut bits = vec![vec![0u32; cols]; rows];
    let chans = &w.data.channels;
    // L above R when each gets at least two rows, else one mixed channel.
    let split = chans.len() >= 2 && rows >= 4;
    let bands: Vec<Band> = if split {
        let top = rows / 2;
        vec![
            (0, top, column_peaks(w, width, &[0])),
            (top, rows - top, column_peaks(w, width, &[1])),
        ]
    } else {
        let all: Vec<usize> = (0..chans.len()).collect();
        vec![(0, rows, column_peaks(w, width, &all))]
    };
    for (first, n, peaks) in bands {
        let dots = n * DOTS;
        for (d, &(min, max)) in peaks.iter().enumerate() {
            if min > max {
                continue; // no data here
            }
            let y = |v: u8| (255 - usize::from(v)) * (dots - 1) / 255;
            let (top, bottom) = (y(max), y(min));
            let side = if d % 2 == 0 { &LEFT } else { &RIGHT };
            for dot in top..=bottom {
                bits[first + dot / DOTS][d / 2] |= side[dot % DOTS];
            }
        }
    }
    bits.into_iter()
        .map(|r| {
            r.into_iter()
                .map(|b| char::from_u32(0x2800 + b).unwrap_or(' '))
                .collect()
        })
        .collect()
}

/// Per dot column (two per cell): the min and max of `chans` at that column's time;
/// `(255, 0)` (min > max) where `data` has nothing.
fn column_peaks(w: &Wave, width: u16, chans: &[usize]) -> Vec<(u8, u8)> {
    let data = w.data;
    let n = chans
        .iter()
        .filter_map(|&c| data.channels.get(c))
        .map(|c| c.min.len().min(c.max.len()))
        .min()
        .unwrap_or(0);
    let dcols = u64::from(width) * 2;
    let span = w.to_ms.saturating_sub(w.from_ms);
    let dspan = data.to_ms.saturating_sub(data.from_ms);
    (0..dcols)
        .map(|d| {
            if n == 0 || dspan == 0 {
                return (255, 0);
            }
            let t = w.from_ms + (u128::from(span) * u128::from(d) / u128::from(dcols)) as u64;
            if t < data.from_ms || t >= data.to_ms {
                return (255, 0);
            }
            let b = ((u128::from(t - data.from_ms) * n as u128 / u128::from(dspan)) as usize)
                .min(n - 1);
            chans
                .iter()
                .filter_map(|&c| data.channels.get(c))
                .fold((255u8, 0u8), |(lo, hi), ch| {
                    (lo.min(ch.min[b]), hi.max(ch.max[b]))
                })
        })
        .collect()
}

/// Tick marks `╵` with their time at a step that keeps the labels apart.
fn ruler_line(from_ms: u64, to_ms: u64, width: u16) -> Line<'static> {
    let cols = usize::from(width);
    let span = to_ms.saturating_sub(from_ms);
    let mut cells = vec![(' ', Style::new().fg(RULER)); cols];
    if span == 0 {
        return merge(cells);
    }
    let step = STEPS
        .iter()
        .copied()
        .find(|s| s * u64::from(width) / span >= LABEL_GAP)
        .unwrap_or(STEPS[STEPS.len() - 1]);
    let mut t = from_ms.div_ceil(step) * step;
    // No label at `to_ms` itself: it would overwrite the one before.
    while t < to_ms
        && let Some(c) = col_of(t, from_ms, to_ms, width)
    {
        let c = usize::from(c);
        let label = format!("╵{}", fmt_ms(t));
        for (k, ch) in label.chars().enumerate() {
            if let Some(cell) = cells.get_mut(c + k) {
                cell.0 = ch;
            }
        }
        t += step;
    }
    merge(cells)
}

/// Cells as a line, neighbouring cells of the same style in one span.
fn merge(cells: Vec<(char, Style)>) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut style: Option<Style> = None;
    for (ch, s) in cells {
        if style != Some(s) {
            if let Some(prev) = style {
                spans.push(Span::styled(std::mem::take(&mut text), prev));
            }
            style = Some(s);
        }
        text.push(ch);
    }
    if let Some(prev) = style {
        spans.push(Span::styled(text, prev));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yamp_proto::WaveChannel;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn style_at(l: &Line, col: usize) -> Style {
        let mut c = 0;
        for s in &l.spans {
            let n = s.content.chars().count();
            if col < c + n {
                return s.style;
            }
            c += n;
        }
        panic!("column {col} out of range");
    }

    fn chan(min: u8, max: u8, n: usize) -> WaveChannel {
        WaveChannel {
            min: vec![min; n],
            max: vec![max; n],
        }
    }

    fn seg(start_ms: u64, end_ms: u64) -> Segment {
        Segment {
            start_ms,
            end_ms,
            ..Segment::default()
        }
    }

    fn wave<'a>(data: &'a Waveform, segments: &'a [Segment]) -> Wave<'a> {
        Wave {
            data,
            from_ms: 0,
            to_ms: 10_000,
            cursor_ms: 20_000, // off screen
            playhead_ms: None,
            segments,
            selected: None,
            proposal: &[],
        }
    }

    fn stereo(n: usize) -> Waveform {
        Waveform {
            from_ms: 0,
            to_ms: 10_000,
            duration_ms: 10_000,
            channels: vec![chan(0, 255, n), chan(128, 128, n)],
        }
    }

    #[test]
    fn column_time_mapping_round_trips() {
        assert_eq!(col_of(0, 0, 10_000, 10), Some(0));
        assert_eq!(col_of(9_999, 0, 10_000, 10), Some(9));
        assert_eq!(col_of(10_000, 0, 10_000, 10), Some(9), "the end shows");
        assert_eq!(col_of(10_001, 0, 10_000, 10), None);
        assert_eq!(col_of(500, 1_000, 2_000, 10), None);
        assert_eq!(ms_of(3, 0, 10_000, 10), 3_000);
        assert_eq!(ms_of(10, 1_000, 2_000, 10), 2_000);
        for c in 0..10 {
            assert_eq!(col_of(ms_of(c, 0, 7_777, 10), 0, 7_777, 10), Some(c));
        }
    }

    #[test]
    fn stereo_splits_left_above_right_when_tall_enough() {
        let data = stereo(20);
        let segs = [seg(0, 10_000)];
        let lines = draw(&wave(&data, &segs), 10, 6);
        assert_eq!(lines.len(), 6);
        // Rows 1..=2: left, full scale → every dot set.
        assert_eq!(text(&lines[1]), "⣿".repeat(10));
        assert_eq!(text(&lines[2]), "⣿".repeat(10));
        // Rows 3..=4: right, silent → one dot row in the middle (dot row 3 of 8 → row 3's last dots).
        assert_eq!(text(&lines[3]), "⣀".repeat(10));
        assert_eq!(text(&lines[4]), "⠀".repeat(10));
        assert!(text(&lines[5]).starts_with("╵0:00"));
    }

    #[test]
    fn short_areas_mix_the_channels_and_drop_strip_and_ruler() {
        let data = stereo(20);
        let lines = draw(&wave(&data, &[]), 4, 1);
        assert_eq!(lines.len(), 1);
        // Mixed: min of mins, max of maxes → full scale.
        assert_eq!(text(&lines[0]), "⣿".repeat(4));
        let lines = draw(&wave(&data, &[]), 4, 3);
        assert_eq!(lines.len(), 3);
        assert_eq!(text(&lines[1]), "⣿".repeat(4));
        assert!(draw(&wave(&data, &[]), 0, 3).is_empty());
    }

    #[test]
    fn segments_alternate_colours_with_numbers_and_gaps_are_dim() {
        let data = stereo(20);
        let segs = [seg(0, 3_000), seg(3_000, 6_000), seg(8_000, 10_000)];
        let mut w = wave(&data, &segs);
        w.selected = Some(1);
        let lines = draw(&w, 10, 3);
        assert_eq!(text(&lines[0]), "1  2    3 ");
        assert_eq!(style_at(&lines[0], 0).bg, Some(SEGMENT[0]));
        assert_eq!(style_at(&lines[0], 4).bg, Some(SEGMENT_SELECTED[1]));
        assert!(style_at(&lines[0], 3).add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_at(&lines[0], 6).bg, None);
        assert_eq!(style_at(&lines[0], 9).bg, Some(SEGMENT[0]));
        assert_eq!(style_at(&lines[1], 1).fg, Some(SEGMENT[0]));
        assert_eq!(style_at(&lines[1], 7).fg, Some(GAP));
    }

    #[test]
    fn cursor_playhead_and_proposal_markers() {
        let data = stereo(20);
        let segs = [seg(0, 10_000)];
        let proposal = [seg(2_000, 5_000)];
        let mut w = wave(&data, &segs);
        w.cursor_ms = 1_500;
        w.playhead_ms = Some(8_200);
        w.proposal = &proposal;
        let lines = draw(&w, 10, 3);
        assert_eq!(text(&lines[0]).chars().nth(1), Some('▼'));
        assert!(
            style_at(&lines[1], 1)
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(style_at(&lines[1], 8).bg, Some(PLAYHEAD));
        let wave_row = text(&lines[1]);
        assert_eq!(wave_row.chars().nth(2), Some('┆'));
        assert_eq!(wave_row.chars().nth(5), Some('┆'));
        assert_eq!(style_at(&lines[1], 2).fg, Some(PROPOSAL));
        assert_eq!(wave_row.chars().nth(3), Some('⣿'));
    }

    #[test]
    fn data_for_another_range_is_read_at_each_columns_time() {
        // Data covers 5..10 s only (a scroll in flight): the left half stays empty.
        let data = Waveform {
            from_ms: 5_000,
            to_ms: 10_000,
            duration_ms: 10_000,
            channels: vec![chan(0, 255, 10)],
        };
        let lines = draw(&wave(&data, &[]), 10, 1);
        assert_eq!(
            text(&lines[0]),
            format!("{}{}", "⠀".repeat(5), "⣿".repeat(5))
        );
        // No data at all: blank wave, strip and ruler still drawn.
        let empty = Waveform::default();
        let lines = draw(&wave(&empty, &[]), 10, 3);
        assert_eq!(text(&lines[1]), "⠀".repeat(10));
    }

    #[test]
    fn ruler_picks_a_step_that_keeps_labels_apart() {
        // 60 s over 60 columns → 10 s step.
        let l = ruler_line(0, 60_000, 60);
        let t = text(&l);
        assert!(t.starts_with("╵0:00     ╵0:10"), "{t}");
        // Starts at the first step after `from`.
        let t = text(&ruler_line(61_000, 121_000, 60));
        assert!(t.starts_with("         ╵1:10"), "{t}");
        // Hours.
        let t = text(&ruler_line(0, 4 * 3_600_000, 40));
        assert!(t.contains("╵1:00:00"), "{t}");
    }
}
