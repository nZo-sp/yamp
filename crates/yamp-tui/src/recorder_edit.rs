//! The Recorder editor's model (spec 047 D7, D12): the view window (zoom, scroll), the
//! cursor and the segment operations. Pure: no I/O, the view sends the segments with
//! `recorder.update` after an edit.
//!
//! Invariant ([`valid`]): segments are ordered, don't overlap, lie in `0..=duration_ms`
//! and are at least [`MIN_SEGMENT_MS`] long. Every operation keeps it or fails with a
//! message for a toast, leaving the segments unchanged.

use yamp_proto::Segment;

/// The shortest segment an edit may leave.
pub const MIN_SEGMENT_MS: u64 = 500;

/// Zoom levels finer than "fit", in ms per column. The finest is two 10 ms peaks per
/// column (one per braille dot column).
const ZOOMS: [u64; 12] = [
    60_000, 30_000, 10_000, 5_000, 2_000, 1_000, 500, 200, 100, 50, 30, 20,
];

/// Coarse nudges move this many columns (a fine one moves one).
pub const COARSE: i64 = 10;

/// A segment edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// The editor state of one open session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Editor {
    pub duration_ms: u64,
    pub segments: Vec<Segment>,
    /// The selected segment; may be past the end when there are none.
    pub selected: usize,
    pub cursor_ms: u64,
    /// The first ms shown.
    pub from_ms: u64,
    /// Index into [`ZOOMS`]; `None` = the whole recording fits.
    zoom: Option<usize>,
}

impl Editor {
    pub fn new(duration_ms: u64, segments: Vec<Segment>) -> Self {
        Self {
            duration_ms,
            segments,
            ..Self::default()
        }
    }

    /// Ms per column at the current zoom (at least 1).
    pub fn ms_per_col(&self, width: u16) -> u64 {
        let fit = self.duration_ms.div_ceil(u64::from(width.max(1))).max(1);
        self.zoom.map_or(fit, |z| ZOOMS[z].min(fit))
    }

    /// The visible range `from..to` for `width` columns.
    pub fn view(&self, width: u16) -> (u64, u64) {
        let span = self.ms_per_col(width) * u64::from(width.max(1));
        let from = self.from_ms.min(self.duration_ms.saturating_sub(span));
        (from, from + span)
    }

    pub fn is_fit(&self) -> bool {
        self.zoom.is_none()
    }

    /// One zoom level in; keeps the cursor at its screen column when visible, else
    /// centres it. False at the finest level.
    pub fn zoom_in(&mut self, width: u16) -> bool {
        let fit = self.ms_per_col(width);
        let next = match self.zoom {
            None => ZOOMS.iter().position(|&z| z < fit),
            Some(z) => (z + 1 < ZOOMS.len()).then_some(z + 1),
        };
        let Some(next) = next else {
            return false;
        };
        self.rezoom(Some(next), width);
        true
    }

    /// One zoom level out, back to "fit" at the end. False when already fitting.
    pub fn zoom_out(&mut self, width: u16) -> bool {
        let Some(z) = self.zoom else {
            return false;
        };
        let fit = self.duration_ms.div_ceil(u64::from(width.max(1))).max(1);
        let next = (z > 0 && ZOOMS[z - 1] < fit).then(|| z - 1);
        self.rezoom(next, width);
        true
    }

    fn rezoom(&mut self, zoom: Option<usize>, width: u16) {
        let (from, to) = self.view(width);
        let col = if (from..to).contains(&self.cursor_ms) {
            (self.cursor_ms - from) / self.ms_per_col(width)
        } else {
            u64::from(width) / 2
        };
        self.zoom = zoom;
        let at = col * self.ms_per_col(width);
        self.from_ms = self.cursor_ms.saturating_sub(at);
        self.from_ms = self.view(width).0;
    }

    /// Scrolls by `cols` columns (negative = left), within the recording.
    pub fn scroll(&mut self, cols: i64, width: u16) {
        let by = cols.saturating_mul(self.ms_per_col(width) as i64);
        self.from_ms = self.view(width).0.saturating_add_signed(by);
        self.from_ms = self.view(width).0;
    }

    /// Puts the cursor at `ms` (clamped) and scrolls it into view.
    pub fn set_cursor(&mut self, ms: u64, width: u16) {
        self.cursor_ms = ms.min(self.duration_ms);
        let (from, to) = self.view(width);
        if self.cursor_ms < from {
            self.from_ms = self.cursor_ms;
        } else if self.cursor_ms >= to {
            self.from_ms = self.cursor_ms + self.ms_per_col(width) - (to - from);
        }
        self.from_ms = self.view(width).0;
    }

    /// The nudge step: `cols` columns at the current zoom, at least 10 ms each.
    fn step(&self, cols: i64, width: u16) -> i64 {
        cols * self.ms_per_col(width).max(10) as i64
    }

    /// Moves the cursor by `cols` columns.
    pub fn nudge_cursor(&mut self, cols: i64, width: u16) {
        let by = self.step(cols, width);
        self.set_cursor(self.cursor_ms.saturating_add_signed(by), width);
    }

    /// Moves the selected segment's `edge` by `cols` columns (clamped by its neighbours
    /// and the minimum length); the cursor follows it.
    pub fn nudge_boundary(
        &mut self,
        edge: Edge,
        cols: i64,
        width: u16,
    ) -> Result<(), &'static str> {
        let seg = self
            .segments
            .get(self.selected)
            .ok_or("No segment selected")?;
        let at = match edge {
            Edge::Start => seg.start_ms,
            Edge::End => seg.end_ms,
        };
        let ms = self.move_boundary(
            self.selected,
            edge,
            at.saturating_add_signed(self.step(cols, width)),
        );
        self.set_cursor(ms, width);
        Ok(())
    }

    /// The segment containing `ms`.
    pub fn segment_at(&self, ms: u64) -> Option<usize> {
        self.segments
            .iter()
            .position(|s| s.start_ms <= ms && ms < s.end_ms)
    }

    /// The boundary nearest to `ms` within `tolerance_ms`.
    pub fn boundary_at(&self, ms: u64, tolerance_ms: u64) -> Option<(usize, Edge)> {
        self.segments
            .iter()
            .enumerate()
            .flat_map(|(i, s)| [(i, Edge::Start, s.start_ms), (i, Edge::End, s.end_ms)])
            .filter(|&(_, _, b)| b.abs_diff(ms) <= tolerance_ms)
            .min_by_key(|&(_, _, b)| b.abs_diff(ms))
            .map(|(i, e, _)| (i, e))
    }

    /// Sets segment `i`'s `edge` to `ms`, clamped so the invariant holds; returns where it
    /// went. A cut shared with the neighbour (its start is this end) moves for both.
    pub fn move_boundary(&mut self, i: usize, edge: Edge, ms: u64) -> u64 {
        let Some(s) = self.segments.get(i) else {
            return ms;
        };
        // The cut as (left segment, right segment), when shared.
        let shared = match edge {
            Edge::End => self
                .segments
                .get(i + 1)
                .filter(|n| n.start_ms == s.end_ms)
                .map(|_| (i, i + 1)),
            Edge::Start => i
                .checked_sub(1)
                .filter(|&p| self.segments[p].end_ms == s.start_ms)
                .map(|p| (p, i)),
        };
        if let Some((l, r)) = shared {
            let lo = self.segments[l].start_ms + MIN_SEGMENT_MS;
            let hi = self.segments[r].end_ms.saturating_sub(MIN_SEGMENT_MS);
            if hi < lo {
                // Both sides already short: leave the cut where it is.
                return self.segments[l].end_ms;
            }
            let ms = ms.clamp(lo, hi);
            self.segments[l].end_ms = ms;
            self.segments[r].start_ms = ms;
            return ms;
        }
        let (lo, hi) = self.edge_range(i, edge);
        if hi < lo {
            // No room: leave the edge where it is.
            return match edge {
                Edge::Start => s.start_ms,
                Edge::End => s.end_ms,
            };
        }
        let ms = ms.clamp(lo, hi);
        match edge {
            Edge::Start => self.segments[i].start_ms = ms,
            Edge::End => self.segments[i].end_ms = ms,
        }
        ms
    }

    /// Where segment `i`'s `edge` may go.
    fn edge_range(&self, i: usize, edge: Edge) -> (u64, u64) {
        let Some(s) = self.segments.get(i) else {
            return (0, 0);
        };
        match edge {
            Edge::Start => {
                let lo = i.checked_sub(1).map_or(0, |p| self.segments[p].end_ms);
                (lo, s.end_ms.saturating_sub(MIN_SEGMENT_MS))
            }
            Edge::End => {
                let hi = self
                    .segments
                    .get(i + 1)
                    .map_or(self.duration_ms, |n| n.start_ms);
                (s.start_ms + MIN_SEGMENT_MS, hi)
            }
        }
    }

    /// Sets the selected segment's start at the cursor. With no segments, adds one from
    /// the cursor to the end.
    pub fn crop_start(&mut self) -> Result<(), &'static str> {
        let c = self.cursor_ms;
        if self.segments.is_empty() {
            return self.add(c, self.duration_ms);
        }
        let i = self.selected.min(self.segments.len() - 1);
        let (lo, hi) = self.edge_range(i, Edge::Start);
        if c < lo {
            return Err("The cursor is inside the previous segment");
        }
        if c > hi {
            return Err("The cursor is past the segment's end");
        }
        self.segments[i].start_ms = c;
        Ok(())
    }

    /// Sets the selected segment's end at the cursor. With no segments, adds one from the
    /// start to the cursor.
    pub fn crop_end(&mut self) -> Result<(), &'static str> {
        let c = self.cursor_ms;
        if self.segments.is_empty() {
            return self.add(0, c);
        }
        let i = self.selected.min(self.segments.len() - 1);
        let (lo, hi) = self.edge_range(i, Edge::End);
        if c > hi {
            return Err("The cursor is inside the next segment");
        }
        if c < lo {
            return Err("The cursor is before the segment's start");
        }
        self.segments[i].end_ms = c;
        Ok(())
    }

    fn add(&mut self, start_ms: u64, end_ms: u64) -> Result<(), &'static str> {
        if end_ms < start_ms + MIN_SEGMENT_MS {
            return Err("The segment would be too short");
        }
        self.segments.push(Segment {
            start_ms,
            end_ms,
            ..Segment::default()
        });
        self.selected = 0;
        Ok(())
    }

    /// Splits the segment under the cursor there; the second part (untitled, same
    /// overrides) is selected.
    pub fn split(&mut self) -> Result<(), &'static str> {
        let c = self.cursor_ms;
        let i = self
            .segment_at(c)
            .ok_or("The cursor is not inside a segment")?;
        let s = &self.segments[i];
        if c < s.start_ms + MIN_SEGMENT_MS || c + MIN_SEGMENT_MS > s.end_ms {
            return Err("Too close to the segment's edge");
        }
        let second = Segment {
            start_ms: c,
            end_ms: s.end_ms,
            title: None,
            overrides: s.overrides.clone(),
        };
        self.segments[i].end_ms = c;
        self.segments.insert(i + 1, second);
        self.selected = i + 1;
        Ok(())
    }

    /// Deletes the selected segment (its range becomes a gap).
    pub fn delete(&mut self) -> Result<(), &'static str> {
        if self.selected >= self.segments.len() {
            return Err("No segment selected");
        }
        self.segments.remove(self.selected);
        self.selected = self.selected.min(self.segments.len().saturating_sub(1));
        Ok(())
    }

    /// Merges the selected segment with the next one (the gap between them is kept in);
    /// the selected one's title and overrides stay.
    pub fn merge_next(&mut self) -> Result<(), &'static str> {
        let i = self.selected;
        if i + 1 >= self.segments.len() {
            return Err("No next segment to merge with");
        }
        let next = self.segments.remove(i + 1);
        self.segments[i].end_ms = next.end_ms;
        Ok(())
    }

    /// Selects segment `i` (clamped) and moves the cursor to its start.
    pub fn select(&mut self, i: usize, width: u16) {
        if self.segments.is_empty() {
            return;
        }
        self.selected = i.min(self.segments.len() - 1);
        self.set_cursor(self.segments[self.selected].start_ms, width);
    }

    /// Replaces the segments (a gap detection proposal applied).
    pub fn set_segments(&mut self, segments: Vec<Segment>) {
        self.segments = segments;
        self.selected = self.selected.min(self.segments.len().saturating_sub(1));
    }
}

/// Whether `segments` are ordered, non-overlapping, at least [`MIN_SEGMENT_MS`] long and
/// within `0..=duration_ms`.
#[cfg(test)]
pub fn valid(segments: &[Segment], duration_ms: u64) -> bool {
    segments
        .iter()
        .all(|s| s.start_ms + MIN_SEGMENT_MS <= s.end_ms && s.end_ms <= duration_ms)
        && segments.windows(2).all(|w| w[0].end_ms <= w[1].start_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yamp_proto::SegmentMeta;

    const W: u16 = 100;

    fn seg(start_ms: u64, end_ms: u64) -> Segment {
        Segment {
            start_ms,
            end_ms,
            ..Segment::default()
        }
    }

    fn spans(e: &Editor) -> Vec<(u64, u64)> {
        e.segments.iter().map(|s| (s.start_ms, s.end_ms)).collect()
    }

    /// 10 minutes, one segment over it all.
    fn editor() -> Editor {
        Editor::new(600_000, vec![seg(0, 600_000)])
    }

    #[test]
    fn short_segments_keep_their_edges() {
        // Segments under the minimum (from outside, e.g. old data): no room to move, so
        // nothing moves instead of inverting a segment.
        let mut e = Editor::new(10_000, vec![seg(1_000, 1_210), seg(1_210, 1_420)]);
        assert_eq!(e.move_boundary(0, Edge::End, 5_000), 1_210);
        assert_eq!(e.move_boundary(1, Edge::Start, 0), 1_210);
        let mut e = Editor::new(10_000, vec![seg(1_000, 1_200), seg(1_300, 2_000)]);
        assert_eq!(e.move_boundary(0, Edge::End, 5_000), 1_200);
        // Where there is room, a move that makes it long enough is fine.
        assert_eq!(e.move_boundary(0, Edge::Start, 900), 700);
        assert_eq!(spans(&e), vec![(700, 1_200), (1_300, 2_000)]);
    }

    #[test]
    fn fit_then_zoom_levels_and_back() {
        let mut e = editor();
        assert!(e.is_fit());
        assert_eq!(e.ms_per_col(W), 6_000);
        assert_eq!(e.view(W), (0, 600_000));
        assert!(!e.zoom_out(W));
        e.cursor_ms = 300_000; // column 50
        assert!(e.zoom_in(W));
        assert_eq!(e.ms_per_col(W), 5_000);
        // The cursor keeps its screen column.
        let (from, _) = e.view(W);
        assert_eq!((e.cursor_ms - from) / e.ms_per_col(W), 50);
        while e.zoom_in(W) {}
        assert_eq!(e.ms_per_col(W), 20);
        let (from, to) = e.view(W);
        assert!((from..to).contains(&e.cursor_ms));
        while e.zoom_out(W) {}
        assert!(e.is_fit());
        assert_eq!(e.view(W), (0, 600_000));
    }

    #[test]
    fn short_recordings_fit_finer_than_the_first_levels() {
        // 1 s over 100 columns = 10 ms per column: no level is finer.
        let mut e = Editor::new(1_000, vec![]);
        assert_eq!(e.ms_per_col(W), 10);
        assert!(!e.zoom_in(W));
        let mut e = Editor::new(5_000, vec![]); // 50 ms per column
        assert!(e.zoom_in(W));
        assert_eq!(e.ms_per_col(W), 30);
    }

    #[test]
    fn scroll_stays_within_the_recording() {
        let mut e = editor();
        e.scroll(5, W);
        assert_eq!(e.view(W), (0, 600_000)); // fit: nothing to scroll
        e.zoom_in(W);
        e.zoom_in(W); // 2 s/col → 200 s visible
        e.scroll(-1_000, W);
        assert_eq!(e.view(W).0, 0);
        e.scroll(10, W);
        assert_eq!(e.view(W).0, 20_000);
        e.scroll(10_000, W);
        assert_eq!(e.view(W), (400_000, 600_000));
    }

    #[test]
    fn cursor_moves_clamp_and_scroll_into_view() {
        let mut e = editor();
        e.zoom_in(W);
        e.zoom_in(W); // 2 s/col
        e.set_cursor(0, W);
        e.nudge_cursor(-3, W);
        assert_eq!(e.cursor_ms, 0);
        e.nudge_cursor(1, W);
        assert_eq!(e.cursor_ms, 2_000);
        e.nudge_cursor(COARSE, W);
        assert_eq!(e.cursor_ms, 22_000);
        e.set_cursor(450_000, W);
        let (from, to) = e.view(W);
        assert!((from..to).contains(&450_000));
        e.set_cursor(10_000_000, W);
        assert_eq!(e.cursor_ms, 600_000);
    }

    #[test]
    fn crop_start_and_end_at_the_cursor() {
        let mut e = editor();
        e.cursor_ms = 10_000;
        e.crop_start().unwrap();
        e.cursor_ms = 590_000;
        e.crop_end().unwrap();
        assert_eq!(spans(&e), [(10_000, 590_000)]);
        // Not past the other edge.
        e.cursor_ms = 589_800;
        assert!(e.crop_start().is_err());
        e.cursor_ms = 5_000;
        assert!(e.crop_end().is_err());
        assert_eq!(spans(&e), [(10_000, 590_000)]);
    }

    #[test]
    fn crop_respects_neighbours() {
        let mut e = Editor::new(100_000, vec![seg(0, 40_000), seg(50_000, 100_000)]);
        e.selected = 1;
        e.cursor_ms = 30_000;
        assert!(e.crop_start().is_err());
        e.cursor_ms = 45_000;
        e.crop_start().unwrap();
        e.selected = 0;
        e.cursor_ms = 46_000;
        assert!(e.crop_end().is_err());
        assert_eq!(spans(&e), [(0, 40_000), (45_000, 100_000)]);
    }

    #[test]
    fn crop_with_no_segments_adds_one() {
        let mut e = Editor::new(100_000, vec![]);
        e.cursor_ms = 20_000;
        e.crop_start().unwrap();
        assert_eq!(spans(&e), [(20_000, 100_000)]);
        let mut e = Editor::new(100_000, vec![]);
        e.cursor_ms = 20_000;
        e.crop_end().unwrap();
        assert_eq!(spans(&e), [(0, 20_000)]);
        e.segments.clear();
        e.cursor_ms = 100;
        assert!(e.crop_end().is_err());
    }

    #[test]
    fn split_keeps_overrides_and_selects_the_second_part() {
        let mut e = editor();
        e.segments[0].title = Some("Intro".into());
        e.segments[0].overrides = SegmentMeta {
            artist: Some("A".into()),
            ..SegmentMeta::default()
        };
        e.cursor_ms = 200_000;
        e.split().unwrap();
        assert_eq!(spans(&e), [(0, 200_000), (200_000, 600_000)]);
        assert_eq!(e.selected, 1);
        assert_eq!(e.segments[1].title, None);
        assert_eq!(e.segments[1].overrides.artist.as_deref(), Some("A"));
        assert_eq!(e.segments[0].title.as_deref(), Some("Intro"));
        // Too close to an edge, or in a gap.
        e.cursor_ms = 200_100;
        assert!(e.split().is_err());
        e.segments[1].start_ms = 300_000;
        e.cursor_ms = 250_000;
        assert!(e.split().is_err());
    }

    #[test]
    fn delete_and_merge() {
        let mut e = Editor::new(
            100_000,
            vec![seg(0, 30_000), seg(35_000, 60_000), seg(70_000, 100_000)],
        );
        e.selected = 1;
        e.merge_next().unwrap();
        assert_eq!(spans(&e), [(0, 30_000), (35_000, 100_000)]);
        assert!(e.merge_next().is_err());
        e.delete().unwrap();
        assert_eq!(spans(&e), [(0, 30_000)]);
        assert_eq!(e.selected, 0);
        e.delete().unwrap();
        assert!(e.segments.is_empty());
        assert!(e.delete().is_err());
    }

    #[test]
    fn boundaries_move_within_their_neighbours() {
        let mut e = Editor::new(100_000, vec![seg(0, 30_000), seg(40_000, 100_000)]);
        assert_eq!(e.boundary_at(30_400, 500), Some((0, Edge::End)));
        assert_eq!(e.boundary_at(39_800, 500), Some((1, Edge::Start)));
        assert_eq!(e.boundary_at(35_000, 500), None);
        // Not into the neighbour across a gap, nor below the minimum length.
        assert_eq!(e.move_boundary(1, Edge::Start, 10_000), 30_000);
        e.segments[1].start_ms = 40_000;
        assert_eq!(e.move_boundary(1, Edge::Start, 99_900), 99_500);
        assert_eq!(e.move_boundary(0, Edge::End, 100), MIN_SEGMENT_MS);
        assert!(valid(&e.segments, e.duration_ms));
        // A shared cut moves both sides.
        e.segments = vec![seg(0, 30_000), seg(30_000, 100_000)];
        assert_eq!(e.move_boundary(0, Edge::End, 50_000), 50_000);
        assert_eq!(spans(&e), [(0, 50_000), (50_000, 100_000)]);
        assert_eq!(e.move_boundary(1, Edge::Start, 99_900), 99_500);
        assert_eq!(spans(&e), [(0, 99_500), (99_500, 100_000)]);
        e.segments = vec![seg(0, 30_000), seg(40_000, 100_000)];
        e.selected = 1;
        e.nudge_boundary(Edge::Start, 1, W).unwrap(); // fit: 1 s per column
        assert_eq!(e.segments[1].start_ms, 41_000);
        assert_eq!(e.cursor_ms, 41_000);
        e.nudge_boundary(Edge::End, COARSE, W).unwrap();
        assert_eq!(e.segments[1].end_ms, 100_000);
    }

    #[test]
    fn select_moves_the_cursor() {
        let mut e = Editor::new(100_000, vec![seg(0, 30_000), seg(40_000, 100_000)]);
        e.select(5, W);
        assert_eq!((e.selected, e.cursor_ms), (1, 40_000));
        e.set_segments(vec![seg(0, 10_000)]);
        assert_eq!(e.selected, 0);
    }

    #[test]
    fn validity() {
        assert!(valid(&[seg(0, 1_000), seg(1_000, 2_000)], 2_000));
        assert!(!valid(&[seg(0, 1_000), seg(900, 2_000)], 2_000));
        assert!(!valid(&[seg(0, 400)], 2_000));
        assert!(!valid(&[seg(0, 3_000)], 2_000));
        assert!(valid(&[], 0));
    }
}
