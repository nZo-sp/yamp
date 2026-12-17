//! The edited EQ curve's frequency response (spec 040), drawn as a line over the EQ
//! view's spectrum. The filter formulas mirror the daemon's EQ node (`yamp-audio`
//! `eq.rs`, RBJ Audio EQ Cookbook): keep them in sync.

use std::f64::consts::PI;

use yamp_proto::{EQ_BAND_FREQS, EqBandType, EqCurve};

/// Sample rate the response is computed at.
const RATE: f64 = 48_000.0;

/// The spectrum's log frequency axis: `AXIS_MIN_HZ` at the left edge,
/// `AXIS_MIN_HZ × AXIS_SPAN` (16 kHz) at the right one.
pub const AXIS_MIN_HZ: f32 = 40.0;
pub const AXIS_SPAN: f32 = 400.0;
/// The line's dB range: +`MAX_DB` on the top dot row, −`MAX_DB` on the bottom one.
const MAX_DB: f32 = 12.0;
/// Braille bits by dot row (top first) and dot column (U+2800 + bits).
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// The response of `curve` as a braille line over `width` × `height` cells: braille bits
/// per cell, top row first (0 = no dot). One point per dot column (two per cell) on the
/// log axis (a band centre inside a column counts too), ±[`MAX_DB`] linear and clamped;
/// each point joins the previous one with a vertical run so steep slopes stay continuous.
pub fn line(curve: &EqCurve, width: u16, height: u16) -> Vec<Vec<u8>> {
    let mut cells = vec![vec![0u8; usize::from(width)]; usize::from(height)];
    let cols = usize::from(width) * 2;
    let rows = usize::from(height) * 4;
    if cols == 0 || rows == 0 {
        return cells;
    }
    let bottom = (rows - 1) as f32;
    let zero = (rows / 2) as f32;
    let dot_db = 2.0 * MAX_DB / bottom;
    let mut prev: Option<usize> = None;
    for x in 0..cols {
        let hz = |t: f32| AXIS_MIN_HZ * AXIS_SPAN.powf(t / cols as f32);
        let (lo, hi) = (hz(x as f32), hz(x as f32 + 1.0));
        // The column's centre, plus any band centre inside the column (a narrow peak can
        // be thinner than a column); the value furthest from 0 dB wins.
        let db = std::iter::once(hz(x as f32 + 0.5))
            .chain(EQ_BAND_FREQS.into_iter().filter(|f| (lo..hi).contains(f)))
            .map(|f| curve_db(curve, f))
            .fold(0.0f32, |m, d| if d.abs() > m.abs() { d } else { m })
            .clamp(-MAX_DB, MAX_DB);
        // 0 dB sits exactly on dot row `zero`, so a flat stretch with tiny leftover gains
        // stays on one row.
        let y = (zero - (db / dot_db).round()).clamp(0.0, bottom) as usize;
        let (from, to) = prev.map_or((y, y), |p| (p.min(y), p.max(y)));
        for yy in from..=to {
            cells[yy / 4][x / 2] |= BITS[yy % 4][x % 2];
        }
        prev = Some(y);
    }
    cells
}

/// Response of `curve` at `hz`, dB: the 10 bands plus the preamp (no loudness contour,
/// no automatic headroom).
pub fn curve_db(curve: &EqCurve, hz: f32) -> f32 {
    let bands: f64 = curve
        .bands
        .iter()
        .zip(EQ_BAND_FREQS)
        .filter(|(b, _)| b.gain_db != 0.0)
        .map(|(b, f0)| {
            band_db(
                b.kind,
                f64::from(f0),
                f64::from(b.gain_db),
                f64::from(b.q),
                f64::from(hz),
            )
        })
        .sum();
    (bands + f64::from(curve.preamp_db)) as f32
}

/// Magnitude in dB at `hz` of one RBJ biquad.
fn band_db(kind: EqBandType, f0: f64, gain_db: f64, q: f64, hz: f64) -> f64 {
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * f0 / RATE;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / (2.0 * q);
    let (b0, b1, b2, a0, a1, a2) = match kind {
        EqBandType::Peaking => (
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        ),
        EqBandType::LowShelf => {
            let k = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - k),
                (a + 1.0) + (a - 1.0) * cos + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - k,
            )
        }
        EqBandType::HighShelf => {
            let k = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
                (a + 1.0) - (a - 1.0) * cos + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - k,
            )
        }
    };
    // H(e^{jw}) = (b0 + b1 z^-1 + b2 z^-2) / (a0 + a1 z^-1 + a2 z^-2), z^-1 = e^{-jw}.
    let w = 2.0 * PI * hz / RATE;
    let (c1, s1) = (w.cos(), -w.sin());
    let (c2, s2) = ((2.0 * w).cos(), -(2.0 * w).sin());
    let num = (b0 + b1 * c1 + b2 * c2, b1 * s1 + b2 * s2);
    let den = (a0 + a1 * c1 + a2 * c2, a1 * s1 + a2 * s2);
    10.0 * ((num.0 * num.0 + num.1 * num.1) / (den.0 * den.0 + den.1 * den.1)).log10()
}

#[cfg(test)]
mod tests {
    use super::*;
    use yamp_proto::EqBand;

    fn one(i: usize, kind: EqBandType, gain_db: f32, q: f32) -> EqCurve {
        let mut c = EqCurve::default();
        c.bands[i] = EqBand { kind, gain_db, q };
        c
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn flat_curve_is_zero_and_preamp_offsets() {
        let mut c = one(0, EqBandType::Peaking, 0.0, 1.41);
        for hz in [40.0, 1000.0, 16_000.0] {
            assert_eq!(curve_db(&c, hz), 0.0);
        }
        c.preamp_db = -3.5;
        assert!(near(curve_db(&c, 500.0), -3.5));
    }

    #[test]
    fn peaking_hits_its_gain_at_the_centre_and_q_sets_the_width() {
        let narrow = one(5, EqBandType::Peaking, 9.0, 4.0);
        let wide = one(5, EqBandType::Peaking, 9.0, 0.5);
        assert!(near(curve_db(&narrow, 1000.0), 9.0));
        assert!(near(curve_db(&wide, 1000.0), 9.0));
        // An octave away the wide band still lifts a lot, the narrow one barely.
        assert!(curve_db(&wide, 2000.0) > 5.0);
        assert!(curve_db(&narrow, 2000.0) < 1.0);
        let cut = one(5, EqBandType::Peaking, -6.0, 1.41);
        assert!(near(curve_db(&cut, 1000.0), -6.0));
    }

    #[test]
    fn shelves_reach_their_gain_on_their_side() {
        let low = one(3, EqBandType::LowShelf, 6.0, 0.7);
        assert!(near(curve_db(&low, 20.0), 6.0));
        assert!(curve_db(&low, 8000.0).abs() < 0.1);
        let high = one(7, EqBandType::HighShelf, -5.0, 0.7);
        assert!(near(curve_db(&high, 20_000.0), -5.0));
        assert!(curve_db(&high, 200.0).abs() < 0.1);
    }

    /// Dot rows set in each dot column, top first.
    fn points(cells: &[Vec<u8>]) -> Vec<Vec<usize>> {
        let cols = cells.first().map_or(0, Vec::len) * 2;
        (0..cols)
            .map(|x| {
                (0..cells.len() * 4)
                    .filter(|&y| cells[y / 4][x / 2] & BITS[y % 4][x % 2] != 0)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn flat_curve_is_one_row_in_the_middle() {
        let flat = EqCurve::default();
        // 3 rows = 12 dot rows: 0 dB on dot row 12 / 2 = 6.
        let pts = points(&line(&flat, 8, 3));
        assert_eq!(pts.len(), 16);
        assert!(pts.iter().all(|p| p == &[6]));
        assert!(line(&flat, 0, 3).iter().all(Vec::is_empty));
        assert!(line(&flat, 8, 0).is_empty());
    }

    #[test]
    fn out_of_range_values_clamp_to_the_edges() {
        let mut up = one(5, EqBandType::Peaking, 12.0, 1.41);
        up.preamp_db = 12.0;
        let pts = points(&line(&up, 8, 2));
        assert!(pts.iter().all(|p| p.contains(&0)), "{pts:?}");
        let down = EqCurve {
            preamp_db: -20.0,
            ..EqCurve::default()
        };
        let pts = points(&line(&down, 8, 2));
        assert!(pts.iter().all(|p| p == &[7]));
    }

    #[test]
    fn steep_slopes_stay_continuous() {
        let peak = one(5, EqBandType::Peaking, 12.0, 8.0);
        let pts = points(&line(&peak, 40, 4));
        // Every column is one unbroken run that touches the previous column's run.
        for p in &pts {
            assert!(p.windows(2).all(|r| r[1] == r[0] + 1), "{p:?}");
        }
        for w in pts.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            let gap = |x: &[usize], y: &[usize]| y[0].saturating_sub(*x.last().unwrap());
            assert!(gap(a, b) <= 1 && gap(b, a) <= 1, "{a:?} {b:?}");
        }
        // The peak reaches the top half, the ends sit at 0 dB.
        assert!(pts.iter().any(|p| p.contains(&0) || p.contains(&1)));
        // 16 dot rows: 0 dB on dot row 8.
        assert_eq!(pts[0], [8]);
    }
}
