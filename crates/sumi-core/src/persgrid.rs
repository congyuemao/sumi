//! Editable perspective guides. Geometry is local unless explicitly called canvas.
//!
//! The stored block matches SAI 2's grid layout. The far face of a 3-point
//! grid is the base mapped by a planar homology (see `depth_slice`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type Point = [f64; 2];
/// A finite point has w=1; a unit direction at infinity has w=0.
pub type Homogeneous = [f64; 3];
pub type Line = (Point, Point);

mod edit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Axis {
    Green,
    Blue,
    Red,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridLine {
    pub a: Point,
    pub b: Point,
    pub axis: Axis,
    pub border: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PerspectiveGrid {
    pub points: u32,
    pub surface: i32,
    pub divisions: [u32; 3],
    pub depth_distance: f64,
    pub depth_ratio: f64,
    pub offset: Point,
    pub anchor: Point,
    pub red: Point,
    pub corners: [Point; 4],
    pub red_finite: bool,
    pub fixed: bool,
    pub angle: f64,
    pub detect: [u8; 2],
    pub snap: [u8; 2],
    pub extra: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RulerPlane {
    GreenRed,
    BlueRed,
    GreenBlue,
}

const EPS: f64 = 1e-12;

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}
fn scale(p: Point, s: f64) -> Point {
    [p[0] * s, p[1] * s]
}
fn dot(a: Homogeneous, b: Homogeneous) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn cross(a: Homogeneous, b: Homogeneous) -> Homogeneous {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn point(p: Point) -> Homogeneous {
    [p[0], p[1], 1.0]
}
fn finite(p: Point) -> Option<Point> {
    p.iter().all(|v| v.is_finite()).then_some(p)
}
fn unit(p: Point) -> Option<Point> {
    let n = p[0].hypot(p[1]);
    (n > 0.0 && n.is_finite())
        .then(|| scale(p, 1.0 / n))
        .and_then(finite)
}
fn affine(p: Homogeneous) -> Option<Point> {
    if p[2] == 0.0 || !p.iter().all(|v| v.is_finite()) {
        return None;
    }
    finite([p[0] / p[2], p[1] / p[2]])
}
fn line(a: Point, b: Point) -> Option<Homogeneous> {
    let l = cross(point(a), point(b));
    let n = l[0].hypot(l[1]);
    (n > 0.0 && n.is_finite()).then(|| l.map(|v| v / n))
}
fn intersection(a: Point, b: Point, c: Point, d: Point) -> Option<Homogeneous> {
    // With unit line normals, w is the cross product of the two lines' unit
    // directions, so the parallel test below is a relative angle test.
    let p = cross(line(a, b)?, line(c, d)?);
    if p[2].abs() < 1e-5 {
        // Orient directions by the first edge, also after a reflection.
        let v = unit(sub(b, a))?;
        Some([v[0], v[1], 0.0])
    } else {
        affine(p).map(point)
    }
}

fn convex(p: &[Point; 4]) -> bool {
    if !p.iter().flatten().all(|v| v.is_finite()) {
        return false;
    }
    let mut sign = 0.0;
    for i in 0..4 {
        let (Some(a), Some(b)) = (
            unit(sub(p[(i + 1) % 4], p[i])),
            unit(sub(p[(i + 2) % 4], p[(i + 1) % 4])),
        ) else {
            return false;
        };
        let z = a[0] * b[1] - a[1] * b[0];
        if z.abs() <= EPS || (i > 0 && z * sign <= 0.0) {
            return false;
        }
        sign = z;
    }
    true
}

struct Homography {
    matrix: [Homogeneous; 3],
    origin: Point,
    scale: f64,
}

impl Homography {
    fn new(corners: [Point; 4]) -> Option<Self> {
        if !convex(&corners) {
            return None;
        }
        let origin = corners[0];
        let size = corners
            .iter()
            .flat_map(|&p| sub(p, origin))
            .map(f64::abs)
            .fold(0.0, f64::max);
        let [a, b, c, d] = corners.map(|p| scale(sub(p, origin), 1.0 / size));
        let x = b[0] - c[0];
        let y = d[0] - c[0];
        let z = a[0] - b[0] + c[0] - d[0];
        let dx_y = b[1] - c[1];
        let dy_y = d[1] - c[1];
        let dz_y = a[1] - b[1] + c[1] - d[1];
        let det = x * dy_y - y * dx_y;
        if det.abs() <= EPS {
            return None;
        }
        let g = (z * dy_y - y * dz_y) / det;
        let h = (x * dz_y - z * dx_y) / det;
        let matrix = [
            [b[0] - a[0] + g * b[0], d[0] - a[0] + h * d[0], a[0]],
            [b[1] - a[1] + g * b[1], d[1] - a[1] + h * d[1], a[1]],
            [g, h, 1.0],
        ];
        matrix
            .iter()
            .flatten()
            .all(|v| v.is_finite())
            .then_some(Self {
                matrix,
                origin,
                scale: size,
            })
    }

    fn map(&self, uv: Point) -> Option<Point> {
        let p = affine(self.matrix.map(|row| dot(row, point(uv))))?;
        finite(add(self.origin, scale(p, self.scale)))
    }

    fn inverse(&self, p: Point) -> Option<Point> {
        let p = point(scale(sub(p, self.origin), 1.0 / self.scale));
        let [a, b, c] = self.matrix;
        let columns = [cross(b, c), cross(c, a), cross(a, b)];
        affine(std::array::from_fn(|i| {
            columns[0][i] * p[0] + columns[1][i] * p[1] + columns[2][i] * p[2]
        }))
    }
}

impl PerspectiveGrid {
    /// A new SAI 2 grid is a square centred on `center`, with half-side `half`
    /// and edges parallel to the canvas axes,
    /// so both base vanishing points start at infinity. The 2-point and the
    /// 3-point grid start the same; the red point sits on the center, which
    /// makes the far face of a 3-point grid the base inset by a quarter.
    /// SAI uses the view center snapped to a pixel center and 200 screen
    /// pixels.
    pub fn square(points: u32, center: Point, half: f64) -> Self {
        Self {
            points,
            surface: 0,
            divisions: [4; 3],
            depth_distance: 200.0,
            depth_ratio: 0.5,
            offset: [0.0; 2],
            anchor: center,
            red: center,
            corners: [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
                .map(|p| add(center, scale(p, half))),
            red_finite: true,
            fixed: false,
            angle: 0.0,
            detect: [7, 0],
            snap: [0, 0],
            extra: Vec::new(),
        }
    }

    /// The new grid when there is no view to center it on (commands, MCP):
    /// SAI's square in the middle of the canvas, shrunk to fit small ones.
    /// (Without a view, SAI 2 puts it at the canvas origin.)
    pub fn for_canvas(points: u32, canvas_w: u32, canvas_h: u32) -> Self {
        let (w, h) = (f64::from(canvas_w), f64::from(canvas_h));
        let center = [(w / 2.0).floor() + 0.5, (h / 2.0).floor() + 0.5];
        Self::square(points, center, (w.min(h) * 0.4).clamp(1.0, 200.0))
    }

    /// A footprint in perspective with finite vanishing points. Not SAI's
    /// default (see [`Self::square`]); kept as a fixture for tests.
    pub fn new(points: u32, canvas_w: u32, canvas_h: u32) -> Self {
        let c = [f64::from(canvas_w) / 2.0, f64::from(canvas_h) / 2.0];
        let s = f64::from(canvas_w.min(canvas_h)) / 4.0;
        let mut grid = Self {
            points,
            surface: 0,
            divisions: [4; 3],
            depth_distance: 200.0,
            depth_ratio: if points == 3 { 0.15 } else { 0.5 },
            offset: [0.0; 2],
            anchor: c,
            red: c,
            corners: [[0.0, -0.35], [1.2, 0.1], [0.0, 0.8], [-1.2, 0.1]]
                .map(|p| add(c, scale(p, s))),
            red_finite: true,
            fixed: false,
            angle: 0.0,
            detect: [7, 0],
            snap: [0, 0],
            extra: Vec::new(),
        };
        grid.anchor = grid.center().unwrap_or(c);
        grid.red = if points == 3 {
            add(c, [0.0, 8.0 * s])
        } else {
            grid.anchor
        };
        grid
    }

    fn numbers_finite(&self) -> bool {
        [self.depth_distance, self.depth_ratio, self.angle]
            .iter()
            .chain(&self.offset)
            .chain(&self.anchor)
            .chain(&self.red)
            .chain(self.corners.iter().flatten())
            .all(|v| v.is_finite())
    }

    /// Editing requires a convex, nondegenerate footprint. File parsing is
    /// deliberately less restrictive so unusual finite geometry is retained.
    pub fn is_valid(&self) -> bool {
        matches!(self.points, 2 | 3)
            && self.numbers_finite()
            && self.divisions.iter().all(|n| (1..=100).contains(n))
            && Homography::new(self.corners).is_some()
    }

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // Like SAI, the enclosing directory selects the kind; the fixed
        // header's fourcc is not validated again here.
        if bytes.len() < 0x9c {
            return None;
        }
        let u32_at = |o| Some(u32::from_le_bytes(bytes.get(o..o + 4)?.try_into().ok()?));
        let f64_at = |o| Some(f64::from_le_bytes(bytes.get(o..o + 8)?.try_into().ok()?));
        let pair = |o| Some([f64_at(o)?, f64_at(o + 8)?]);
        let mut grid = Self {
            points: u32_at(4)?,
            surface: (u32_at(8)? as i32).min(6),
            divisions: [u32_at(12)?, u32_at(16)?, u32_at(20)?]
                .map(|n| (n as i32).clamp(1, 100) as u32),
            depth_distance: f64_at(0x18)?,
            depth_ratio: f64_at(0x20)?,
            offset: pair(0x28)?,
            anchor: pair(0x38)?,
            red: pair(0x48)?,
            corners: [pair(0x58)?, pair(0x68)?, pair(0x78)?, pair(0x88)?],
            red_finite: bytes[0x98] != 0,
            fixed: bytes[0x99] != 0,
            angle: 0.0,
            detect: [7, 0],
            snap: [0, 0],
            extra: Vec::new(),
        };
        if !matches!(grid.points, 2 | 3) || !grid.numbers_finite() {
            return None;
        }
        let mut pos: usize = 0x9c;
        loop {
            let tag = bytes.get(pos..pos.checked_add(4)?)?;
            if tag == [0; 4] {
                break;
            }
            let len = u32_at(pos + 4)? as usize;
            let end = pos.checked_add(8)?.checked_add(len)?;
            let payload = bytes.get(pos + 8..end)?;
            match (tag, len) {
                (b"angl", 8) => {
                    grid.angle = f64::from_le_bytes(payload.try_into().ok()?);
                    if !grid.angle.is_finite() {
                        return None;
                    }
                }
                (b"vpen", 4) => grid.detect = [payload[0], payload[1]],
                (b"snap", 4) => grid.snap = [payload[0], payload[1]],
                _ => grid.extra.extend_from_slice(&bytes[pos..end]),
            }
            pos = end;
        }
        Some(grid)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = b"grid".to_vec();
        b.extend(self.points.to_le_bytes());
        b.extend(self.surface.to_le_bytes());
        for n in self.divisions {
            b.extend(n.to_le_bytes());
        }
        for v in [self.depth_distance, self.depth_ratio]
            .iter()
            .chain(&self.offset)
            .chain(&self.anchor)
            .chain(&self.red)
            .chain(self.corners.iter().flatten())
        {
            b.extend(v.to_le_bytes());
        }
        b.extend([u8::from(self.red_finite), u8::from(self.fixed), 0, 0]);
        b.extend(b"angl");
        b.extend(8u32.to_le_bytes());
        b.extend(self.angle.to_le_bytes());
        for (tag, value) in [(b"vpen", self.detect), (b"snap", self.snap)] {
            b.extend(tag);
            b.extend(4u32.to_le_bytes());
            b.extend(value);
            b.extend([0; 2]);
        }
        b.extend(&self.extra);
        b.extend([0; 4]);
        b
    }

    pub fn to_canvas(&self, p: Point) -> Point {
        let (s, c) = self.angle.sin_cos();
        add(self.offset, [c * p[0] - s * p[1], s * p[0] + c * p[1]])
    }

    pub fn to_local(&self, p: Point) -> Point {
        let p = sub(p, self.offset);
        let (s, c) = self.angle.sin_cos();
        [c * p[0] + s * p[1], -s * p[0] + c * p[1]]
    }

    /// Fit the grid to the box the ruler's controls outline, with its base
    /// on the chosen plane: the ground plane (green and blue) or the vertical
    /// plane through the near corner along green or blue. The grid's red
    /// axis then runs along the remaining ruler axis.
    pub fn on_ruler_plane(
        &self,
        ruler: &crate::persruler::PerspectiveRuler,
        plane: RulerPlane,
    ) -> Option<Self> {
        use crate::persruler::control::{BLUE_END, GREEN_END, GREEN_UPRIGHT, NEAR};
        /// A green or blue end nearer to the horizon than this fraction of
        /// the near corner's distance from it is slid back along its edge,
        /// toward the near corner, to that distance. Its vanishing point is
        /// unchanged, but the box no longer collapses into a vanishing point
        /// when an end sits on (or almost on) the horizon.
        const HORIZON_CLEARANCE: f64 = 0.1;
        if ruler.points < 2 {
            return None;
        }
        let mut grid = self.clone();
        grid.offset = [0.; 2];
        let local = |p| grid.to_local(ruler.to_canvas(p));
        // In ruler coordinates, where the horizon is y = 0.
        let near = ruler.controls[NEAR];
        let mut green_end = ruler.controls[GREEN_END];
        let mut blue_end = ruler.controls[BLUE_END];
        for end in [&mut green_end, &mut blue_end] {
            let clearance = HORIZON_CLEARANCE * near[1];
            if end[1].abs() < clearance.abs() {
                *end = affine(intersection(*end, near, [0., clearance], [1., clearance])?)?;
            }
        }
        // From here on, grid coordinates. The ground face of the box has the
        // near corner, the green and blue ends and a back corner opposite the
        // near one. Its vertical edges run toward the red vanishing point and
        // end on the horizontal line through the ruler's uprights; those ends
        // are called tops below, even when the line lies under the ground.
        let (green_end, blue_end, near) = (local(green_end), local(blue_end), local(near));
        let vanishing = |axis| {
            let [x, y, w] = ruler.local_vanishing(axis);
            if w == 0. {
                // A direction: turn and unshear it like a point, without the
                // offset (the grid's offset is zero here).
                let [x, y] = grid.to_local(ruler.direction([x, y]));
                [x, y, 0.]
            } else {
                point(local([x, y]))
            }
        };
        let green_vp = vanishing(Axis::Green);
        let blue_vp = vanishing(Axis::Blue);
        let red_vp = vanishing(Axis::Red);
        let top_y = ruler.controls[GREEN_UPRIGHT][1];
        let top_line = line(local([0., top_y]), local([1., top_y]))?;
        // Where the line from vanishing point u through p meets the line from
        // v through q.
        let meet = |u, p, v, q| affine(cross(cross(u, point(p)), cross(v, point(q))));
        let near_top = affine(cross(top_line, cross(red_vp, point(near))))?;
        let (base, far, depth_vp) = if plane == RulerPlane::GreenBlue {
            // Base: the ground face. Far face: the top face.
            let back = meet(green_vp, blue_end, blue_vp, green_end)?;
            let blue_top = meet(blue_vp, near_top, red_vp, blue_end)?;
            let green_top = meet(green_vp, near_top, red_vp, green_end)?;
            let back_top = meet(green_vp, blue_top, blue_vp, green_top)?;
            (
                [back, blue_end, near, green_end],
                [back_top, blue_top, near_top, green_top],
                red_vp,
            )
        } else {
            // Base: the vertical face standing on the near corner's edge
            // along the plane's axis. Far face: the parallel face across the
            // box, reached along the other ground axis.
            let (side_end, across_end, side_vp, across_vp) = if plane == RulerPlane::BlueRed {
                (blue_end, green_end, blue_vp, green_vp)
            } else {
                (green_end, blue_end, green_vp, blue_vp)
            };
            let side_top = meet(side_vp, near_top, red_vp, side_end)?;
            let back = meet(across_vp, side_end, side_vp, across_end)?;
            (
                [side_top, near_top, near, side_end],
                [
                    meet(across_vp, side_top, red_vp, back)?,
                    meet(across_vp, near_top, red_vp, across_end)?,
                    across_end,
                    back,
                ],
                across_vp,
            )
        };
        // The ruler's origin on the horizon.
        grid.anchor = local([0., 0.]);
        grid.corners = base;
        grid.surface = 0;
        grid.red = [depth_vp[0], depth_vp[1]];
        grid.red_finite = depth_vp[2] != 0.;
        grid.fixed = true;
        if grid.points == 3 {
            grid.fit_face(far)?;
        }
        grid.edit_valid().then_some(grid)
    }

    /// A canvas-space vanishing point or normalized direction at infinity.
    pub fn vanishing(&self, axis: Axis) -> Option<Homogeneous> {
        let p = self.local_vanishing(axis)?;
        if p[2] != 0.0 {
            finite(self.to_canvas([p[0], p[1]])).map(point)
        } else {
            let (s, c) = self.angle.sin_cos();
            unit([c * p[0] - s * p[1], s * p[0] + c * p[1]]).map(|p| [p[0], p[1], 0.0])
        }
    }

    fn local_vanishing(&self, axis: Axis) -> Option<Homogeneous> {
        let [a, b, c, d] = self.corners;
        match axis {
            Axis::Green => intersection(a, b, d, c),
            Axis::Blue => intersection(a, d, b, c),
            Axis::Red if self.red_finite => finite(self.red).map(point),
            Axis::Red => unit(self.red).map(|p| [p[0], p[1], 0.0]),
        }
    }

    pub fn center(&self) -> Option<Point> {
        let [a, b, c, d] = self.corners;
        affine(intersection(a, c, b, d)?)
    }

    /// Map unit-square coordinates to the local footprint by homography.
    pub fn map(&self, uv: Point) -> Option<Point> {
        Homography::new(self.corners)?.map(uv)
    }

    pub fn inverse(&self, p: Point) -> Option<Point> {
        Homography::new(self.corners)?.inverse(p)
    }

    /// The far face: the base mapped by the homology H = I + mu*v*l^T, with
    /// v the red vanishing point and l the base horizon.
    pub fn opposite(&self) -> Option<[Point; 4]> {
        self.depth_slice(1.0)
    }

    fn depth_slice(&self, t: f64) -> Option<[Point; 4]> {
        if self.points != 3 {
            return None;
        }
        let c = point(self.center()?);
        let v = self.local_vanishing(Axis::Red)?;
        let l = cross(
            self.local_vanishing(Axis::Green)?,
            self.local_vanishing(Axis::Blue)?,
        );
        let lc = dot(l, c);
        if lc == 0.0 {
            return None;
        }
        let mu = t * if self.red_finite {
            self.depth_ratio / ((1.0 - self.depth_ratio) * lc)
        } else {
            self.depth_distance / lc
        };
        if !mu.is_finite() || (1.0 + mu * dot(l, v)).abs() <= EPS {
            return None;
        }
        let mut q = [[0.0; 2]; 4];
        for (out, p) in q.iter_mut().zip(self.corners) {
            let p = point(p);
            let k = mu * dot(l, p);
            *out = affine(std::array::from_fn(|i| p[i] + k * v[i]))?;
        }
        convex(&q).then_some(q)
    }

    /// Finite segments for an overlay, in canvas pixels; never raster content.
    pub fn lines(&self) -> Vec<GridLine> {
        let Some(h) = Homography::new(self.corners) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        let mut push = |a, b, axis, border| {
            if let (Some(a), Some(b)) = (finite(self.to_canvas(a)), finite(self.to_canvas(b))) {
                lines.push(GridLine { a, b, axis, border });
            }
        };
        for i in 0..4 {
            push(
                self.corners[i],
                self.corners[(i + 1) % 4],
                if i % 2 == 0 { Axis::Green } else { Axis::Blue },
                true,
            );
        }
        for (axis, n) in [
            (Axis::Green, self.divisions[0]),
            (Axis::Blue, self.divisions[1]),
        ] {
            for i in 1..n.clamp(1, 100) {
                let t = f64::from(i) / f64::from(n.clamp(1, 100));
                let (a, b) = if axis == Axis::Green {
                    ([t, 0.0], [t, 1.0])
                } else {
                    ([0.0, t], [1.0, t])
                };
                if let (Some(a), Some(b)) = (h.map(a), h.map(b)) {
                    push(a, b, axis, false);
                }
            }
        }
        if let Some(q) = self.opposite() {
            for i in 0..4 {
                push(
                    q[i],
                    q[(i + 1) % 4],
                    if i % 2 == 0 { Axis::Green } else { Axis::Blue },
                    true,
                );
                push(self.corners[i], q[i], Axis::Red, true);
            }
        }
        lines
    }

    fn checked(self) -> Option<Self> {
        self.is_valid().then_some(self)
    }

    /// Apply [xx, xy, tx, yx, yy, ty] in canvas coordinates.
    pub fn transformed(&self, m: [f64; 6]) -> Option<Self> {
        if let [1., 0., dx, 0., 1., dy] = m {
            return self.translated(dx, dy);
        }
        if !m.iter().all(|v| v.is_finite()) || !self.is_valid() {
            return None;
        }
        let (s, c) = self.angle.sin_cos();
        // Conjugate the linear part by the unchanged local rotation.
        let local = |p: Point| {
            let [x, y] = [c * p[0] - s * p[1], s * p[0] + c * p[1]];
            let [x, y] = [m[0] * x + m[1] * y, m[3] * x + m[4] * y];
            [c * x + s * y, -s * x + c * y]
        };
        let mut g = self.clone();
        let [x, y] = self.offset;
        g.offset = [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]];
        g.corners = self.corners.map(local);
        g.anchor = local(self.anchor);
        g.red = if self.red_finite {
            local(self.red)
        } else {
            let d = local(unit(self.red)?);
            g.depth_distance *= d[0].hypot(d[1]);
            unit(d)?
        };
        g.checked()
    }

    pub fn with_corner(&self, i: usize, canvas_point: Point) -> Option<Self> {
        let mut g = self.clone();
        *g.corners.get_mut(i)? = self.to_local(canvas_point);
        g.checked()
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Option<Self> {
        let mut g = self.clone();
        g.offset = add(g.offset, [dx, dy]);
        g.checked()
    }

    pub fn with_divisions(&self, divisions: [u32; 3]) -> Option<Self> {
        let mut g = self.clone();
        g.divisions = divisions;
        g.checked()
    }

    pub fn with_snap(&self, mode: u8) -> Option<Self> {
        if mode > 2 {
            return None;
        }
        let mut g = self.clone();
        g.snap = [mode, 0];
        g.checked()
    }

    pub fn snap_knot(&self, p: Point) -> Option<Point> {
        if !self.is_valid() {
            return None;
        }
        let h = Homography::new(self.corners)?;
        let mut uv = h.inverse(self.to_local(p))?;
        for (v, n) in uv.iter_mut().zip(self.divisions) {
            // Sumi uses Rust's half-away-from-zero rule; SAI's ties are unknown.
            *v = (v.clamp(0.0, 1.0) * f64::from(n)).round() / f64::from(n);
        }
        finite(self.to_canvas(h.map(uv)?))
    }

    pub fn lock_line(&self, a: Point, b: Point) -> Option<Line> {
        let motion = unit(sub(b, a))?;
        let start = if self.snap[0] == 0 {
            finite(a)?
        } else {
            self.snap_knot(a)?
        };
        let local = self.to_local(start);
        let (s, c) = self.angle.sin_cos();
        let mut best = None;
        let mut score = -1.0;
        for (axis, mask) in [(Axis::Green, 1), (Axis::Blue, 2), (Axis::Red, 4)] {
            if self.detect[0] & mask == 0
                || (axis == Axis::Red && (self.points != 3 || self.snap[0] != 0))
            {
                continue;
            }
            let Some(v) = self.local_vanishing(axis) else {
                continue;
            };
            let Some(d) = unit([v[0] - local[0] * v[2], v[1] - local[1] * v[2]]) else {
                continue;
            };
            let d = [c * d[0] - s * d[1], s * d[0] + c * d[1]];
            let alignment = (motion[0] * d[0] + motion[1] * d[1]).abs();
            if alignment > score {
                score = alignment;
                best = finite(add(start, d)).map(|end| (start, end));
            }
        }
        best
    }
}

/// Project onto an infinite line. Degenerate lines fall back to their origin.
pub fn project((a, b): Line, p: Point) -> Point {
    let Some(d) = unit(sub(b, a)) else {
        return a;
    };
    let v = sub(p, a);
    finite(add(a, scale(d, v[0] * d[0] + v[1] * d[1]))).unwrap_or(a)
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod ruler_plane_tests {
    use super::*;
    use crate::persruler::PerspectiveRuler;

    #[test]
    fn planes_preserve_the_rulers_vanishing_geometry() {
        use Axis::{Blue, Green, Red};
        let mut turned_grid = PerspectiveGrid::for_canvas(3, 640, 480);
        turned_grid.angle = -0.4;
        // (points, ruler angle, ruler shear): two-point rulers have a red
        // vanishing point at infinity, which must turn with the ruler and grid.
        let rulers = [
            (2, 0.0, 0.0),
            (3, 0.25, 0.0),
            (2, 0.3, 0.0),
            (2, 0.3, 0.2),
            (3, -0.2, 0.15),
        ];
        for (grid, (count, angle, shear)) in [PerspectiveGrid::for_canvas(3, 640, 480), turned_grid]
            .into_iter()
            .flat_map(|g| rulers.map(|r| (g.clone(), r)))
        {
            let mut ruler = PerspectiveRuler::for_canvas(count, 640, 480);
            ruler.angle = angle;
            ruler.shear = shear;
            for (plane, axes) in [
                (RulerPlane::GreenRed, [Green, Red, Blue]),
                (RulerPlane::BlueRed, [Blue, Red, Green]),
                (RulerPlane::GreenBlue, [Green, Blue, Red]),
            ] {
                let fitted = grid
                    .on_ruler_plane(&ruler, plane)
                    .unwrap_or_else(|| panic!("invalid geometry for {count} points on {plane:?}"));
                assert!(fitted.fixed && fitted.edit_valid());
                for (from, to) in [Green, Blue, Red].into_iter().zip(axes) {
                    let p = fitted.vanishing(from).unwrap();
                    let q = ruler.vanishing(to);
                    assert_eq!(p[2], q[2]);
                    if p[2] == 0. {
                        let (pn, qn) = (p[0].hypot(p[1]), q[0].hypot(q[1]));
                        assert!(
                            ((p[0] * q[1] - p[1] * q[0]) / (pn * qn)).abs() < 1e-9,
                            "{plane:?} {to:?} angle {angle} shear {shear}: {p:?} {q:?}"
                        );
                    } else {
                        assert!(
                            (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-6,
                            "{plane:?} {to:?}: {p:?} {q:?}"
                        );
                    }
                }
            }
        }
        assert!(
            PerspectiveGrid::for_canvas(3, 640, 480)
                .on_ruler_plane(
                    &PerspectiveRuler::for_canvas(1, 640, 480),
                    RulerPlane::GreenBlue
                )
                .is_none()
        );
    }
}

#[cfg(test)]
mod regression_tests;
#[cfg(test)]
mod tests;
