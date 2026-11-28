use super::*;

const UV: [Point; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];

// The box of a 3-point grid and the six surfaces that can serve as its base.
//
// Box coordinates: a vertex is (green, blue, red) with each coordinate 0 or 1.
// Green and blue are the footprint's UV, red is 0 on the base and 1 on the
// far face. Vertex i is base corner i (UV order: (0,0), (1,0), (1,1), (0,1))
// for i < 4 and the far corner over base corner i - 4 for i >= 4, matching
// `corners` followed by `opposite()`.
//
// Surface numbers name the faces of the box: 0 the base, 1 the far face,
// 2 and 3 the faces at the start and end of green, 4 and 5 the faces at the
// start and end of blue. The same numbers name the faces of whichever box a
// grid currently shows, which is how `with_surface` reads its selection.
//
// The tables below describe each surface's box relative to the box of
// surface 0 (the reference box). Choosing another surface rolls the box so
// that surface becomes the base; `with_surface` goes through the reference
// box to get from the current surface to the new one.

const GREEN: usize = 0;
const BLUE: usize = 1;
const RED: usize = 2;

/// One of a surface's three edge directions, expressed in the reference box:
/// the reference axis it runs along, and whether it runs from 1 to 0.
#[derive(Clone, Copy)]
struct Direction {
    axis: usize,
    reversed: bool,
}

/// Where a surface's own green, blue and red directions point in the
/// reference box.
type Frame = [Direction; 3];

const REFERENCE: Frame = [
    Direction {
        axis: GREEN,
        reversed: false,
    },
    Direction {
        axis: BLUE,
        reversed: false,
    },
    Direction {
        axis: RED,
        reversed: false,
    },
];

/// Roll the box a quarter turn in the plane of two reference axes, carrying
/// direction `from` onto `to` and `to` onto reversed `from`. The third axis,
/// along the edge the box rolls over, is unchanged.
const fn quarter_turn(frame: Frame, from: usize, to: usize) -> Frame {
    let mut out = frame;
    let mut k = 0;
    while k < 3 {
        let d = frame[k];
        if d.axis == from {
            out[k] = Direction {
                axis: to,
                reversed: d.reversed,
            };
        } else if d.axis == to {
            out[k] = Direction {
                axis: from,
                reversed: !d.reversed,
            };
        }
        k += 1;
    }
    out
}

/// The face a surface number names: the axis across it, and whether it lies
/// at that axis's end (1) rather than its start (0).
const fn face(surface: usize) -> (usize, bool) {
    ([RED, GREEN, BLUE][surface / 2], surface % 2 == 1)
}

const fn surface_number(axis: usize, at_end: bool) -> usize {
    let first = match axis {
        RED => 0,
        GREEN => 2,
        _ => 4,
    };
    first + at_end as usize
}

/// The roll that brings a reference face down to the base. A side face is
/// reached by one quarter turn over the base edge it shares, which turns the
/// red direction to point from that face into the box. The far face is
/// reached by two quarter turns over the same edge as surface 2, so blue
/// keeps its direction and green and red reverse.
const fn frame_onto(surface: usize) -> Frame {
    let (axis, at_end) = face(surface);
    if axis == RED {
        if at_end {
            quarter_turn(quarter_turn(REFERENCE, RED, GREEN), RED, GREEN)
        } else {
            REFERENCE
        }
    } else if at_end {
        quarter_turn(REFERENCE, axis, RED)
    } else {
        quarter_turn(REFERENCE, RED, axis)
    }
}

/// Box coordinates of vertex `i`, indexed by green, blue, red.
const fn vertex_coordinates(i: usize) -> [bool; 3] {
    let corner = i % 4;
    [corner == 1 || corner == 2, corner >= 2, i >= 4]
}

const fn vertex_index(coordinates: [bool; 3]) -> usize {
    let [green, blue, red] = coordinates;
    let corner = match (green, blue) {
        (false, false) => 0,
        (true, false) => 1,
        (true, true) => 2,
        (false, true) => 3,
    };
    corner + 4 * red as usize
}

/// A surface's box described in the reference box.
pub(super) struct Surface {
    /// Reference axis of the surface's green, blue and red directions.
    pub(super) axes: [usize; 3],
    /// Reference vertex index of each of the surface's own vertices.
    pub(super) vertices: [usize; 8],
    /// Reference surface number of each face of the surface's own box.
    pub(super) faces: [usize; 6],
}

const fn surface(number: usize) -> Surface {
    let frame = frame_onto(number);
    let mut axes = [0; 3];
    let mut k = 0;
    while k < 3 {
        axes[k] = frame[k].axis;
        k += 1;
    }
    let mut vertices = [0; 8];
    let mut i = 0;
    while i < 8 {
        let local = vertex_coordinates(i);
        let mut reference = [false; 3];
        let mut k = 0;
        while k < 3 {
            reference[frame[k].axis] = local[k] != frame[k].reversed;
            k += 1;
        }
        vertices[i] = vertex_index(reference);
        i += 1;
    }
    let mut faces = [0; 6];
    let mut j = 0;
    while j < 6 {
        let (k, at_end) = face(j);
        faces[j] = surface_number(frame[k].axis, at_end != frame[k].reversed);
        j += 1;
    }
    Surface {
        axes,
        vertices,
        faces,
    }
}

pub(super) const SURFACES: [Surface; 6] = [
    surface(0),
    surface(1),
    surface(2),
    surface(3),
    surface(4),
    surface(5),
];

fn dot2(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn turn(pivot: Point, from: Point, to: Point) -> Option<f64> {
    let a = unit(sub(from, pivot))?;
    let b = unit(sub(to, pivot))?;
    Some((a[0] * b[1] - a[1] * b[0]).atan2(dot2(a, b)))
}
fn nearer_projection(target: Point, first: Line, second: Line) -> Point {
    let p = project(first, target);
    let q = project(second, target);
    if dot2(sub(target, p), sub(target, p)) <= dot2(sub(target, q), sub(target, q)) {
        p
    } else {
        q
    }
}
fn remap(corners: [Point; 4], lo: Point, hi: Point) -> Option<[Point; 4]> {
    if hi[0] <= lo[0] || hi[1] <= lo[1] {
        return None;
    }
    let h = Homography::new(corners)?;
    let mut out = corners;
    for (p, uv) in out.iter_mut().zip(UV) {
        *p = h.map(std::array::from_fn(
            |i| if uv[i] == 0. { lo[i] } else { hi[i] },
        ))?;
    }
    convex(&out).then_some(out)
}

impl PerspectiveGrid {
    /// Sumi validates both visible faces for interactive edits. File parsing
    /// remains permissive. SAI rejects failed recalculations during a drag.
    pub fn edit_valid(&self) -> bool {
        self.is_valid() && (self.points == 2 || self.opposite().is_some())
    }
    fn edited(self) -> Option<Self> {
        self.edit_valid().then_some(self)
    }

    /// Pointer delta in canvas coordinates, preserving the grab offset.
    fn local_delta(&self, from: Point, to: Point) -> Option<Point> {
        finite(sub(self.to_local(to), self.to_local(from)))
    }

    // For a finite red vanishing point, update the signed depth distance using
    // its distance from the center. Keep the stored value when the two coincide.
    fn sync_finite_distance(&mut self) -> Option<()> {
        if self.red_finite {
            let ray = sub(self.red, self.center()?);
            let length = ray[0].hypot(ray[1]);
            if length > EPS {
                self.depth_distance = self.depth_ratio * length;
            }
        }
        Some(())
    }

    pub fn moved_red(&self, from: Point, to: Point) -> Option<Self> {
        if self.points != 3 || !self.red_finite {
            return None;
        }
        let mut g = self.clone();
        g.red = add(self.red, self.local_delta(from, to)?);
        g.sync_finite_distance()?;
        g.edited()
    }
    pub fn moved_anchor(&self, from: Point, to: Point, shift: bool) -> Option<Self> {
        if self.points != 3 {
            return None;
        }
        let mut g = self.clone();
        g.anchor = add(self.anchor, self.local_delta(from, to)?);
        if shift && self.red_finite && self.red != self.anchor {
            // Project the red vanishing point onto the translated reference line.
            g.red = project(
                (g.anchor, add(g.anchor, sub(self.red, self.anchor))),
                self.red,
            );
        }
        g.sync_finite_distance()?;
        g.edited()
    }
    pub fn rotated_red(&self, from: Point, to: Point) -> Option<Self> {
        if self.points != 3 || !self.red_finite || self.anchor == self.red {
            return None;
        }
        let (s, c) = turn(self.anchor, self.to_local(from), self.to_local(to))?.sin_cos();
        let [x, y] = sub(self.red, self.anchor);
        let mut g = self.clone();
        g.red = add(self.anchor, [c * x - s * y, s * x + c * y]);
        g.edited()
    }

    // Set the depth so the far corner over base corner i lands on `target`.
    // That far corner is H(p) = p + k*Vr in homogeneous coordinates. The
    // ratio of the base horizon evaluated at the center and at p turns the
    // k found for this corner into the depth stored for the center, which
    // also works when a finite Vr coincides with the center.
    fn fit_depth(&mut self, i: usize, target: Point) -> Option<()> {
        let p = *self.corners.get(i)?;
        let horizon = cross(
            self.local_vanishing(Axis::Green)?,
            self.local_vanishing(Axis::Blue)?,
        );
        let weight = dot(horizon, point(self.center()?)) / dot(horizon, point(p));
        let d = sub(target, p);
        if self.red_finite {
            let ray = sub(self.red, p);
            let s = dot2(d, ray) / dot2(ray, ray);
            let k = weight * s / (1. - s);
            self.depth_ratio = k / (1. + k);
            if !(-10.0..=0.95).contains(&self.depth_ratio) {
                return None;
            }
        } else {
            self.depth_distance = weight * dot2(d, unit(self.red)?);
        }
        Some(())
    }
    /// Sumi gesture: drag a far corner along its connecting red edge.
    pub fn dragged_depth(&self, i: usize, from: Point, to: Point) -> Option<Self> {
        let target = add(*self.opposite()?.get(i)?, self.local_delta(from, to)?);
        let mut g = self.clone();
        g.fit_depth(i, target)?;
        g.edited()
    }
    pub(super) fn fit_face(&mut self, far: [Point; 4]) -> Option<()> {
        // Use the longest ray to avoid a corner coincident with finite Vr.
        let i = (0..4).max_by(|&a, &b| {
            let dist = |i| {
                let d = sub(self.red, self.corners[i]);
                dot2(d, d)
            };
            dist(a).total_cmp(&dist(b))
        })?;
        self.fit_depth(i, far[i])?;
        self.sync_finite_distance()
    }

    pub fn with_surface(&self, selection: u8) -> Option<Self> {
        if self.points != 3 || !self.edit_valid() {
            return None;
        }
        // `selection` names a face of the box as currently shown.
        let old_number = usize::try_from(self.surface).ok()?;
        let new_number = *SURFACES
            .get(old_number)?
            .faces
            .get(usize::from(selection))?;
        if new_number == old_number {
            return Some(self.clone());
        }
        let (old, new) = (&SURFACES[old_number], &SURFACES[new_number]);
        // Box vertices and division counts, both in the reference box.
        let mut vertices = [[0.; 2]; 8];
        for (i, p) in old
            .vertices
            .into_iter()
            .zip(self.corners.into_iter().chain(self.opposite()?))
        {
            vertices[i] = p;
        }
        let mut counts = [0; 3];
        for (axis, n) in old.axes.into_iter().zip(self.divisions) {
            counts[axis] = n;
        }
        let mut g = self.clone();
        g.surface = new_number as i32;
        g.divisions = new.axes.map(|axis| counts[axis]);
        g.corners = std::array::from_fn(|i| vertices[new.vertices[i]]);
        let far = std::array::from_fn(|i| vertices[new.vertices[4 + i]]);
        // The new red axis is one of the current three axes. Keeping its
        // homogeneous VP also handles coincident connecting lines.
        let axis = old.axes.iter().position(|&a| a == new.axes[RED])?;
        let vp = self.local_vanishing([Axis::Green, Axis::Blue, Axis::Red][axis])?;
        g.red_finite = vp[2] != 0.;
        g.red = [vp[0], vp[1]];
        if !g.red_finite {
            // Parallel connectors: store their direction from base to far
            // face, so a reversed axis keeps its orientation.
            g.red = unit(sub(far[0], g.corners[0]))?;
        }
        g.fit_face(far)?;
        g.edited()
    }

    pub fn rotated(&self, from: Point, to: Point, shift: bool) -> Option<Self> {
        // Rotate about the centroid of the footprint, or of all eight box
        // vertices on a 3-point grid.
        let mut center = scale(self.corners.into_iter().fold([0.; 2], add), 0.25);
        if self.points == 3 {
            center = add(
                scale(center, 0.5),
                scale(self.opposite()?.into_iter().fold([0.; 2], add), 0.125),
            );
        }
        let pivot = self.to_canvas(center);
        let mut g = self.clone();
        g.angle += turn(pivot, from, to)?;
        if shift {
            let step = std::f64::consts::FRAC_PI_4;
            g.angle = (g.angle / step + 0.5).floor() * step;
        }
        // Equivalent rotation in the existing local frame.
        g.offset = add(g.offset, sub(pivot, g.to_canvas(center)));
        g.edited()
    }

    pub fn edited_corner(
        &self,
        i: usize,
        from: Point,
        to: Point,
        fixed: bool,
        shift: bool,
    ) -> Option<Self> {
        let a = *self.corners.get(i)?;
        let mut p = add(a, self.local_delta(from, to)?);
        if shift {
            let next = self.corners[(i + 1) % 4];
            let prev = self.corners[(i + 3) % 4];
            p = if fixed {
                // Snap to the diagonal through the grabbed corner, or to the
                // line through the opposite corner parallel to the other
                // diagonal. In UV that line joins the two neighbouring
                // corners pushed out to twice their distance from the
                // grabbed corner.
                let extend = |j: usize| self.map(sub(scale(UV[j], 2.), UV[i]));
                nearer_projection(
                    p,
                    (a, self.corners[(i + 2) % 4]),
                    (extend((i + 1) % 4)?, extend((i + 3) % 4)?),
                )
            } else {
                nearer_projection(p, (a, next), (a, prev))
            };
        }
        let mut g = self.clone();
        if fixed {
            let uv = self.inverse(p)?;
            let mut lo = [0.; 2];
            let mut hi = [1.; 2];
            for axis in 0..2 {
                if UV[i][axis] == 0. {
                    lo[axis] = uv[axis];
                } else {
                    hi[axis] = uv[axis];
                }
            }
            g.corners = remap(self.corners, lo, hi)?;
        } else {
            g.corners[i] = p;
        }
        g.edited()
    }

    pub fn edited_edge(
        &self,
        i: usize,
        from: Point,
        to: Point,
        fixed: bool,
        shift: bool,
    ) -> Option<Self> {
        let a = *self.corners.get(i)?;
        let j = (i + 1) % 4;
        let b = self.corners[j];
        let mut d = self.local_delta(from, to)?;
        let mut g = self.clone();
        if fixed {
            let p = add(project((a, b), self.to_local(from)), d);
            let axis = 1 - i % 2;
            let mut lo = [0.; 2];
            let mut hi = [1.; 2];
            let v = self.inverse(p)?[axis];
            if UV[i][axis] == 0. {
                lo[axis] = v;
            } else {
                hi[axis] = v;
            }
            g.corners = remap(self.corners, lo, hi)?;
        } else {
            if shift {
                d = sub(project((a, b), add(a, d)), a);
            }
            g.corners[i] = add(a, d);
            g.corners[j] = add(b, d);
        }
        g.edited()
    }

    fn with_range(&self, lo: Point, hi: Point, divisions: [u32; 3]) -> Option<Self> {
        let mut g = self.clone();
        g.divisions = divisions;
        g.corners = remap(self.corners, lo, hi)?;
        if self.points == 3 {
            g.fit_face(remap(self.opposite()?, lo, hi)?)?;
        }
        g.edited()
    }
    pub fn shifted(&self, axis: Axis, cells: i32) -> Option<Self> {
        if !self.edit_valid() || (axis == Axis::Red && self.points != 3) {
            return None;
        }
        if cells == 0 {
            return Some(self.clone());
        }
        let index = match axis {
            Axis::Green => 0,
            Axis::Blue => 1,
            Axis::Red => 2,
        };
        let d = f64::from(cells) / f64::from(self.divisions[index]);
        if axis == Axis::Red {
            let mut g = self.clone();
            g.corners = self.depth_slice(d)?;
            g.fit_face(self.depth_slice(1. + d)?)?;
            return g.edited();
        }
        let mut lo = [0.; 2];
        lo[index] = d;
        self.with_range(lo, add([1.; 2], lo), self.divisions)
    }

    /// Signed UV cell offsets of the selected corner or edge of the footprint.
    pub fn resized_cells(&self, i: usize, corner: bool, cells: [i32; 2]) -> Option<Self> {
        let uv = *UV.get(i)?;
        if (0..2).all(|axis| (!corner && axis == i % 2) || cells[axis] == 0) {
            return self.clone().edited();
        }
        let mut divisions = self.divisions;
        let mut lo = [0.; 2];
        let mut hi = [1.; 2];
        for axis in 0..2 {
            if !corner && axis == i % 2 {
                continue;
            }
            let n = i64::from(divisions[axis]);
            let d = i64::from(cells[axis]);
            // Keep the grid at least one cell wide along the edited axis.
            let count = if uv[axis] == 0. {
                let count = (n - d).max(1);
                lo[axis] = (n - count) as f64 / n as f64;
                count
            } else {
                let count = (n + d).max(1);
                hi[axis] = count as f64 / n as f64;
                count
            };
            // Sumi's persisted division counts must round-trip in 1..=100.
            if !(1..=100).contains(&count) {
                return None;
            }
            divisions[axis] = count as u32;
        }
        self.with_range(lo, hi, divisions)
    }
    /// Undo the perspective along one edge: the parameter, uniform in the
    /// grid's own space (0 at one end, 1 at the other), of the point where
    /// `canvas` projects onto base edge i, or onto the red edge from base
    /// corner i to its far corner. Base edges 2 and 3 are measured in the
    /// same direction as 0 and 1.
    pub fn edge_parameter(&self, i: usize, red: bool, canvas: Point) -> Option<f64> {
        let mut a = *self.corners.get(i)?;
        let (mut b, axis) = if red {
            (self.opposite()?[i], Axis::Red)
        } else {
            (
                self.corners[(i + 1) % 4],
                if i.is_multiple_of(2) {
                    Axis::Green
                } else {
                    Axis::Blue
                },
            )
        };
        if !red && i >= 2 {
            std::mem::swap(&mut a, &mut b);
        }
        let e = sub(b, a);
        let parameter = |p| dot2(sub(p, a), e) / dot2(e, e);
        let s = parameter(self.to_local(canvas));
        let v = self.local_vanishing(axis)?;
        let t = if v[2] == 0. {
            s
        } else {
            let v = parameter([v[0], v[1]]);
            s * (v - 1.) / (v - s)
        };
        t.is_finite().then_some(t)
    }

    /// Choose one side of the grid for the red subdivisions. They appear only
    /// in the edit overlay.
    ///
    /// Base edge i runs from corner i to corner i + 1; edges 0 and 2 run
    /// along green, 1 and 3 along blue. The subdivisions are drawn on the
    /// side face standing on the base edge picked below.
    pub fn red_divisions(&self) -> Vec<GridLine> {
        if self.points != 3 {
            return Vec::new();
        }
        // Visiting orders. Only an exact tie between two distances depends on
        // the order: the edge visited first keeps it.
        const AROUND_FOOTPRINT: [usize; 4] = [0, 1, 2, 3];
        const GREEN_EDGES_FIRST: [usize; 4] = [0, 2, 1, 3];
        // With a finite red point, take the edge whose midpoint is nearest to
        // it. With parallel red edges, measure each green edge to the blue
        // vanishing point and each blue edge to the green one: the winner is
        // the end of the footprint that recedes the most. Vanishing points at
        // infinity are skipped; if none is finite, edge 0 is used.
        let mut best = f64::INFINITY;
        let mut edge = 0;
        let order = if self.red_finite {
            AROUND_FOOTPRINT
        } else {
            GREEN_EDGES_FIRST
        };
        for i in order {
            let target = if self.red_finite {
                Some(point(self.red))
            } else {
                let other_axis = if i % 2 == 0 { Axis::Blue } else { Axis::Green };
                self.local_vanishing(other_axis)
            };
            if let Some(target) = target.and_then(affine) {
                let midpoint = scale(add(self.corners[i], self.corners[(i + 1) % 4]), 0.5);
                let d = sub(target, midpoint);
                let distance = dot2(d, d);
                if distance < best {
                    best = distance;
                    edge = i;
                }
            }
        }
        // A negative depth ratio puts the far face on the other side of the
        // base, away from the red vanishing point. The subdivisions then go
        // on the side face across the footprint from the nearest edge.
        if self.red_finite && self.depth_ratio < 0. {
            edge = (edge + 2) % 4;
        }
        let n = self.divisions[2].clamp(1, 100);
        (1..n)
            .filter_map(|i| {
                let q = self.depth_slice(f64::from(i) / f64::from(n))?;
                Some(GridLine {
                    a: finite(self.to_canvas(q[edge]))?,
                    b: finite(self.to_canvas(q[(edge + 1) % 4]))?,
                    axis: Axis::Red,
                    border: false,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;

    fn sorted<const N: usize>(mut v: [usize; N]) -> [usize; N] {
        v.sort_unstable();
        v
    }
    /// Reference vertices on a face, in index order.
    fn on_face(surface: usize) -> Vec<usize> {
        let (axis, at_end) = face(surface);
        (0..8)
            .filter(|&i| vertex_coordinates(i)[axis] == at_end)
            .collect()
    }

    #[test]
    fn surface_tables_follow_from_rolling_the_box() {
        for (number, s) in SURFACES.iter().enumerate() {
            let frame = frame_onto(number);
            // A proper rotation: the axes are a permutation and the signed
            // permutation matrix has determinant +1.
            assert_eq!(sorted(s.axes), [0, 1, 2]);
            let mut m = [[0i32; 3]; 3];
            for (k, d) in frame.iter().enumerate() {
                assert_eq!(d.axis, s.axes[k]);
                m[d.axis][k] = if d.reversed { -1 } else { 1 };
            }
            let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
            assert_eq!(det, 1, "surface {number}");
            // The red direction crosses the chosen face, pointing into the box.
            let (axis, at_end) = face(number);
            assert_eq!((frame[RED].axis, frame[RED].reversed), (axis, at_end));
            // A side face rolls over an edge along the third axis, which keeps
            // its direction; the far face rolls twice over a blue edge.
            let hinge = match number {
                0..=3 => BLUE,
                _ => GREEN,
            };
            assert_eq!((frame[hinge].axis, frame[hinge].reversed), (hinge, false));

            // Vertices: a permutation that carries each edge along local axis
            // k to an edge along reference axis axes[k].
            assert_eq!(sorted(s.vertices), [0, 1, 2, 3, 4, 5, 6, 7]);
            for i in 0..8 {
                for k in 0..3 {
                    let mut c = vertex_coordinates(i);
                    c[k] = !c[k];
                    let a = vertex_coordinates(s.vertices[i]);
                    let b = vertex_coordinates(s.vertices[vertex_index(c)]);
                    for axis in 0..3 {
                        assert_eq!(a[axis] != b[axis], axis == s.axes[k]);
                    }
                }
            }

            // Faces: local face 0 is the chosen face, 1 the one opposite it,
            // and every local face lands on the reference face it names.
            assert_eq!(sorted(s.faces), [0, 1, 2, 3, 4, 5]);
            assert_eq!(s.faces[0], number);
            assert_eq!(s.faces[1], number ^ 1);
            for (local, &reference) in s.faces.iter().enumerate() {
                let mut mapped: Vec<_> = on_face(local).iter().map(|&i| s.vertices[i]).collect();
                mapped.sort_unstable();
                assert_eq!(mapped, on_face(reference), "surface {number} face {local}");
            }
        }
        assert_eq!(SURFACES[0].vertices, [0, 1, 2, 3, 4, 5, 6, 7]);
        // Rolling four quarter turns over the same edge is the identity.
        let mut frame = REFERENCE;
        for _ in 0..4 {
            frame = quarter_turn(frame, RED, GREEN);
        }
        assert!(
            frame
                .iter()
                .zip(REFERENCE)
                .all(|(a, b)| a.axis == b.axis && a.reversed == b.reversed)
        );
    }
}
