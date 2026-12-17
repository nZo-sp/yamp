//! The Recorder deck's cassette (spec 047 D12), drawn in text as seen through the
//! deck's door. Pure: the same inputs give the same lines, so frames are easy to test.
//!
//! Full size is [`WIDTH`] × [`HEIGHT`]: the door frame with its print (`▲ EJECT`, tape
//! type), a glass window over the cassette (label with the session name and accent
//! stripes, two braille reels whose tape packs follow `fraction` — left full at 0, right
//! full at 1 — with hubs that turn while recording, the tape window between them) and,
//! below the glass, the counter and the state lamp. Smaller areas get a
//! [`COMPACT_HEIGHT`]-row door, then a single line.

use std::f32::consts::TAU;
use std::time::Duration;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use yamp_proto::RecorderState;

use super::{fit, fmt_ms};

/// Full cassette size, in cells.
pub const WIDTH: u16 = 60;
pub const HEIGHT: u16 = 13;
/// Compact cassette height and minimum width.
pub const COMPACT_HEIGHT: u16 = 7;
pub const COMPACT_MIN_WIDTH: u16 = 30;
/// Widest compact cassette.
const COMPACT_MAX_WIDTH: u16 = 52;

/// The label when no session is loaded.
pub const BLANK_LABEL: &str = "— blank tape —";

/// Compact hub spoke frames, in turning order.
const SPOKES: [char; 4] = ['│', '╱', '─', '╲'];
/// The compact spoke shown while the tape stands still.
const STILL_SPOKE: char = '╱';
/// Time per compact spoke frame of the empty reel (about 8 fps). The tape runs at a
/// constant speed, so a reel turns slower as its pack grows: pack `n` (0..=3) takes
/// `(n + 2) / 2` times as long.
const SPOKE_STEP: Duration = Duration::from_millis(125);
/// The counter blinks at this half-period while paused.
const BLINK: Duration = Duration::from_millis(500);
/// Cells of the compact tape window.
const WINDOW: usize = 10;
/// Cells inside the full tape window.
const FULL_WINDOW: usize = 8;

/// Full layout: glass inner width, the margin inside it, and the label/reel width.
const GLASS_W: usize = 54;
const MARGIN: usize = 2;
const INNER: usize = GLASS_W - 2 * MARGIN;
/// Braille reel canvas: [`INNER`] cells × 4 rows = 100 × 16 dots.
const DOTS_W: usize = INNER * 2;
const DOTS_H: usize = 16;
/// Reel centres, in dots.
const REEL_X: [f32; 2] = [17.5, DOTS_W as f32 - 18.5];
const REEL_Y: f32 = 7.5;
/// Hub ring (outer radius) and the tape pack radius range, in dots.
const HUB_R: f32 = 3.4;
const PACK_MIN: f32 = 3.8;
const PACK_MAX: f32 = 8.0;
/// Hub speed: radians per second times the pack radius (the tape runs at a constant
/// speed, so a fuller reel turns slower). The empty reel turns about once in 1.5 s.
const SPIN: f32 = 16.0;
/// Hub angle while the tape stands still.
const STILL_ANGLE: f32 = 0.4;

const FRAME: Color = Color::Indexed(245);
const PRINT: Color = Color::Indexed(242);
const GLASS: Color = Color::Indexed(235);
const GLASS_EDGE: Color = Color::Indexed(240);
const COUNTER_BG: Color = Color::Indexed(233);
const TAPE: Color = Color::Indexed(94);
const PACK_EDGE: Color = Color::Indexed(130);
const HUB: Color = Color::Indexed(252);
const SPOKE: Color = Color::Indexed(255);
const STRIPE_TOP: Color = Color::Indexed(208);
const STRIPE_BOTTOM: Color = Color::Indexed(166);
const DIM: Color = Color::Indexed(240);

/// What the cassette shows.
#[derive(Debug, Clone, Copy)]
pub struct Tape<'a> {
    pub state: RecorderState,
    pub elapsed_ms: u64,
    /// Tape used, 0..=1 (elapsed / the recording limit).
    pub fraction: f32,
    /// The session name; `None` → [`BLANK_LABEL`].
    pub label: Option<&'a str>,
}

/// The cassette lines for an area of `width` × `height` cells: the full cassette when it
/// fits, else the compact one, else one label line (nothing when the area is empty). Each
/// line has the cassette's width; the caller centres it.
pub fn draw(width: u16, height: u16, tape: &Tape, t: Duration) -> Vec<Line<'static>> {
    if width >= WIDTH && height >= HEIGHT {
        full(tape, t)
    } else if width >= COMPACT_MIN_WIDTH && height >= COMPACT_HEIGHT {
        compact(width.min(COMPACT_MAX_WIDTH), tape, t)
    } else if width > 0 && height > 0 {
        vec![label_line(usize::from(width), tape, t)]
    } else {
        vec![]
    }
}

/// The compact pack sizes (0..=3) of the left and right reels.
fn pack_sizes(fraction: f32) -> (usize, usize) {
    let f = fraction.clamp(0.0, 1.0);
    let right = (f * 3.0).round() as usize;
    let left = ((1.0 - f) * 3.0).round() as usize;
    (left, right)
}

/// The compact spoke of a reel with pack size `pack` (0..=3) at `t`.
fn spoke(state: RecorderState, t: Duration, pack: usize) -> char {
    if state == RecorderState::Recording {
        let step = SPOKE_STEP.as_millis() * (pack as u128 + 2) / 2;
        let i = t.as_millis() / step;
        SPOKES[(i % SPOKES.len() as u128) as usize]
    } else {
        STILL_SPOKE
    }
}

/// The full reels' tape pack radii (left, right), in dots.
fn pack_radii(fraction: f32) -> (f32, f32) {
    let f = fraction.clamp(0.0, 1.0);
    let r = |fill: f32| PACK_MIN + (PACK_MAX - PACK_MIN) * fill.sqrt();
    (r(1.0 - f), r(f))
}

/// The hub angle of a full reel with pack radius `r` at `t`.
fn hub_angle(state: RecorderState, t: Duration, r: f32) -> f32 {
    if state == RecorderState::Recording {
        (t.as_secs_f32() * SPIN / r) % TAU
    } else {
        STILL_ANGLE
    }
}

/// The counter text and style: hidden every other [`BLINK`] while paused.
fn counter(tape: &Tape, t: Duration) -> Span<'static> {
    let text = fmt_ms(tape.elapsed_ms);
    match tape.state {
        RecorderState::Paused => {
            let on = (t.as_millis() / BLINK.as_millis()).is_multiple_of(2);
            let text = if on { text } else { " ".repeat(text.len()) };
            Span::styled(text, Style::new().fg(Color::Red).bold())
        }
        RecorderState::Recording => Span::styled(text, Style::new().fg(Color::Red).bold()),
        RecorderState::Idle => Span::styled(text, Style::new().fg(Color::White).bold()),
    }
}

/// The state lamp below the glass (the same badges as the panel).
fn lamp(state: RecorderState) -> Span<'static> {
    match state {
        RecorderState::Recording => Span::styled("● REC", Style::new().fg(Color::Red).bold()),
        RecorderState::Paused => Span::styled("⏸ PAUSE", Style::new().fg(Color::Yellow).bold()),
        RecorderState::Idle => Span::styled("■ STOP", Style::new().fg(PRINT)),
    }
}

/// The session name (or the blank label), at most `width` cells.
fn name(width: usize, tape: &Tape) -> Span<'static> {
    match tape.label {
        Some(n) => Span::styled(fit(n, width), Style::new().fg(Color::White).bold()),
        None => Span::styled(fit(BLANK_LABEL, width), Style::new().fg(DIM)),
    }
}

/// `name … counter  A` in exactly `width` cells.
fn label_spans(width: usize, tape: &Tape, t: Duration) -> Vec<Span<'static>> {
    let counter = counter(tape, t);
    let side = "  A";
    let room = width.saturating_sub(counter.width() + side.len() + 1);
    let name = name(room, tape);
    let pad = width.saturating_sub(name.width() + counter.width() + side.len());
    let mut spans = vec![name, Span::raw(" ".repeat(pad)), counter];
    if width >= side.len() + 4 {
        spans.push(Span::styled(side, Style::new().fg(DIM)));
    }
    spans
}

/// The one-line fallback.
fn label_line(width: usize, tape: &Tape, t: Duration) -> Line<'static> {
    let mut spans = label_spans(width.saturating_sub(2), tape, t);
    spans.insert(0, Span::raw(" "));
    spans.push(Span::raw(" "));
    Line::from(spans)
}

fn frame(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(FRAME))
}

fn print(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(PRINT))
}

fn edge(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(GLASS_EDGE))
}

/// `s` behind the glass: its style on the glass background.
fn behind(mut s: Span<'static>) -> Span<'static> {
    s.style = s.style.bg(GLASS);
    s
}

fn glass(s: impl Into<String>, fg: Color) -> Span<'static> {
    Span::styled(s.into(), Style::new().fg(fg).bg(GLASS))
}

/// `▀`/`▄` label stripes, `n` cells.
fn stripe(top: bool, n: usize) -> Span<'static> {
    let (c, color) = if top {
        ('▀', STRIPE_TOP)
    } else {
        ('▄', STRIPE_BOTTOM)
    };
    glass(c.to_string().repeat(n), color)
}

/// `left` and `right` in exactly `width` cells, padded between.
fn spread(width: usize, left: Vec<Span<'static>>, right: Vec<Span<'static>>) -> Vec<Span<'static>> {
    let used: usize = left.iter().chain(&right).map(Span::width).sum();
    let mut v = left;
    v.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    v.extend(right);
    v
}

/// A braille canvas: each dot has a colour and a priority; a cell takes the colour of its
/// highest-priority dot.
struct Dots {
    cells: Vec<(u8, u8, Color)>,
    w: usize,
}

/// Braille bit of dot (`x`, `y`) in its cell (2 × 4).
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

impl Dots {
    fn new(w: usize, h: usize) -> Self {
        Self {
            cells: vec![(0, 0, GLASS); w * h / 8],
            w,
        }
    }

    fn set(&mut self, x: usize, y: usize, prio: u8, color: Color) {
        let cell = &mut self.cells[(y / 4) * (self.w / 2) + x / 2];
        cell.0 |= BITS[y % 4][x % 2];
        if prio >= cell.1 {
            (cell.1, cell.2) = (prio, color);
        }
    }

    /// Cell row `row` as glass spans (blank cells are spaces).
    fn row(&self, row: usize) -> Vec<Span<'static>> {
        let cw = self.w / 2;
        self.cells[row * cw..(row + 1) * cw]
            .iter()
            .map(|&(bits, prio, color)| {
                if bits == 0 {
                    glass(" ", color)
                } else {
                    let c = char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ');
                    let mut s = glass(c.to_string(), color);
                    if prio == 4 {
                        s.style = s.style.add_modifier(Modifier::BOLD);
                    }
                    s
                }
            })
            .collect()
    }
}

/// One reel: tape pack of radius `r` (wound rings, a brighter outer edge), the hub ring
/// and three spokes at `angle`.
fn reel(dots: &mut Dots, cx: f32, cy: f32, r: f32, angle: f32) {
    let spokes: Vec<(f32, f32)> = (0..3)
        .map(|k| {
            let a = angle + k as f32 * TAU / 3.0;
            (a.cos(), a.sin())
        })
        .collect();
    for y in 0..DOTS_H {
        for x in 0..DOTS_W {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let d = dx.hypot(dy);
            if d > r {
                continue;
            }
            if d > HUB_R {
                if r - d < 0.6 {
                    dots.set(x, y, 2, PACK_EDGE);
                } else if ((d * 1.3) as u32).is_multiple_of(2) {
                    dots.set(x, y, 1, TAPE);
                }
            } else if d > HUB_R - 0.8 {
                dots.set(x, y, 3, HUB);
            } else if d > 0.8 {
                let on_spoke = spokes
                    .iter()
                    .any(|&(c, s)| dx * c + dy * s > 0.0 && (dy * c - dx * s).abs() < 0.55);
                if on_spoke {
                    dots.set(x, y, 4, SPOKE);
                }
            }
        }
    }
}

/// The full tape window's 3 rows (frame, tape, frame), [`FULL_WINDOW`] cells inside.
fn full_window(fraction: f32, row: usize) -> Vec<Span<'static>> {
    let bar = "─".repeat(FULL_WINDOW);
    match row {
        0 => vec![glass(format!("┌{bar}┐"), GLASS_EDGE)],
        1 => {
            let used = (fraction.clamp(0.0, 1.0) * FULL_WINDOW as f32).round() as usize;
            vec![
                glass("│", GLASS_EDGE),
                glass("▒".repeat(FULL_WINDOW - used), TAPE),
                glass("░".repeat(used), TAPE),
                glass("│", GLASS_EDGE),
            ]
        }
        _ => vec![glass(format!("└{bar}┘"), GLASS_EDGE)],
    }
}

/// The 4 reel rows: the braille reels, the tape between them along the bottom and the
/// tape window in the middle of the last 3 rows.
fn reel_rows(tape: &Tape, t: Duration) -> Vec<Vec<Span<'static>>> {
    let mut dots = Dots::new(DOTS_W, DOTS_H);
    let (rl, rr) = pack_radii(tape.fraction);
    for x in REEL_X[0] as usize..=REEL_X[1] as usize {
        dots.set(x, DOTS_H - 1, 0, TAPE);
    }
    reel(
        &mut dots,
        REEL_X[0],
        REEL_Y,
        rl,
        hub_angle(tape.state, t, rl),
    );
    reel(
        &mut dots,
        REEL_X[1],
        REEL_Y,
        rr,
        hub_angle(tape.state, t, rr),
    );
    let win_w = FULL_WINDOW + 2;
    let win_x = (INNER - win_w) / 2;
    (0..DOTS_H / 4)
        .map(|row| {
            let mut cells = dots.row(row);
            if row >= 1 {
                cells.splice(win_x..win_x + win_w, []);
                let win = full_window(tape.fraction, row - 1);
                cells.splice(win_x..win_x, win);
            }
            cells
        })
        .collect()
}

fn full(tape: &Tape, t: Duration) -> Vec<Line<'static>> {
    let inner = usize::from(WIDTH) - 2;
    let door = |spans: Vec<Span<'static>>| {
        let mut v = vec![frame("│")];
        v.extend(spans);
        v.push(frame("│"));
        Line::from(v)
    };
    // `│ │` + margin + `content` + margin + `│ │`, the glass between the inner bars.
    let pane = |content: Vec<Span<'static>>| {
        let mut v = vec![frame("│ "), edge("│"), glass(" ".repeat(MARGIN), GLASS)];
        v.extend(content);
        v.extend([glass(" ".repeat(MARGIN), GLASS), edge("│"), frame(" │")]);
        Line::from(v)
    };
    let glass_bar = "─".repeat(GLASS_W);
    let mut lines = vec![
        Line::from(frame(format!("╭{}╮", "─".repeat(inner)))),
        door(spread(
            inner,
            vec![Span::raw("  "), print("▲ EJECT")],
            vec![print("NORMAL · TYPE I"), Span::raw("  ")],
        )),
        Line::from(vec![
            frame("│ "),
            edge(format!("╭{glass_bar}╮")),
            frame(" │"),
        ]),
    ];
    let label = spread(
        INNER,
        vec![behind(name(INNER - 2, tape))],
        vec![glass("A", DIM)],
    );
    let label = label
        .into_iter()
        .map(|s| if s.style.bg.is_none() { behind(s) } else { s })
        .collect();
    lines.push(pane(label));
    lines.push(pane(vec![stripe(true, INNER)]));
    lines.extend(reel_rows(tape, t).into_iter().map(pane));
    lines.push(pane(vec![stripe(false, INNER)]));
    lines.push(Line::from(vec![
        frame("│ "),
        edge(format!("╰{glass_bar}╯")),
        frame(" │"),
    ]));
    lines.push(door(bezel(inner, tape, t, true)));
    lines.push(Line::from(frame(format!("╰{}╯", "─".repeat(inner)))));
    lines
}

/// The row below the glass, `width` cells: `COUNTER` (when `print_name`), the counter in
/// its dark box, and the state lamp on the right.
fn bezel(width: usize, tape: &Tape, t: Duration, print_name: bool) -> Vec<Span<'static>> {
    let mut c = counter(tape, t);
    c.content = format!(" {} ", c.content).into();
    c.style = c.style.bg(COUNTER_BG);
    let mut left = vec![Span::raw("  ")];
    if print_name {
        left.extend([print("COUNTER"), Span::raw(" ")]);
    }
    left.push(c);
    spread(width, left, vec![lamp(tape.state), Span::raw("  ")])
}

/// The compact door, `width` (≥ [`COMPACT_MIN_WIDTH`]) cells wide: the glass (label,
/// stripes, text reels and tape window) and the counter row.
fn compact(width: u16, tape: &Tape, t: Duration) -> Vec<Line<'static>> {
    let w = usize::from(width);
    let inner = w - 2;
    let (l, r) = pack_sizes(tape.fraction);
    let (sl, sr) = (spoke(tape.state, t, l), spoke(tape.state, t, r));
    let side = |s: Vec<Span<'static>>| {
        let mut v = vec![frame("│")];
        v.extend(s);
        v.push(frame("│"));
        Line::from(v)
    };
    let label = spread(
        inner,
        vec![glass(" ", GLASS), behind(name(inner - 4, tape))],
        vec![glass("A ", DIM)],
    )
    .into_iter()
    .map(|s| if s.style.bg.is_none() { behind(s) } else { s })
    .collect();
    // `( ╱ )` + gap + `[` window `]` + gap + `( ╱ )`, centred.
    let hub = |c: char| {
        vec![
            glass("( ", TAPE),
            Span::styled(c.to_string(), Style::new().fg(SPOKE).bg(GLASS).bold()),
            glass(" )", TAPE),
        ]
    };
    let used_w = (tape.fraction.clamp(0.0, 1.0) * WINDOW as f32).round() as usize;
    let used = 5 + 3 + WINDOW + 2 + 3 + 5;
    let left_pad = inner.saturating_sub(used) / 2;
    let mut reels = vec![glass(" ".repeat(left_pad), GLASS)];
    reels.extend(hub(sl));
    reels.extend([
        glass("   [", GLASS_EDGE),
        glass("▒".repeat(WINDOW - used_w), TAPE),
        glass("░".repeat(used_w), TAPE),
        glass("]   ", GLASS_EDGE),
    ]);
    reels.extend(hub(sr));
    reels.push(glass(" ".repeat(inner - used - left_pad), GLASS));
    vec![
        Line::from(frame(format!("╭{}╮", "─".repeat(inner)))),
        side(label),
        side(vec![stripe(true, inner)]),
        side(reels),
        side(vec![stripe(false, inner)]),
        side(bezel(inner, tape, t, inner >= 40)),
        Line::from(frame(format!("╰{}╯", "─".repeat(inner)))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn tape(state: RecorderState, fraction: f32) -> Tape<'static> {
        Tape {
            state,
            elapsed_ms: 4_327_000,
            fraction,
            label: Some("DEEJAY TIME · 17/12"),
        }
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// Cells of the two reel areas (left, right) on the 4 reel rows.
    fn reels(lines: &[Line]) -> (String, String) {
        let rows: Vec<Vec<char>> = lines[5..9]
            .iter()
            .map(|l| text(l).chars().collect())
            .collect();
        let part = |a: usize, b: usize| {
            rows.iter()
                .map(|r| r[a..b].iter().collect::<String>())
                .collect()
        };
        (part(5, 25), part(35, 55))
    }

    #[test]
    fn full_cassette_rows_are_all_sixty_cells() {
        for f in [0.0, 0.3, 0.5, 1.0] {
            for state in [
                RecorderState::Idle,
                RecorderState::Paused,
                RecorderState::Recording,
            ] {
                let lines = draw(80, 20, &tape(state, f), MS(600));
                assert_eq!(lines.len(), usize::from(HEIGHT));
                for l in &lines {
                    assert_eq!(l.width(), usize::from(WIDTH), "{:?}", text(l));
                }
            }
        }
    }

    #[test]
    fn full_cassette_layout() {
        let lines = draw(60, 13, &tape(RecorderState::Recording, 0.3), MS(0));
        let rows: Vec<String> = lines.iter().map(text).collect();
        assert!(rows[1].starts_with("│  ▲ EJECT") && rows[1].ends_with("NORMAL · TYPE I  │"));
        assert_eq!(rows[2], format!("│ ╭{}╮ │", "─".repeat(54)));
        assert!(
            rows[3].starts_with("│ │  DEEJAY TIME · 17/12 "),
            "{}",
            rows[3]
        );
        assert!(rows[3].ends_with("A  │ │"), "{}", rows[3]);
        assert_eq!(rows[4], format!("│ │  {}  │ │", "▀".repeat(50)));
        assert_eq!(
            &rows[6].chars().skip(25).take(10).collect::<String>(),
            "┌────────┐"
        );
        assert!(rows[7].contains("│▒▒▒▒▒▒░░│"), "{}", rows[7]);
        assert_eq!(rows[9], format!("│ │  {}  │ │", "▄".repeat(50)));
        assert!(rows[11].starts_with("│  COUNTER  1:12:07 "), "{}", rows[11]);
        assert!(rows[11].ends_with("● REC  │"), "{}", rows[11]);
        // The glass has its own background; the frame doesn't.
        assert_eq!(lines[6].spans[2].style.bg, Some(GLASS));
        assert_eq!(lines[6].spans[0].style.bg, None);
    }

    #[test]
    fn reels_are_braille_and_packs_follow_the_fraction() {
        let count = |s: &str| {
            s.chars()
                .filter(|&c| c > '\u{2800}' && c <= '\u{28ff}')
                .count()
        };
        let at = |f| reels(&draw(60, 13, &tape(RecorderState::Idle, f), MS(0)));
        let (l0, r0) = at(0.0);
        let (l1, r1) = at(1.0);
        assert!(count(&l0) > count(&r0), "full left reel is the bigger one");
        assert!(count(&r1) > count(&l1));
        assert_eq!(pack_radii(2.0), pack_radii(1.0), "clamped");
        let (a, b) = pack_radii(0.5);
        assert!((a - b).abs() < 1e-6);
        assert!(
            text(&draw(60, 13, &tape(RecorderState::Idle, 0.0), MS(0))[7]).contains("│▒▒▒▒▒▒▒▒│")
        );
        assert!(
            text(&draw(60, 13, &tape(RecorderState::Idle, 1.0), MS(0))[7]).contains("│░░░░░░░░│")
        );
    }

    #[test]
    fn hubs_turn_only_while_recording() {
        let at = |state, ms| reels(&draw(60, 13, &tape(state, 0.5), MS(ms)));
        assert_ne!(
            at(RecorderState::Recording, 0),
            at(RecorderState::Recording, 250)
        );
        for state in [RecorderState::Paused, RecorderState::Idle] {
            assert_eq!(at(state, 0), at(state, 250));
            assert_eq!(at(state, 0), at(state, 1_300));
        }
    }

    #[test]
    fn the_full_reel_turns_slower() {
        let (empty, full) = (PACK_MIN, PACK_MAX);
        let t = MS(200);
        let a = hub_angle(RecorderState::Recording, t, empty);
        let b = hub_angle(RecorderState::Recording, t, full);
        assert!(a > b && b > 0.0);
        assert_eq!(hub_angle(RecorderState::Paused, t, empty), STILL_ANGLE);
    }

    #[test]
    fn counter_blinks_while_paused_and_the_lamp_shows_the_state() {
        let bezel = |state, ms| text(&draw(60, 13, &tape(state, 0.0), MS(ms))[11]);
        assert!(bezel(RecorderState::Paused, 0).contains("1:12:07"));
        assert!(!bezel(RecorderState::Paused, 600).contains("1:12:07"));
        assert_eq!(bezel(RecorderState::Paused, 600).chars().count(), 60);
        assert!(bezel(RecorderState::Paused, 600).contains("⏸ PAUSE"));
        assert!(bezel(RecorderState::Recording, 600).contains("1:12:07"));
        assert!(bezel(RecorderState::Idle, 0).contains("■ STOP"));
        let l = draw(60, 13, &tape(RecorderState::Recording, 0.0), MS(0));
        let counter = l[11]
            .spans
            .iter()
            .find(|s| s.content == " 1:12:07 ")
            .unwrap();
        assert_eq!(counter.style.fg, Some(Color::Red));
        assert_eq!(counter.style.bg, Some(COUNTER_BG));
    }

    #[test]
    fn long_and_missing_labels_fit() {
        let mut t = tape(RecorderState::Idle, 0.0);
        let long = "x".repeat(100);
        t.label = Some(&long);
        let l = draw(60, 13, &t, MS(0));
        assert_eq!(l[3].width(), 60);
        assert!(text(&l[3]).contains("xxxxx A"));
        t.label = None;
        let l = draw(60, 13, &t, MS(0));
        assert!(text(&l[3]).contains(BLANK_LABEL));
    }

    #[test]
    fn smaller_areas_get_the_compact_cassette_then_one_line() {
        let t = tape(RecorderState::Recording, 0.5);
        for (w, h) in [(59, 13), (60, 12), (40, 7), (30, 9)] {
            let lines = draw(w, h, &t, MS(0));
            assert_eq!(lines.len(), usize::from(COMPACT_HEIGHT), "{w}×{h}");
            for l in &lines {
                assert_eq!(
                    l.width(),
                    usize::from(w.min(COMPACT_MAX_WIDTH)),
                    "{:?}",
                    text(l)
                );
            }
            assert!(text(&lines[1]).contains("DEEJAY"));
            assert!(text(&lines[3]).contains("( │ )   [▒▒▒▒▒░░░░░]   ( │ )"));
            assert!(text(&lines[5]).contains("1:12:07") && text(&lines[5]).contains("● REC"));
        }
        let one = draw(29, 13, &t, MS(0));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].width(), 29);
        assert!(text(&one[0]).contains("1:12:07"));
        assert!(draw(0, 5, &t, MS(0)).is_empty());
    }
}
