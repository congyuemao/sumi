//! Sumi stroke input filtering and PaintTool SAI 2 cubic interpolation.
//!
//! The existing contact-only averaging filter is ported from GrazySAI (`crates/paint-core/src/stabilizer.rs`, commit
//! 0dece6f, MIT License, Copyright (c) 2026 grazyping); see
//! THIRD-PARTY-NOTICES.md.
//!
//! - Level N (1–15): the average of the last N raw pen samples, separately
//!   for x, y and pressure. At the start of a stroke the buffer is filled
//!   with N copies of the first sample, so the line is "pulled" out of the
//!   starting point.
//! - S-k (S-1…S-7): two stages — the average of the last 15 samples, then
//!   the average of the last k+1 results of the first stage (also pre-filled).
//! - When the pen lifts, the last raw sample is fed through the filter N more
//!   times (15·(k+1) for S-k), so the line ends exactly where the pen left.
//!
//! Level 0 means no smoothing. SAI 2024 also filters hover and varies its
//! pressure window on contact. This legacy filter does neither.
//! [`Ver1Input`] is SAI's Ver.1 filter (修正方式 Ver.1), which runs over hover
//! packets too and so needs the window's raw pen packets around each stroke.

use std::collections::VecDeque;
use std::fmt;
use std::str::FromStr;

use crate::brush::StrokePoint;

/// Smoothing level as labelled in SAI's "Stabilizer" list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    /// 0–15.
    Plain(u8),
    /// S-1…S-7.
    S(u8),
}

impl Default for Level {
    fn default() -> Self {
        Level::Plain(3)
    }
}

impl Level {
    /// Every entry of the list: 0…15, then S-1…S-7.
    pub fn all() -> Vec<Level> {
        (0..=15)
            .map(Level::Plain)
            .chain((1..=7).map(Level::S))
            .collect()
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Level::Plain(n) => write!(f, "{n}"),
            Level::S(k) => write!(f, "S-{k}"),
        }
    }
}

impl FromStr for Level {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let bad = || format!("stabilizer level must be 0..=15 or S-1..=S-7, got {s:?}");
        if let Some(k) = s.strip_prefix("S-").or_else(|| s.strip_prefix("s-")) {
            let k: u8 = k.parse().map_err(|_| bad())?;
            return if (1..=7).contains(&k) {
                Ok(Level::S(k))
            } else {
                Err(bad())
            };
        }
        let n: u8 = s.parse().map_err(|_| bad())?;
        if n <= 15 {
            Ok(Level::Plain(n))
        } else {
            Err(bad())
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Avg {
    x: f32,
    y: f32,
    p: f32,
    tip_angle: Option<f32>,
}

/// The last `len` values and their mean.
struct Ring {
    len: usize,
    buf: VecDeque<Avg>,
}

impl Ring {
    fn new(len: usize) -> Ring {
        Ring {
            len: len.max(1),
            buf: VecDeque::new(),
        }
    }

    fn fill(&mut self, v: Avg) {
        self.buf = std::iter::repeat_n(v, self.len).collect();
    }

    fn push(&mut self, v: Avg) -> Avg {
        self.buf.push_back(v);
        while self.buf.len() > self.len {
            self.buf.pop_front();
        }
        let n = self.buf.len() as f32;
        let mut s = Avg::default();
        for a in &self.buf {
            s.x += a.x;
            s.y += a.y;
            s.p += a.p;
        }
        // Unwrap successive readings backwards from the newest packet.
        // A missing reading ends the run. Old logs have no angle to average.
        let tip_angle = v.tip_angle.map(|latest| {
            let mut previous = latest;
            let mut offset = 0.0;
            let mut sum = 0.0;
            let mut count = 1;
            for a in self.buf.iter().rev().skip(1).map_while(|a| a.tip_angle) {
                offset += crate::brush::angle_delta(previous, a);
                sum += offset;
                previous = a;
                count += 1;
            }
            if sum == 0.0 {
                latest
            } else {
                (latest % 360.0 + sum / count as f32).rem_euclid(360.0)
            }
        });
        Avg {
            x: s.x / n,
            y: s.y / n,
            p: s.p / n,
            tip_angle,
        }
    }
}

pub struct Stabilizer {
    first: Ring,
    second: Option<Ring>,
    flush: usize,
    last: Option<StrokePoint>,
}

impl Stabilizer {
    pub fn new(level: Level) -> Self {
        match level {
            Level::Plain(n) => {
                let n = usize::from(n.min(15)).max(1);
                Self {
                    first: Ring::new(n),
                    second: None,
                    flush: if n > 1 { n } else { 0 },
                    last: None,
                }
            }
            Level::S(k) => {
                let k = usize::from(k.clamp(1, 7)) + 1;
                Self {
                    first: Ring::new(15),
                    second: Some(Ring::new(k)),
                    flush: 15 * k,
                    last: None,
                }
            }
        }
    }

    /// Take a raw sample, return the smoothed one.
    pub fn push(&mut self, p: StrokePoint) -> StrokePoint {
        let v = Avg {
            x: p.x,
            y: p.y,
            p: p.pressure,
            tip_angle: p.tip_angle,
        };
        if self.last.is_none() {
            self.first.fill(v);
            if let Some(s) = self.second.as_mut() {
                s.fill(v);
            }
        }
        self.last = Some(p);
        let mut a = self.first.push(v);
        if let Some(s) = self.second.as_mut() {
            a = s.push(a);
        }
        StrokePoint {
            x: a.x,
            y: a.y,
            pressure: a.p,
            tip_angle: a.tip_angle,
        }
    }

    /// The pen lifted: run the last sample through until the line reaches it.
    pub fn finish(&mut self) -> Vec<StrokePoint> {
        let Some(last) = self.last.take() else {
            return Vec::new();
        };
        let v = Avg {
            x: last.x,
            y: last.y,
            p: last.pressure,
            tip_angle: last.tip_angle,
        };
        let mut out = Vec::with_capacity(self.flush);
        for _ in 0..self.flush {
            let mut a = self.first.push(v);
            if let Some(s) = self.second.as_mut() {
                a = s.push(a);
            }
            out.push(StrokePoint {
                x: a.x,
                y: a.y,
                pressure: a.p,
                tip_angle: a.tip_angle,
            });
        }
        out
    }
}

/// Input conditioning before the real-time preview and command recording.
/// Commands store the resulting samples so replay does not run either filter again.
pub struct StrokeInput {
    stabilizer: Stabilizer,
    curve: Option<InputCurve>,
}

impl StrokeInput {
    pub fn new(level: Level, curve: bool) -> Self {
        Self {
            stabilizer: Stabilizer::new(level),
            // No Bézier interpolation (`bzintf`) at display level 0 (stored code 1).
            curve: (curve && level != Level::Plain(0)).then(InputCurve::default),
        }
    }

    pub fn push(&mut self, point: StrokePoint) -> impl Iterator<Item = StrokePoint> + use<> {
        let point = self.stabilizer.push(point);
        let mut points = Vec::new();
        let single = if let Some(curve) = &mut self.curve {
            curve.push(point, &mut points);
            None
        } else {
            Some(point)
        };
        single.into_iter().chain(points)
    }

    pub fn finish(&mut self) -> Vec<StrokePoint> {
        let tail = self.stabilizer.finish();
        let Some(curve) = &mut self.curve else {
            return tail;
        };
        let mut points = Vec::new();
        for point in tail {
            curve.push(point, &mut points);
        }
        if let Some(last) = curve.end {
            curve.push(last, &mut points);
        }
        *curve = InputCurve::default();
        points
    }
}

type Position = [f64; 2];

fn position(p: StrokePoint) -> Position {
    [f64::from(p.x), f64::from(p.y)]
}

fn distance(a: Position, b: Position) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

#[derive(Default)]
struct InputCurve {
    start: Option<StrokePoint>,
    end: Option<StrokePoint>,
    outgoing: Position,
    chords: Vec<(Position, f64)>,
}

impl InputCurve {
    fn push(&mut self, next: StrokePoint, points: &mut Vec<StrokePoint>) {
        let Some(start) = self.start else {
            self.start = Some(next);
            self.outgoing = position(next);
            points.push(next);
            return;
        };
        let Some(end) = self.end.replace(next) else {
            return;
        };
        let (a, b, c) = (position(start), position(end), position(next));
        let ab = distance(a, b);
        let bc = distance(b, c);
        let mut incoming = b;
        let mut outgoing = b;
        // Collapse both handles onto the point if either neighbour coincides with it.
        if ab > f64::from(f32::EPSILON) && bc > f64::from(f32::EPSILON) {
            for axis in 0..2 {
                let tangent =
                    0.7 * ((b[axis] - a[axis]) * bc + (c[axis] - b[axis]) * ab) / (ab + bc).powi(2);
                incoming[axis] -= ab * tangent;
                outgoing[axis] += bc * tangent;
            }
        }
        self.chords.clear();
        let mut length = 0.0;
        subdivide([a, self.outgoing, incoming, b], 16, &mut |point, chord| {
            length += chord;
            self.chords.push((point, length));
        });
        // Interpolate channels by cumulative chord length.
        // Sumi carries raw pressure at this stage. Keep the exact endpoint.
        self.chords.pop();
        for &(point, travelled) in &self.chords {
            let t = (travelled / length) as f32;
            points.push(StrokePoint {
                x: point[0] as f32,
                y: point[1] as f32,
                pressure: start.pressure + (end.pressure - start.pressure) * t,
                tip_angle: start.tip_angle_at(end, t),
            });
        }
        points.push(end);
        self.start = Some(end);
        self.outgoing = outgoing;
    }
}

fn subdivide(control: [Position; 4], depth: u8, emit: &mut impl FnMut(Position, f64)) {
    let [a, b, c, d] = control;
    let wide = (0..2)
        .any(|i| a[i].max(b[i]).max(c[i]).max(d[i]) - a[i].min(b[i]).min(c[i]).min(d[i]) > 1.0);
    if depth > 0 && wide {
        // Use the bounding box to stop de Casteljau subdivision. SAI 2 splits at 0.5
        // when measuring length. The split used for drawing is unconfirmed.
        let mid = |p: Position, q: Position| [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
        let ab = mid(a, b);
        let bc = mid(b, c);
        let cd = mid(c, d);
        let abc = mid(ab, bc);
        let bcd = mid(bc, cd);
        let center = mid(abc, bcd);
        subdivide([a, ab, abc, center], depth - 1, emit);
        subdivide([center, bcd, cd, d], depth - 1, emit);
    } else {
        emit(d, distance(a, d));
    }
}

/// SAI 2 reads the tool's 修正方式 (`tfmode`) when the tool or setting changes.
/// Values 1 and 3 select the normal filter, and 2 selects Ver.1. Other values
/// inherit the global compatibility setting that gives strokes at stabilizer
/// levels 1–15 the Ver.1 taper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StabilizerMode {
    #[default]
    Inherit,
    Normal,
    Ver1,
}

impl StabilizerMode {
    pub fn is_inherited(&self) -> bool {
        *self == Self::Inherit
    }

    /// The mode for SAI's stored `tfmode` value.
    pub fn from_sai(code: u32) -> Self {
        match code {
            1 | 3 => StabilizerMode::Normal,
            2 => StabilizerMode::Ver1,
            _ => StabilizerMode::Inherit,
        }
    }

    /// Whether the Ver.1 filter applies, `global` being the compatibility
    /// setting.
    pub fn is_ver1(self, global: bool) -> bool {
        match self {
            StabilizerMode::Inherit => global,
            StabilizerMode::Normal => false,
            StabilizerMode::Ver1 => true,
        }
    }
}

/// SAI 2 keeps at most 32 input packets per ring.
const RING: usize = 32;

/// What one input packet did to a [`Ver1Input`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ver1Packet {
    /// The filtered point when the packet belongs to the stroke.
    pub point: Option<StrokePoint>,
    /// The stroke ended with this packet.
    pub ended: bool,
}

/// SAI 2's Ver.1 input filter (修正方式 Ver.1) for display levels 1–15.
///
/// Unlike the normal filter, hover and contact both use a window of
/// N = level + 1, so one moving average covers every packet across strokes.
///
/// - Push the new packet, then average x and y over the last N packets and
///   pressure over the last N + D. Count only packets present (at most 32).
///   D counts down to 0. Changing the filter strengths clears the rings.
/// - A pen keeps the rings on contact. Its stroke starts at the current filtered
///   packet, so the zero-pressure hover packets give the entry its taper.
/// - After the button lifts, a pen keeps capture and adds packets to the stroke
///   until the filtered pressure reaches exactly 0. The exit follows the pen's
///   movement after the lift. A mouse restarts the rings on contact with N
///   positions, N + N pressures and D = N. Its stroke ends at the lift.
///
/// Display level 0 and S-1…S-7 have unequal strengths or N = 1, so Ver.1
/// does not apply there ([`Ver1Input::new`] returns `None`). SAI 2 delivers
/// the last packet once more at the end. Sumi skips that duplicate because it
/// adds nothing to a raster stroke.
pub struct Ver1Input {
    n: usize,
    pen: bool,
    rings: [VecDeque<f64>; 3],
    extra: usize,
    last: Option<StrokePoint>,
    drawing: bool,
    lifted: bool,
}

impl Ver1Input {
    /// The filter for `level`, `pen` for a real tablet pen (else a mouse).
    pub fn new(level: Level, pen: bool) -> Option<Self> {
        let Level::Plain(shown) = level else {
            return None;
        };
        (1..=15).contains(&shown).then(|| Ver1Input {
            n: usize::from(shown) + 1,
            pen,
            rings: Default::default(),
            extra: 0,
            last: None,
            drawing: false,
            lifted: false,
        })
    }

    /// Whether a stroke is in progress (including the tail after the lift).
    pub fn drawing(&self) -> bool {
        self.drawing
    }

    /// When the pen leaves the tablet's range or the tool changes, clear the
    /// rings and end any stroke in progress, as in SAI 2.
    pub fn reset(&mut self) {
        self.rings = Default::default();
        self.last = None;
        self.drawing = false;
        self.lifted = false;
    }

    /// One raw input packet, hovering or touching.
    pub fn packet(&mut self, raw: StrokePoint) -> Ver1Packet {
        let f = self.filter(raw);
        if !self.drawing {
            return Ver1Packet {
                point: None,
                ended: false,
            };
        }
        // After delivering the packet, release capture if the button is up
        // and the filtered pressure is exactly zero.
        let ended = self.lifted && f.pressure == 0.0;
        if ended {
            self.drawing = false;
            self.lifted = false;
        }
        Ver1Packet {
            point: Some(f),
            ended,
        }
    }

    /// The button went down at raw packet `raw`; returns the stroke's first
    /// point. A pen starts at the current filtered packet (the filter runs on
    /// `raw` only when there is none yet); a mouse restarts the rings.
    pub fn press(&mut self, raw: StrokePoint) -> StrokePoint {
        self.drawing = true;
        self.lifted = false;
        if self.pen {
            return match self.last {
                Some(f) => f,
                None => self.filter(raw),
            };
        }
        // Seed the pressure history with the mouse packet's own pressure.
        let n = self.n;
        self.rings[0] = std::iter::repeat_n(f64::from(raw.x), n).collect();
        self.rings[1] = std::iter::repeat_n(f64::from(raw.y), n).collect();
        self.rings[2] = std::iter::repeat_n(f64::from(raw.pressure), 2 * n).collect();
        self.extra = n;
        self.last = Some(raw);
        raw
    }

    /// The button went up. Returns whether the stroke ended now (a mouse); a
    /// pen goes on through [`Self::packet`].
    pub fn release(&mut self) -> bool {
        if !self.drawing {
            return false;
        }
        if self.pen {
            self.lifted = true;
            return false;
        }
        self.drawing = false;
        true
    }

    fn filter(&mut self, raw: StrokePoint) -> StrokePoint {
        let values = [raw.x, raw.y, raw.pressure].map(f64::from);
        for (ring, v) in self.rings.iter_mut().zip(values) {
            ring.push_back(v);
            if ring.len() > RING {
                ring.pop_front();
            }
        }
        // Average the newest `window` values (1 to 32), summing newest first
        // and dividing by the number of values present.
        let mean = |ring: &VecDeque<f64>, window: usize| {
            let take = window.clamp(1, RING).min(ring.len());
            ring.iter().rev().take(take).sum::<f64>() / take as f64
        };
        let f = StrokePoint {
            x: mean(&self.rings[0], self.n) as f32,
            y: mean(&self.rings[1], self.n) as f32,
            pressure: mean(&self.rings[2], self.n + self.extra) as f32,
            // Average position and pressure, and copy orientation from the newest packet.
            tip_angle: raw.tip_angle,
        };
        self.extra = self.extra.saturating_sub(1);
        self.last = Some(f);
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(x: f32, pressure: f32) -> StrokePoint {
        StrokePoint {
            x,
            y: 0.0,
            pressure,
            tip_angle: None,
        }
    }

    #[test]
    fn stabilizer_modes_follow_sai_codes() {
        assert_eq!(StabilizerMode::from_sai(0), StabilizerMode::Inherit);
        assert_eq!(StabilizerMode::from_sai(1), StabilizerMode::Normal);
        assert_eq!(StabilizerMode::from_sai(2), StabilizerMode::Ver1);
        assert_eq!(StabilizerMode::from_sai(3), StabilizerMode::Normal);
        assert_eq!(StabilizerMode::from_sai(7), StabilizerMode::Inherit);
        assert!(StabilizerMode::Inherit.is_ver1(true));
        assert!(!StabilizerMode::Inherit.is_ver1(false));
        assert!(!StabilizerMode::Normal.is_ver1(true));
        assert!(StabilizerMode::Ver1.is_ver1(false));
    }

    #[test]
    fn ver1_does_not_apply_to_level_zero_or_s_levels() {
        assert!(Ver1Input::new(Level::Plain(0), true).is_none());
        assert!(Ver1Input::new(Level::S(1), true).is_none());
        assert!(Ver1Input::new(Level::Plain(1), true).is_some());
        assert!(Ver1Input::new(Level::Plain(15), true).is_some());
    }

    /// A hand-worked case: display 2 (N = 3),
    /// empty rings, D = 0; x 0, 3, …, 24; pressure 0, 0, 0, 0.6, 0.9, 0.6,
    /// 0, 0, 0; button down after the 3rd packet, up after the 6th.
    #[test]
    fn ver1_pen_runs_the_average_through_hover_and_past_the_lift() {
        let mut f = Ver1Input::new(Level::Plain(2), true).unwrap();
        let pressures = [0.0, 0.0, 0.0, 0.6, 0.9, 0.6, 0.0, 0.0, 0.0];
        let xs: Vec<f32> = (0..9).map(|i| 3.0 * i as f32).collect();
        for i in 0..3 {
            assert_eq!(f.packet(raw(xs[i], pressures[i])).point, None);
        }
        // the stroke starts at the 3rd filtered packet: x = (0 + 3 + 6) / 3
        let start = f.press(raw(xs[2], 0.0));
        assert_eq!((start.x, start.pressure), (3.0, 0.0));
        let want = [
            (6.0, 0.2),
            (9.0, 0.5),
            (12.0, 0.7),
            (15.0, 0.5),
            (18.0, 0.2),
            (21.0, 0.0),
        ];
        for (k, &(x, p)) in want.iter().enumerate() {
            let i = k + 3;
            if i == 6 {
                assert!(!f.release(), "a pen goes on after the lift");
            }
            let out = f.packet(raw(xs[i], pressures[i]));
            let point = out.point.expect("part of the stroke");
            assert!((point.x - x).abs() < 1e-5, "packet {i}: {point:?}");
            assert!((point.pressure - p).abs() < 1e-6, "packet {i}: {point:?}");
            // only the exactly zero filtered pressure after the lift ends it
            assert_eq!(out.ended, i == 8, "packet {i}");
        }
        assert_eq!(f.packet(raw(27.0, 0.0)).point, None);
        assert!(!f.drawing());
    }

    #[test]
    fn ver1_pressure_window_counts_down_after_a_mouse_restart() {
        // a mouse restarts the rings: N positions, 2N pressures, D = N
        let mut f = Ver1Input::new(Level::Plain(1), false).unwrap();
        let start = f.press(raw(10.0, 1.0));
        assert_eq!(start, raw(10.0, 1.0));
        // N = 2: x over 2, pressure over 2 + 2 = 4 packets, then 3, then 2
        let a = f.packet(raw(12.0, 0.0)).point.unwrap();
        assert_eq!((a.x, a.pressure), (11.0, 0.75));
        let b = f.packet(raw(14.0, 0.0)).point.unwrap();
        assert_eq!((b.x, b.pressure), (13.0, 1.0 / 3.0));
        let c = f.packet(raw(16.0, 0.0)).point.unwrap();
        assert_eq!((c.x, c.pressure), (15.0, 0.0));
        // a mouse ends at the lift, with no tail
        assert!(f.release());
        assert_eq!(f.packet(raw(18.0, 0.0)).point, None);
    }

    #[test]
    fn ver1_rings_hold_at_most_32_packets() {
        let mut f = Ver1Input::new(Level::Plain(15), true).unwrap();
        for i in 0..40 {
            f.packet(raw(i as f32, 0.0));
        }
        // N = 16: x averages packets 24..=39
        let start = f.press(raw(39.0, 0.0));
        assert_eq!(start.x, (24..40).sum::<i32>() as f32 / 16.0);
        assert_eq!(f.rings[0].len(), RING);
    }

    fn pt(x: f32) -> StrokePoint {
        StrokePoint {
            x,
            y: 0.0,
            pressure: 1.0,
            tip_angle: None,
        }
    }

    #[test]
    fn tip_angles_cross_zero_in_rings_curves_and_tail() {
        let at = |x, angle| StrokePoint {
            tip_angle: Some(angle),
            ..pt(x)
        };
        let mut ring = Stabilizer::new(Level::Plain(2));
        assert_eq!(ring.push(at(0., 350.)).tip_angle, Some(350.));
        assert_eq!(ring.push(at(16., 10.)).tip_angle, Some(0.));
        assert_eq!(ring.finish().last().unwrap().tip_angle, Some(10.));
        let mut two_stage = Stabilizer::new(Level::S(2));
        two_stage.push(at(0., 10.));
        let p = two_stage.push(at(16., 350.));
        assert!((p.tip_angle.unwrap() - (10. - 20. / 15. / 3.)).abs() < 0.001);
        assert_eq!(two_stage.finish().last().unwrap().tip_angle, Some(350.));

        let mut curve = StrokeInput::new(Level::Plain(1), true);
        let points: Vec<_> = [at(0., 350.), at(16., 10.), at(32., 350.)]
            .into_iter()
            .flat_map(|p| curve.push(p))
            .collect();
        assert!(points.len() > 8);
        for p in points.into_iter().chain(curve.finish()) {
            let expected = 350. + 20. * (1. - (p.x - 16.).abs() / 16.);
            assert!(crate::brush::angle_delta(expected, p.tip_angle.unwrap()).abs() < 0.001);
        }
        let mut ver1 = Ver1Input::new(Level::Plain(2), true).unwrap();
        ver1.press(at(0., 350.));
        assert_eq!(
            ver1.packet(at(16., 10.)).point.unwrap().tip_angle,
            Some(10.)
        );
    }

    #[test]
    fn curve_through_corner_preserves_endpoints_pressure_and_legacy_pixels() {
        use crate::{Document, ToolKind, stroke};
        let raw = [
            StrokePoint {
                x: 8.,
                y: 20.,
                pressure: 0.2,
                tip_angle: None,
            },
            StrokePoint {
                x: 48.,
                y: 20.,
                pressure: 0.5,
                tip_angle: None,
            },
            StrokePoint {
                x: 48.,
                y: 60.,
                pressure: 1.0,
                tip_angle: None,
            },
        ];
        let sample = |level, curve| {
            let mut input = StrokeInput::new(level, curve);
            let mut samples: Vec<_> = raw.iter().flat_map(|&p| input.push(p)).collect();
            samples.extend(input.finish());
            samples
        };
        let straight = sample(Level::Plain(1), false);
        assert_eq!(straight, raw);
        assert_eq!(sample(Level::Plain(0), true), raw);
        let curved = sample(Level::Plain(1), true);
        assert_eq!(curved.first(), raw.first());
        assert_eq!(curved.last(), raw.last());
        assert!(curved.contains(&raw[1]));
        assert!(curved.iter().any(|p| p.y < 19.5));
        assert!(curved.windows(2).all(|w| w[1].pressure >= w[0].pressure
            && (w[1].x - w[0].x).abs() <= 1.001
            && (w[1].y - w[0].y).abs() <= 1.001));
        let doc = Document::new(64, 64, None).unwrap();
        let pixels = |points: &[StrokePoint]| {
            let brush = ToolKind::PixelPen.preset();
            stroke::render(&doc.layers[0], &brush, points, 64, 64).unwrap()[&(0, 0)]
                .raw()
                .to_vec()
        };
        assert_eq!(pixels(&straight), pixels(&raw));
        assert_ne!(pixels(&curved), pixels(&raw));
        let mut dot = StrokeInput::new(Level::Plain(1), true);
        assert_eq!(dot.push(raw[0]).collect::<Vec<_>>(), [raw[0]]);
        assert!(dot.finish().is_empty());
    }

    #[test]
    fn level_zero_and_one_pass_points_through() {
        for level in [Level::Plain(0), Level::Plain(1)] {
            let mut s = Stabilizer::new(level);
            assert_eq!(s.push(pt(5.0)), pt(5.0));
            assert_eq!(s.push(pt(9.0)), pt(9.0));
            assert!(s.finish().is_empty());
        }
    }

    #[test]
    fn level_n_averages_and_starts_from_the_first_point() {
        let mut s = Stabilizer::new(Level::Plain(4));
        assert_eq!(s.push(pt(0.0)).x, 0.0);
        // buffer was pre-filled with 0s: (0+0+0+8)/4
        assert_eq!(s.push(pt(8.0)).x, 2.0);
        assert_eq!(s.push(pt(8.0)).x, 4.0);
    }

    #[test]
    fn finish_reaches_the_lift_point() {
        for level in [Level::Plain(7), Level::S(3)] {
            let mut s = Stabilizer::new(level);
            for i in 0..30 {
                s.push(pt(i as f32 * 10.0));
            }
            let tail = s.finish();
            let end = tail.last().unwrap().x;
            assert!((end - 290.0).abs() < 1e-3, "{level}: ended at {end}");
        }
    }

    #[test]
    fn s_levels_smooth_more_than_plain_15() {
        let run = |level| {
            let mut s = Stabilizer::new(level);
            s.push(pt(0.0));
            s.push(pt(100.0)).x
        };
        assert!(run(Level::S(7)) < run(Level::Plain(15)));
    }

    #[test]
    fn labels_round_trip() {
        for l in Level::all() {
            assert_eq!(l.to_string().parse::<Level>(), Ok(l));
        }
        assert_eq!(Level::all().len(), 23);
        assert!("16".parse::<Level>().is_err());
        assert!("S-8".parse::<Level>().is_err());
    }
}
