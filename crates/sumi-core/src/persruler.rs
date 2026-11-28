//! Editable SAI perspective rulers.
//!
//! A ruler has a local frame whose x axis is the horizon. Its five stored
//! control points outline the corner of a box standing on the ground (see
//! [`control`]): a near corner, the far ends of the green and blue edges that
//! leave it, and one point on the red edge rising from each of those two
//! ends. Vanishing points, including parallel directions, are derived on
//! demand.
use crate::persgrid::{Axis, Homogeneous, Line, Point};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Indices into [`PerspectiveRuler::controls`], in stored order.
pub(crate) mod control {
    /// Far end of the green edge; the green vanishing point is where the
    /// line from [`NEAR`] through it meets the horizon.
    pub const GREEN_END: usize = 0;
    /// Far end of the blue edge, likewise for the blue vanishing point.
    pub const BLUE_END: usize = 1;
    /// The corner where the green and blue edges meet.
    pub const NEAR: usize = 2;
    /// A point on the red edge through [`GREEN_END`]. The red vanishing point
    /// is where that edge meets the ruler's y axis.
    pub const GREEN_UPRIGHT: usize = 3;
    /// A point on the red edge through [`BLUE_END`], used for the red
    /// vanishing point when [`GREEN_END`] lies on the y axis. Edits keep both
    /// uprights on one horizontal line.
    pub const BLUE_UPRIGHT: usize = 4;

    /// The upright standing on a green or blue end.
    pub const fn upright_on(end: usize) -> usize {
        end + 3
    }
    /// The green or blue end an upright stands on.
    pub const fn end_under(upright: usize) -> usize {
        upright - 3
    }
    /// The blue end for the green end and the other way round.
    pub const fn other_end(end: usize) -> usize {
        1 - end
    }
}
use control::{BLUE_END, BLUE_UPRIGHT, GREEN_END, GREEN_UPRIGHT, NEAR};

/// `detect[0]` holds one bit per axis (green, blue, red) whose lines strokes
/// may lock to. `detect[1]` is zero, or the mask an exclusive click replaced,
/// tagged with this flag so that even an empty saved mask reads as nonzero.
/// Any nonzero `detect[1]` counts as a saved mask.
const SAVED_MASK_FLAG: u8 = 0x80;

fn axis_bit(axis: usize) -> u8 {
    1 << axis
}
fn save_mask(mask: u8) -> u8 {
    mask | SAVED_MASK_FLAG
}
fn restore_mask(saved: u8) -> u8 {
    saved & !SAVED_MASK_FLAG
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PerspectiveRuler {
    pub points: u32,
    pub angle: f64,
    pub offset: Point,
    pub controls: [Point; 5],
    pub fixed: [bool; 3],
    pub detect: [u8; 2],
    pub extra: Vec<u8>,
    /// Sumi extension for an anisotropic resize of a rotated frame.
    /// Native SAI frames have perpendicular reference axes.
    #[serde(default, skip_serializing_if = "zero")]
    pub shear: f64,
}

// Public command data may originate in JSON. Keep the opaque suffix a sequence
// of complete unknown subblocks so writing, spilling and reloading agree.
fn valid_extra(mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        let Some(header) = bytes.get(..8) else {
            return false;
        };
        let tag = &header[..4];
        let n = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        if tag == [0; 4] || (tag == b"vpen" && n == 4) || (tag == b"sShr" && n == 8) {
            return false;
        }
        let Some(rest) = bytes[8..].get(n..) else {
            return false;
        };
        bytes = rest;
    }
    true
}
fn zero(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Clone, Copy, Debug)]
pub struct GuideLine {
    pub a: Point,
    pub b: Point,
    pub axis: Option<Axis>,
    /// Finite VPs start a ray; parallel axes and both baselines are infinite.
    pub ray: bool,
}

const X: Point = [1., 0.];
const Y: Point = [0., 1.];
const AXES: [Axis; 3] = [Axis::Green, Axis::Blue, Axis::Red];

fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn scale(a: Point, k: f64) -> Point {
    a.map(|x| x * k)
}
fn unit(a: Point) -> Option<Point> {
    let n = a[0].hypot(a[1]);
    (n > 0. && n.is_finite()).then(|| a.map(|x| x / n))
}
fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn rotate(p: Point, angle: f64) -> Point {
    let (s, c) = angle.sin_cos();
    [c * p[0] - s * p[1], s * p[0] + c * p[1]]
}

fn intersect((a, b): Line, (c, d): Line) -> Option<Point> {
    let u = unit(sub(b, a))?;
    let v = unit(sub(d, c))?;
    let det = cross(u, v);
    if det.abs() < 1e-5 {
        return None;
    }
    let p = add(a, scale(u, cross(sub(c, a), v) / det));
    p.iter().all(|x| x.is_finite()).then_some(p)
}
fn axis_intersection(basis: Point, a: Point, b: Point) -> Homogeneous {
    intersect(([0.; 2], basis), (a, b)).map_or([basis[0], basis[1], 0.], |[x, y]| [x, y, 1.])
}
fn through(v: Homogeneous, p: Point) -> Line {
    let q = [v[0], v[1]];
    (p, if v[2] == 0. { add(p, q) } else { q })
}

impl PerspectiveRuler {
    /// Callers supply the view centre and a scale of 200 / zoom.
    pub fn new(points: u32, center: Point, s: f64) -> Self {
        let (left, right) = if points == 3 {
            ([-0.8, -0.7], [0.8, -0.7])
        } else {
            ([-1., -1.], [1., -1.])
        };
        let controls = if points == 1 {
            [[0.; 2]; 5]
        } else {
            [[-1., 0.5], [1., 0.5], [0., 1.], left, right].map(|p| scale(p, s))
        };
        Self {
            points,
            angle: 0.,
            offset: center,
            controls,
            fixed: [false; 3],
            detect: [7, 0],
            extra: Vec::new(),
            shear: 0.,
        }
    }
    pub fn for_canvas(points: u32, width: u32, height: u32) -> Self {
        Self::new(
            points,
            [f64::from(width) / 2., f64::from(height) / 2.],
            200.,
        )
    }
    pub fn is_valid(&self) -> bool {
        (1..=3).contains(&self.points)
            && self.angle.is_finite()
            && self.shear.is_finite()
            && valid_extra(&self.extra)
            && self
                .offset
                .iter()
                .chain(self.controls.iter().flatten())
                .all(|x| x.is_finite())
    }
    /// SAI 2 interprets an outer tag only if its length matches exactly.
    /// For repeated tags, the last recognized value wins.
    /// Sumi also rejects invalid counts and non-finite numbers for opaque fallback.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let n = |o| Some(u32::from_le_bytes(bytes.get(o..o + 4)?.try_into().ok()?));
        let f = |o| Some(f64::from_le_bytes(bytes.get(o..o + 8)?.try_into().ok()?));
        let pair = |o| Some([f(o)?, f(o + 8)?]);
        let mut r = Self::new(n(4)?, pair(16)?, 0.);
        r.angle = f(8)?;
        for (i, p) in r.controls.iter_mut().enumerate() {
            *p = pair(32 + 16 * i)?;
        }
        r.fixed = bytes
            .get(0x70..0x73)?
            .try_into()
            .ok()
            .map(|v: [u8; 3]| v.map(|b| b != 0))?;
        let mut pos: usize = 0x74;
        loop {
            let tag = bytes.get(pos..pos.checked_add(4)?)?;
            if tag == [0; 4] {
                break;
            }
            let start = pos.checked_add(8)?;
            let end = start.checked_add(n(pos + 4)? as usize)?;
            let data = bytes.get(start..end)?;
            match (tag, data.len()) {
                (b"vpen", 4) => r.detect = [data[0], data[1]],
                (b"sShr", 8) => r.shear = f(start)?,
                _ => r.extra.extend_from_slice(&bytes[pos..end]),
            }
            pos = end;
        }
        r.is_valid().then_some(r)
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = b"pers".to_vec();
        b.extend(self.points.to_le_bytes());
        b.extend(self.angle.to_le_bytes());
        for v in self.offset.iter().chain(self.controls.iter().flatten()) {
            b.extend(v.to_le_bytes());
        }
        b.extend(self.fixed.map(u8::from));
        b.push(0);
        b.extend(b"vpen");
        b.extend(4u32.to_le_bytes());
        b.extend(self.detect);
        b.extend([0; 2]);
        if self.shear != 0. {
            b.extend(b"sShr");
            b.extend(8u32.to_le_bytes());
            b.extend(self.shear.to_le_bytes());
        }
        b.extend(&self.extra);
        b.extend([0; 4]);
        b
    }
    /// Turn a ruler-local vector to the canvas (rotation and shear, no offset).
    pub(crate) fn direction(&self, p: Point) -> Point {
        rotate([p[0] + self.shear * p[1], p[1]], self.angle)
    }
    pub fn to_canvas(&self, p: Point) -> Point {
        add(self.offset, self.direction(p))
    }
    pub fn to_local(&self, p: Point) -> Point {
        let [x, y] = rotate(sub(p, self.offset), -self.angle);
        [x - self.shear * y, y]
    }
    pub(crate) fn local_vanishing(&self, axis: Axis) -> Homogeneous {
        let [green_end, blue_end, near, green_upright, blue_upright] = self.controls;
        match (self.points, axis) {
            (1, Axis::Green) => [0., 0., 1.],
            (1, Axis::Blue) => [1., 0., 0.],
            (1, Axis::Red) => [0., 1., 0.],
            (_, Axis::Green) => axis_intersection(X, near, green_end),
            (_, Axis::Blue) => axis_intersection(X, near, blue_end),
            (_, Axis::Red) if green_end[0].abs() >= 1e-5 => {
                axis_intersection(Y, green_end, green_upright)
            }
            (_, Axis::Red) => axis_intersection(Y, blue_end, blue_upright),
        }
    }
    pub fn vanishing(&self, axis: Axis) -> Homogeneous {
        let [x, y, w] = self.local_vanishing(axis);
        let p = if w == 0. {
            unit(self.direction([x, y])).unwrap_or([0.; 2])
        } else {
            self.to_canvas([x, y])
        };
        [p[0], p[1], w]
    }
    /// Return the ruler's guide lines in canvas coordinates.
    pub fn lines(&self) -> Vec<GuideLine> {
        let mut lines = Vec::new();
        for basis in [X, Y] {
            lines.push(GuideLine {
                a: self.offset,
                b: self.to_canvas(basis),
                axis: None,
                ray: false,
            });
        }
        if self.points > 1 {
            for (axis, indices) in [
                (Axis::Green, [1, 2]),
                (Axis::Blue, [0, 2]),
                (Axis::Red, [0, 1]),
            ] {
                if axis == Axis::Red && self.points != 3 {
                    continue;
                }
                let [x, y, w] = self.vanishing(axis);
                for i in indices {
                    let p = self.to_canvas(self.controls[i]);
                    let (a, b) = if w == 0. {
                        (p, add(p, [x, y]))
                    } else {
                        ([x, y], p)
                    };
                    lines.push(GuideLine {
                        a,
                        b,
                        axis: Some(axis),
                        ray: w != 0.,
                    });
                }
            }
        }
        lines
    }
    pub fn handle_visible(&self, i: usize) -> bool {
        match i {
            0..=2 => self.points > 1,
            // An upright is hidden while its end lies on the y axis, where
            // it cannot define the red edge.
            GREEN_UPRIGHT | BLUE_UPRIGHT => {
                self.points == 3 && self.controls[control::end_under(i)][0].abs() >= 1e-5
            }
            _ => false,
        }
    }
    pub fn lock_available(&self, i: usize) -> bool {
        match i {
            0 | 1 => self.points > 1,
            2 => self.points == 3,
            _ => false,
        }
    }
    pub fn toggle_lock(&mut self, i: usize) {
        if self.lock_available(i) {
            self.fixed[i] = !self.fixed[i];
        }
    }
    /// A plain click toggles axis `i`. An exclusive (secondary) click keeps
    /// only axis `i` and saves the previous mask; another exclusive click on
    /// the same axis, or any plain click, brings the saved mask back.
    pub fn toggle_detection(&mut self, i: usize, exclusive: bool) {
        if i >= 3 {
            return;
        }
        let bit = axis_bit(i);
        let [mask, saved] = self.detect;
        let has_saved = saved != 0;
        self.detect = if has_saved && (!exclusive || mask == bit) {
            [restore_mask(saved), 0]
        } else if exclusive {
            [bit, if has_saved { saved } else { save_mask(mask) }]
        } else {
            [mask ^ bit, 0]
        };
    }
    /// Move control `i` to `canvas`. A locked vanishing point is preserved by
    /// moving the dependent controls: each is placed where a line toward a
    /// kept vanishing point meets the other line it must stay on. Sumi
    /// rejects singular control edits atomically.
    pub fn with_control(&self, i: usize, canvas: Point) -> Option<Self> {
        if !self.handle_visible(i) || (i >= GREEN_UPRIGHT && self.fixed[2]) {
            return None;
        }
        let [green, blue, red] = AXES.map(|a| self.local_vanishing(a));
        let mut r = self.clone();
        let p = &mut r.controls;
        p[i] = self.to_local(canvas);
        let level = |y| ([0., y], [1., y]);
        // Both uprights stay on the horizontal line they share.
        let upright_level = self.controls[GREEN_UPRIGHT][1];
        match i {
            GREEN_END | BLUE_END => {
                // fixed[i] locks this end's vanishing point: the near corner
                // moves so both edges still aim at their vanishing points.
                if self.fixed[i] {
                    p[NEAR] = intersect(through(green, p[GREEN_END]), through(blue, p[BLUE_END]))?;
                }
                p[control::upright_on(i)] = intersect(through(red, p[i]), level(upright_level))?;
            }
            NEAR => {
                // The fourth ground corner, opposite the near one.
                let back = intersect(through(green, p[BLUE_END]), through(blue, p[GREEN_END]));
                if self.fixed[0] {
                    p[GREEN_END] = intersect(through(blue, back?), through(green, p[NEAR]))?;
                }
                if self.fixed[1] {
                    // Use the green direction as it is after the green end moved.
                    let next_green = axis_intersection(X, p[NEAR], p[GREEN_END]);
                    p[BLUE_END] = intersect(through(next_green, back?), through(blue, p[NEAR]))?;
                }
                for end in [GREEN_END, BLUE_END] {
                    p[control::upright_on(end)] =
                        intersect(through(red, p[end]), level(upright_level))?;
                }
            }
            GREEN_UPRIGHT | BLUE_UPRIGHT => {
                // The moved upright sets a new red vanishing point; the other
                // upright follows it at the moved upright's height.
                let end = control::end_under(i);
                let other_end = control::other_end(end);
                let red = axis_intersection(Y, p[end], p[i]);
                p[control::upright_on(other_end)] =
                    intersect(through(red, p[other_end]), level(p[i][1]))?;
            }
            _ => return None,
        }
        r.is_valid().then_some(r)
    }
    pub fn translated(&self, mut delta: Point, shift: bool) -> Self {
        if shift {
            let minor = usize::from(delta[0].abs() >= delta[1].abs());
            delta[minor] = 0.;
        }
        let mut r = self.clone();
        r.offset = add(r.offset, delta).map(|v| v.floor() + 0.5);
        r
    }
    pub fn rotated(&self, from: Point, to: Point, shift: bool) -> Self {
        let mut r = self.clone();
        let a = sub(from, r.offset);
        let b = sub(to, r.offset);
        if unit(a).is_some() && unit(b).is_some() {
            r.angle += cross(a, b).atan2(dot(a, b));
            if shift {
                let step = std::f64::consts::FRAC_PI_4;
                // Round half steps toward the larger angle. SAI 2's tie rule is unconfirmed.
                r.angle = (r.angle / step + 0.5).floor() * step;
            }
            let pi = std::f64::consts::PI;
            r.angle %= 2. * pi;
            if r.angle > pi {
                r.angle -= 2. * pi;
            } else if r.angle < -pi {
                r.angle += 2. * pi;
            }
        }
        r
    }
    /// Test each enabled axis among the three, including directions at infinity
    /// on one- and two-point rulers. Ties keep the earlier axis.
    pub fn lock_line(&self, origin: Point, raw: Point) -> Option<Line> {
        self.lock_axis(origin, raw).map(|(_, line)| line)
    }
    pub fn lock_axis(&self, origin: Point, raw: Point) -> Option<(Axis, Line)> {
        let stroke = unit(sub(raw, origin))?;
        let mut best = None;
        let mut score = -1.;
        for (i, axis) in AXES.into_iter().enumerate() {
            if self.detect[0] & (1 << i) == 0 {
                continue;
            }
            let line = through(self.vanishing(axis), origin);
            if let Some(dir) = unit(sub(line.1, line.0)) {
                let s = dot(stroke, dir).abs();
                if s > score {
                    score = s;
                    best = Some((axis, line));
                }
            }
        }
        best
    }
    /// For flips and rotations SAI 2 maps the origin, the horizontal basis
    /// and the five controls. Sumi retains the oblique second basis for
    /// general affines.
    pub fn transformed(&self, m: [f64; 6]) -> Option<Self> {
        if let [1., 0., dx, 0., 1., dy] = m {
            let mut r = self.clone();
            r.offset = add(r.offset, [dx, dy]);
            return r.is_valid().then_some(r);
        }
        let linear = |[x, y]: Point| [m[0] * x + m[1] * y, m[3] * x + m[4] * y];
        let x = linear(self.direction(X));
        let y = linear(self.direction(Y));
        let u = unit(x)?;
        let height = cross(u, y);
        if height == 0. {
            return None;
        }
        let mut r = self.clone();
        r.offset = add(linear(self.offset), [m[2], m[5]]);
        r.angle = u[1].atan2(u[0]);
        r.shear = dot(u, y) / height;
        if r.shear.abs() < 1e-14 {
            r.shear = 0.;
        }
        let width = x[0].hypot(x[1]);
        r.controls = self.controls.map(|[px, py]| [width * px, height * py]);
        r.is_valid().then_some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_layout_and_fallback() {
        let mut b = b"pers".to_vec();
        b.extend(3u32.to_le_bytes());
        for n in 1..=13 {
            b.extend(f64::from(n).to_le_bytes());
        }
        b.extend([1, 0, 1, 0]);
        b.extend(b"vpen");
        b.extend(4u32.to_le_bytes());
        b.extend([2, 135, 0, 0]);
        b.extend([0; 4]);
        let r = PerspectiveRuler::parse(&b).unwrap();
        assert_eq!(r.angle, 1.);
        assert_eq!(r.offset, [2., 3.]);
        assert_eq!(
            r.controls,
            [[4., 5.], [6., 7.], [8., 9.], [10., 11.], [12., 13.]]
        );
        assert_eq!(r.fixed, [true, false, true]);
        assert_eq!(r.detect, [2, 135]);
        assert_eq!(r.to_bytes(), b);
        for n in 0..b.len() {
            assert!(PerspectiveRuler::parse(&b[..n]).is_none());
        }
        for n in [0u32, 4, u32::MAX] {
            let mut bad = b.clone();
            bad[4..8].copy_from_slice(&n.to_le_bytes());
            assert!(PerspectiveRuler::parse(&bad).is_none());
        }
        for at in (8..0x70).step_by(8) {
            for n in [f64::INFINITY, f64::NAN] {
                let mut bad = b.clone();
                bad[at..at + 8].copy_from_slice(&n.to_le_bytes());
                assert!(PerspectiveRuler::parse(&bad).is_none());
            }
        }
        b.truncate(0x74);
        let mut old = b.clone();
        old.extend([0; 4]);
        assert_eq!(PerspectiveRuler::parse(&old).unwrap().detect, [7, 0]);
        let unknown = b"vpen\x02\0\0\0abtest\x04\0\0\0abcd";
        b.extend(unknown);
        b.extend([0; 4]);
        let r = PerspectiveRuler::parse(&b).unwrap();
        assert_eq!(r.detect, [7, 0]);
        assert_eq!(r.extra, unknown);
        assert_eq!(PerspectiveRuler::parse(&r.to_bytes()), Some(r));
    }
    fn near(a: Point, b: Point) {
        assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-7, "{a:?} vs {b:?}");
    }
    #[test]
    fn defaults_edits_locks_and_snap() {
        for n in 1..=3 {
            let r = PerspectiveRuler::new(n, [10., 20.], 100.);
            let [gx, gy, gw] = r.vanishing(Axis::Green);
            near([gx, gy], if n == 1 { [10., 20.] } else { [-190., 20.] });
            assert_eq!(gw, 1.);
            let [bx, by, bw] = r.vanishing(Axis::Blue);
            near([bx, by], if n == 1 { [1., 0.] } else { [210., 20.] });
            assert_eq!(bw, if n == 1 { 0. } else { 1. });
            let red = r.vanishing(Axis::Red);
            if n == 3 {
                near([red[0], red[1]], [10., -530.]);
                assert_eq!(red[2], 1.);
            } else {
                assert_eq!(red, [0., 1., 0.]);
            }
            assert_eq!(r.lines().len(), [2, 6, 8][n as usize - 1]);
            for axis in 0..3 {
                let mut g = r.clone();
                g.toggle_lock(axis);
                assert_eq!(g.fixed[axis], n > 1 && (axis < 2 || n == 3));
            }
            let mut g = r.clone();
            g.detect = [4, 0];
            let line = g.lock_line([30., 40.], [80., 100.]).unwrap();
            for p in [line.0, line.1] {
                if n < 3 {
                    assert_eq!(p[0], 30.);
                }
            }
        }
        let mut r = PerspectiveRuler::new(3, [0.; 2], 100.);
        r.fixed = [true; 3];
        for i in 0..3 {
            let p = add(r.controls[i], [3., 5.]);
            let changed = r.with_control(i, p).unwrap();
            for a in AXES {
                let v = r.vanishing(a);
                let w = changed.vanishing(a);
                near([v[0], v[1]], [w[0], w[1]]);
            }
        }
        assert!(r.with_control(3, X).is_none());
        r.toggle_detection(2, true);
        assert_eq!(r.detect, [4, 135]);
        r.toggle_detection(0, true);
        assert_eq!(r.detect, [1, 135]);
        r.toggle_detection(2, false);
        assert_eq!(r.detect, [7, 0]);
        assert_eq!(r.translated([0.8, -3.1], true).offset, [0.5, -3.5]);
        assert_eq!(
            r.rotated(X, [1., 0.9], true).angle,
            std::f64::consts::FRAC_PI_4
        );
    }
    #[test]
    fn affine_maps_every_line_and_persists_oblique_frame() {
        for points in 1..=3 {
            let mut r = PerspectiveRuler::new(points, [10., 15.], 60.);
            r.angle = 0.38;
            for m in [
                [-1., 0., 100., 0., 1., 3.],
                [0., -1., 42., 1., 0., 5.],
                [2., 0., 7., 0., 0.8, 9.],
            ] {
                let next = r.transformed(m).unwrap();
                assert_eq!(
                    PerspectiveRuler::parse(&next.to_bytes()),
                    Some(next.clone())
                );
                let map = |[x, y]: Point| [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]];
                for (a, b) in r.lines().iter().zip(next.lines()) {
                    assert_eq!((a.ray, a.axis), (b.ray, b.axis));
                    for p in [map(a.a), map(a.b)] {
                        near(p, crate::persgrid::project((b.a, b.b), p));
                    }
                    if a.ray {
                        near(map(a.a), b.a);
                        near(map(a.b), b.b);
                    }
                }
            }
        }
    }
}
