//! Grid warp (the SAI 2 Alpha 2026 transform modes "Lattice" and "Mesh",
//! divisions 2×2…5×5 or custom). The grid's nodes move; points between them
//! follow the displacements of the nodes (see GrazySAI).
//! - Lattice — the nodes pull the image softly, the image does not reach the
//!   node itself: the shift is the sum of the nodes' shifts weighted by a
//!   quadratic B-spline (at 2×2 the middle moves by ¼ of the middle node's
//!   shift, as in SAI);
//! - Mesh — the image passes through the nodes: the nodes' shifts are
//!   smoothed by a Catmull–Rom spline.
//!
//! The inverse mapping is built by rasterizing small triangles; where the
//! image folds over itself, "Overwrite" keeps the top layer and "Blend" lays
//! it over the bottom one.
//!
//! Ported from GrazySAI (`crates/paint-core/src/gridwarp.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9).
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::resample::Mode;
use crate::selection::{Mask, Tiles, content_bounds};
use crate::transform::{BackMap, Moved, warp_core};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridKind {
    #[default]
    Lattice,
    Mesh,
}

/// A grid over the rectangle `src` (x0, y0, x1, y1): `cols`×`rows` cells, the
/// nodes row by row (`(rows + 1)·(cols + 1)` of them) — their places on the
/// canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GridWarp {
    pub src: [f64; 4],
    pub cols: usize,
    pub rows: usize,
    pub points: Vec<[f64; 2]>,
    pub kind: GridKind,
    /// "Blend" folds (otherwise "Overwrite").
    pub blend: bool,
}

impl GridWarp {
    /// An untouched grid: nodes at equal distances. `cols` and `rows` are
    /// clamped to 1..=32.
    pub fn new(src: [f64; 4], cols: usize, rows: usize, kind: GridKind) -> Self {
        let (cols, rows) = (cols.clamp(1, 32), rows.clamp(1, 32));
        let points = (0..=rows)
            .flat_map(|j| (0..=cols).map(move |i| (i, j)))
            .map(|(i, j)| home(src, cols, rows, i, j))
            .collect();
        Self {
            src,
            cols,
            rows,
            points,
            kind,
            blend: false,
        }
    }

    /// Node `i` (column) of row `j`.
    pub fn point(&self, i: usize, j: usize) -> [f64; 2] {
        self.points[j * (self.cols + 1) + i]
    }

    /// A node's shift from its place in the untouched grid.
    fn shift(&self, i: usize, j: usize) -> [f64; 2] {
        let p = self.point(i, j);
        let h = home(self.src, self.cols, self.rows, i, j);
        [p[0] - h[0], p[1] - h[1]]
    }

    /// Source point (`x`, `y`) → result point.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [x0, y0, x1, y1] = self.src;
        let u = ((x - x0) / (x1 - x0).max(1e-9)).clamp(0.0, 1.0);
        let v = ((y - y0) / (y1 - y0).max(1e-9)).clamp(0.0, 1.0);
        let wu = weights(self.kind, self.cols, u);
        let wv = weights(self.kind, self.rows, v);
        let (mut dx, mut dy) = (0.0, 0.0);
        for (j, &b) in wv.iter().enumerate() {
            if b == 0.0 {
                continue;
            }
            for (i, &a) in wu.iter().enumerate() {
                if a == 0.0 {
                    continue;
                }
                let d = self.shift(i, j);
                dx += a * b * d[0];
                dy += a * b * d[1];
            }
        }
        (x + dx, y + dy)
    }

    /// Points of the grid lines for display: one polyline per line of nodes,
    /// `steps` segments per cell (for Lattice straight lines between the
    /// nodes, as in SAI; for Mesh curves through the nodes).
    pub fn guide_lines(&self, steps: usize) -> Vec<Vec<[f64; 2]>> {
        let mut out = Vec::new();
        if self.kind == GridKind::Lattice {
            for j in 0..=self.rows {
                out.push((0..=self.cols).map(|i| self.point(i, j)).collect());
            }
            for i in 0..=self.cols {
                out.push((0..=self.rows).map(|j| self.point(i, j)).collect());
            }
            return out;
        }
        let steps = steps.max(1);
        let [x0, y0, x1, y1] = self.src;
        for j in 0..=self.rows {
            let y = y0 + (y1 - y0) * j as f64 / self.rows as f64;
            out.push(
                (0..=self.cols * steps)
                    .map(|k| {
                        let x = x0 + (x1 - x0) * k as f64 / (self.cols * steps) as f64;
                        let (a, b) = self.apply(x, y);
                        [a, b]
                    })
                    .collect(),
            );
        }
        for i in 0..=self.cols {
            let x = x0 + (x1 - x0) * i as f64 / self.cols as f64;
            out.push(
                (0..=self.rows * steps)
                    .map(|k| {
                        let y = y0 + (y1 - y0) * k as f64 / (self.rows * steps) as f64;
                        let (a, b) = self.apply(x, y);
                        [a, b]
                    })
                    .collect(),
            );
        }
        out
    }
}

fn home(src: [f64; 4], cols: usize, rows: usize, i: usize, j: usize) -> [f64; 2] {
    [
        src[0] + (src[2] - src[0]) * i as f64 / cols as f64,
        src[1] + (src[3] - src[1]) * j as f64 / rows as f64,
    ]
}

/// Weights of nodes `0..=n` at `t` (0..1).
fn weights(kind: GridKind, n: usize, t: f64) -> Vec<f64> {
    let mut w = vec![0.0; n + 1];
    match kind {
        GridKind::Lattice => {
            // clamped B-spline of degree min(2, n) with uniform knot spans
            let p = n.min(2);
            let inner = n + 1 - p; // number of spans
            let mut knots = vec![0.0; p + 1];
            knots.extend((1..inner).map(|k| k as f64 / inner as f64));
            knots.extend(std::iter::repeat_n(1.0, p + 1));
            for (i, wi) in w.iter_mut().enumerate() {
                *wi = basis(i, p, t, &knots);
            }
        }
        GridKind::Mesh => {
            // Catmull–Rom over the nodes; beyond the ends, continued linearly
            let x = t * n as f64;
            let k = (x.floor() as usize).min(n - 1);
            let s = x - k as f64;
            let c = [
                -0.5 * s * s * s + s * s - 0.5 * s,
                1.5 * s * s * s - 2.5 * s * s + 1.0,
                -1.5 * s * s * s + 2.0 * s * s + 0.5 * s,
                0.5 * s * s * s - 0.5 * s * s,
            ];
            for (m, &cm) in c.iter().enumerate() {
                let idx = k as isize - 1 + m as isize;
                if idx < 0 {
                    // P₋₁ = 2·P₀ − P₁
                    w[0] += 2.0 * cm;
                    w[1] -= cm;
                } else if idx > n as isize {
                    w[n] += 2.0 * cm;
                    w[n - 1] -= cm;
                } else {
                    w[idx as usize] += cm;
                }
            }
        }
    }
    w
}

/// B-spline basis function (Cox–de Boor).
fn basis(i: usize, p: usize, t: f64, k: &[f64]) -> f64 {
    if p == 0 {
        let last = t >= 1.0 && k[i + 1] >= 1.0 && k[i] < 1.0;
        return if (k[i] <= t && t < k[i + 1]) || last {
            1.0
        } else {
            0.0
        };
    }
    let a = if k[i + p] > k[i] {
        (t - k[i]) / (k[i + p] - k[i]) * basis(i, p - 1, t, k)
    } else {
        0.0
    };
    let b = if k[i + p + 1] > k[i + 1] {
        (k[i + p + 1] - t) / (k[i + p + 1] - k[i + 1]) * basis(i + 1, p - 1, t, k)
    } else {
        0.0
    };
    a + b
}

/// The layer's pixels after the grid warp (like
/// [`crate::transform::warp_pixels`]). Returns the input unchanged when there
/// is nothing to move or the result area would exceed 2^28 pixels.
pub fn warp_pixels(src: &Tiles, sel: &Mask, g: &GridWarp, mode: Mode) -> Moved {
    let unchanged = || Moved {
        tiles: src.clone(),
        mask: sel.clone(),
        touched: Vec::new(),
    };
    let whole = sel.tiles.is_empty();
    let bounds = if whole {
        content_bounds(src)
    } else {
        sel.bounds()
    };
    let Some(bounds) = bounds else {
        return unchanged();
    };
    let Some(inv) = GridInverse::new(g, 1, None) else {
        return unchanged();
    };
    let a = |x: f64, y: f64| inv.first(x, y);
    let b = |x: f64, y: f64| inv.second(x, y);
    let layers: Vec<&BackMap<'_>> = if g.blend { vec![&a, &b] } else { vec![&a] };
    let rect = source_rect(g);
    if whole && let Some(part) = part_inside(bounds, rect) {
        if part.tiles.is_empty() {
            return unchanged();
        }
        let moved = warp_core(src, &part, rect, inv.dest, mode, &layers);
        return Moved {
            mask: sel.clone(),
            ..moved
        };
    }
    warp_core(src, sel, rect, inv.dest, mode, &layers)
}

/// The part of a layer with content in `content` that a warp of `rect`
/// moves, as a selection; `None` when that is everything (nothing sticks
/// out). What lies outside the grid stays where it is: a layer's mask
/// usually reaches further than its paint, which is where the grid comes
/// from. The commit and the drag preview share this rule.
pub(crate) fn part_inside(
    content: (i32, i32, i32, i32),
    rect: (i32, i32, i32, i32),
) -> Option<Mask> {
    let inside = (
        rect.0.max(content.0),
        rect.1.max(content.1),
        rect.2.min(content.2),
        rect.3.min(content.3),
    );
    if inside == content {
        return None;
    }
    let mut part = Mask::new();
    if inside.0 < inside.2 && inside.1 < inside.3 {
        let w = (inside.2 - inside.0) as usize;
        let h = (inside.3 - inside.1) as usize;
        part.write_rect(inside.0, inside.1, w, h, &vec![1.0; w * h]);
    }
    Some(part)
}

/// The grid's source rectangle in whole pixels (what the warp reads).
pub(crate) fn source_rect(g: &GridWarp) -> (i32, i32, i32, i32) {
    let [x0, y0, x1, y1] = g.src;
    (
        x0.floor() as i32,
        y0.floor() as i32,
        x1.ceil() as i32,
        y1.ceil() as i32,
    )
}

/// The grid warp's inverse mapping as lookup tables: for each result pixel
/// the source point of the first hit and (with "Blend", at a fold) of the
/// next one. With `scale` > 1 the tables hold one entry per `scale`×`scale`
/// block (the transform drag preview, `transform::drag`); `clip` limits the
/// result area.
pub(crate) struct GridInverse {
    /// Result area in canvas pixels.
    pub dest: (i32, i32, i32, i32),
    scale: f64,
    /// Table origin and size, in blocks.
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
    first: Vec<Option<(f64, f64)>>,
    second: Vec<Option<(f64, f64)>>,
}

impl GridInverse {
    /// `None` when the result area would exceed 2^28 entries.
    pub fn new(g: &GridWarp, scale: u32, clip: Option<(i32, i32, i32, i32)>) -> Option<Self> {
        let [x0, y0, x1, y1] = g.src;
        // fine grid: cells no larger than ~6 source px, at most 400 per side
        let nu = (((x1 - x0) / 6.0).ceil() as usize).clamp(g.cols * 4, 400);
        let nv = (((y1 - y0) / 6.0).ceil() as usize).clamp(g.rows * 4, 400);
        let s = f64::from(scale.max(1));
        let si = scale.max(1) as i32;
        let fwd: Vec<[f64; 4]> = (0..=nv)
            .flat_map(|j| (0..=nu).map(move |i| (i, j)))
            .map(|(i, j)| {
                let sx = x0 + (x1 - x0) * i as f64 / nu as f64;
                let sy = y0 + (y1 - y0) * j as f64 / nv as f64;
                let (dx, dy) = g.apply(sx, sy);
                [sx, sy, dx, dy]
            })
            .collect();
        let (mut bx0, mut by0, mut bx1, mut by1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in &fwd {
            bx0 = bx0.min(p[2]);
            by0 = by0.min(p[3]);
            bx1 = bx1.max(p[2]);
            by1 = by1.max(p[3]);
        }
        let mut dest = (
            bx0.floor() as i32 - 1,
            by0.floor() as i32 - 1,
            bx1.ceil() as i32 + 1,
            by1.ceil() as i32 + 1,
        );
        if let Some((cx0, cy0, cx1, cy1)) = clip {
            dest = (
                dest.0.max(cx0),
                dest.1.max(cy0),
                dest.2.min(cx1),
                dest.3.min(cy1),
            );
        }
        // whole blocks
        let (ox, oy) = (dest.0.div_euclid(si), dest.1.div_euclid(si));
        let (ex, ey) = (
            (dest.2 + si - 1).div_euclid(si),
            (dest.3 + si - 1).div_euclid(si),
        );
        let (w, h) = ((ex - ox).max(0) as usize, (ey - oy).max(0) as usize);
        if si > 1 {
            dest = (ox * si, oy * si, ex * si, ey * si);
        }
        if w * h > 1 << 28 {
            return None;
        }
        // two layers of the inverse mapping: the first hit and (at a fold) the next
        let mut first: Vec<Option<(f64, f64)>> = vec![None; w * h];
        let mut second: Vec<Option<(f64, f64)>> = if g.blend {
            vec![None; w * h]
        } else {
            Vec::new()
        };
        let at = |i: usize, j: usize| {
            let p = fwd[j * (nu + 1) + i];
            if si > 1 {
                [p[0], p[1], p[2] / s, p[3] / s]
            } else {
                p
            }
        };
        for j in 0..nv {
            for i in 0..nu {
                let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                    raster(&tri, ox, oy, w, h, |idx, p| {
                        if g.blend && first[idx].is_some() {
                            second[idx] = Some(p);
                        } else {
                            first[idx] = Some(p);
                        }
                    });
                }
            }
        }
        Some(GridInverse {
            dest,
            scale: s,
            ox,
            oy,
            w,
            h,
            first,
            second,
        })
    }

    fn lookup(&self, table: &[Option<(f64, f64)>], x: f64, y: f64) -> Option<(f64, f64)> {
        let (x, y) = if self.scale > 1.0 {
            (x / self.scale, y / self.scale)
        } else {
            (x, y)
        };
        let (i, j) = (
            (x.floor() as i32 - self.ox) as usize,
            (y.floor() as i32 - self.oy) as usize,
        );
        if i >= self.w || j >= self.h {
            return None;
        }
        table[j * self.w + i]
    }

    /// The top layer's source point for the result point (`x`, `y`).
    pub fn first(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        self.lookup(&self.first, x, y)
    }

    /// The folded-under layer's source point ("Blend" only).
    pub fn second(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        self.lookup(&self.second, x, y)
    }

    /// Whether the fold layer is used.
    pub fn blends(&self) -> bool {
        !self.second.is_empty()
    }
}

/// The triangle `tri` (points: source x, y; result x, y) over the result's
/// pixel centers; for each one the source point (linear inside the triangle).
fn raster(
    tri: &[[f64; 4]; 3],
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
    mut put: impl FnMut(usize, (f64, f64)),
) {
    let [a, b, c] = *tri;
    let det = (b[2] - a[2]) * (c[3] - a[3]) - (c[2] - a[2]) * (b[3] - a[3]);
    if det.abs() < 1e-12 {
        return;
    }
    // only the table's pixels: the rest would be skipped below anyway
    // (a grid dragged far off the canvas has huge, mostly clipped triangles)
    if w == 0 || h == 0 {
        return;
    }
    let (tx1, ty1) = (i64::from(ox) + w as i64 - 1, i64::from(oy) + h as i64 - 1);
    let xmin = ((a[2].min(b[2]).min(c[2]) - 0.5).ceil() as i64).max(i64::from(ox));
    let xmax = ((a[2].max(b[2]).max(c[2]) - 0.5).floor() as i64).min(tx1);
    let ymin = ((a[3].min(b[3]).min(c[3]) - 0.5).ceil() as i64).max(i64::from(oy));
    let ymax = ((a[3].max(b[3]).max(c[3]) - 0.5).floor() as i64).min(ty1);
    for y in ymin..=ymax {
        for x in xmin..=xmax {
            let (x, y) = (x as i32, y as i32);
            let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let l1 = ((px - a[2]) * (c[3] - a[3]) - (c[2] - a[2]) * (py - a[3])) / det;
            let l2 = ((b[2] - a[2]) * (py - a[3]) - (px - a[2]) * (b[3] - a[3])) / det;
            let l0 = 1.0 - l1 - l2;
            let eps = -1e-9;
            if l0 < eps || l1 < eps || l2 < eps {
                continue;
            }
            let (i, j) = ((x - ox) as usize, (y - oy) as usize);
            if i >= w || j >= h {
                continue;
            }
            put(
                j * w + i,
                (
                    l0 * a[0] + l1 * b[0] + l2 * c[0],
                    l0 * a[1] + l1 * b[1] + l2 * c[1],
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::{pixel, rect};
    use crate::tile::Tile;

    fn put(t: &mut Tiles, x: i32, y: i32, p: [f32; 4]) {
        let key = crate::tile::tile_key(x, y);
        t.entry(key).or_insert_with(Tile::transparent).set(
            x.rem_euclid(256) as usize,
            y.rem_euclid(256) as usize,
            p,
        );
    }

    /// An untouched grid changes nothing; Lattice 2×2: the middle moves by ¼
    /// of the node's shift (SAI).
    #[test]
    fn lattice_matches_sai() {
        let mut g = GridWarp::new([0.0, 0.0, 400.0, 400.0], 2, 2, GridKind::Lattice);
        assert_eq!(g.apply(123.0, 77.0), (123.0, 77.0));
        g.points[4] = [260.0, 240.0];
        let (x, y) = g.apply(200.0, 200.0);
        assert!(
            (x - 215.0).abs() < 1e-9 && (y - 210.0).abs() < 1e-9,
            "{x} {y}"
        );
        assert_eq!(g.apply(0.0, 0.0), (0.0, 0.0));
        for n in 1..=5 {
            let g = GridWarp::new([10.0, 20.0, 330.0, 220.0], n, n, GridKind::Lattice);
            let (x, y) = g.apply(101.0, 99.0);
            assert!((x - 101.0).abs() < 1e-9 && (y - 99.0).abs() < 1e-9);
        }
    }

    /// Mesh passes through the nodes.
    #[test]
    fn mesh_passes_through_points() {
        let mut g = GridWarp::new([0.0, 0.0, 300.0, 300.0], 3, 3, GridKind::Mesh);
        assert_eq!(g.apply(55.0, 210.0), (55.0, 210.0));
        g.points[5] = [140.0, 130.0];
        let (x, y) = g.apply(100.0, 100.0);
        assert!((x - 140.0).abs() < 1e-9 && (y - 130.0).abs() < 1e-9);
        let (x, _) = g.apply(300.0, 150.0);
        assert!((x - 300.0).abs() < 1e-9);
    }

    /// The warp moves paint: a point in the middle follows its node.
    #[test]
    fn pixels_follow_the_grid() {
        let black = [0.0, 0.0, 0.0, 1.0];
        let mut src = Tiles::new();
        for y in 95..105 {
            for x in 95..105 {
                put(&mut src, x, y, black);
            }
        }
        for y in [0, 199] {
            put(&mut src, 0, y, black);
            put(&mut src, 199, y, black);
        }
        let mut g = GridWarp::new([0.0, 0.0, 200.0, 200.0], 2, 2, GridKind::Mesh);
        g.points[4] = [140.0, 100.0];
        let out = warp_pixels(&src, &Mask::new(), &g, Mode::Bilinear);
        assert!(pixel(&out.tiles, 140, 100)[3] > 0.0 && pixel(&out.tiles, 100, 100)[3] == 0.0);
        assert!(out.mask.tiles.is_empty(), "no selection stays no selection");
        assert_eq!(out.touched, vec![(0, 0)]);
    }

    #[test]
    fn untouched_grid_is_identity_and_selection_moves_along() {
        let mut src = Tiles::new();
        for y in 20..40 {
            for x in 20..40 {
                put(&mut src, x, y, [0.2, 0.3, 0.4, 1.0]);
            }
        }
        // Not bit-exact for the smooth modes: the fine grid's source points
        // carry ~1e-15 rounding noise, which the 1/4096 fixed-point kernel
        // lookup (in `resample`) turns into weights of up to 1/4096.
        let g = GridWarp::new([20.0, 20.0, 40.0, 40.0], 2, 2, GridKind::Lattice);
        for mode in [Mode::Nearest, Mode::Bilinear, Mode::Bicubic] {
            let out = warp_pixels(&src, &Mask::new(), &g, mode);
            for y in 18..42 {
                for x in 18..42 {
                    let (a, b) = (pixel(&out.tiles, x, y), pixel(&src, x, y));
                    for c in 0..4 {
                        assert!(
                            (a[c] - b[c]).abs() < 1e-3,
                            "{mode:?} ({x}, {y}) {a:?} {b:?}"
                        );
                    }
                }
            }
        }
        // with a selection, the selected part moves and the mask moves with it
        let sel = rect(20.0, 20.0, 40.0, 40.0);
        let mut g = GridWarp::new([20.0, 20.0, 40.0, 40.0], 1, 1, GridKind::Mesh);
        for p in &mut g.points {
            p[0] += 10.0;
        }
        let out = warp_pixels(&src, &sel, &g, Mode::Nearest);
        assert_eq!(out.mask.bounds(), Some((30, 20, 50, 40)));
        assert_eq!(pixel(&out.tiles, 25, 30)[3], 0.0);
        assert_eq!(
            pixel(&out.tiles, 45, 30),
            crate::tile::round_trip([0.2, 0.3, 0.4, 1.0])
        );
    }

    /// Without a selection, paint (or a mask) outside the grid is kept.
    #[test]
    fn what_is_outside_the_grid_stays() {
        let mut src = Tiles::new();
        for (x, y) in [(5, 5), (30, 30), (300, 40)] {
            src.entry(crate::tile::tile_key(x, y))
                .or_insert_with(Tile::transparent)
                .set(
                    x as usize % crate::TILE,
                    y as usize % crate::TILE,
                    [0.0, 0.0, 0.0, 1.0],
                );
        }
        let mut g = GridWarp::new([20.0, 20.0, 40.0, 40.0], 1, 1, GridKind::Mesh);
        for p in &mut g.points {
            p[0] += 10.0;
        }
        let out = warp_pixels(&src, &Mask::new(), &g, Mode::Nearest);
        assert!(out.mask.tiles.is_empty(), "no selection appears");
        let alpha = |x, y| pixel(&out.tiles, x, y)[3];
        assert_eq!(alpha(5, 5), 1.0);
        assert_eq!(alpha(300, 40), 1.0);
        assert_eq!(alpha(30, 30), 0.0, "the part in the grid moved");
        assert_eq!(alpha(40, 30), 1.0);
    }

    #[test]
    fn guide_lines_count_and_shape() {
        let g = GridWarp::new([0.0, 0.0, 30.0, 20.0], 3, 2, GridKind::Lattice);
        let lines = g.guide_lines(4);
        assert_eq!(lines.len(), 3 + 4);
        assert_eq!(lines[0].len(), 4);
        let g = GridWarp::new([0.0, 0.0, 30.0, 20.0], 3, 2, GridKind::Mesh);
        let lines = g.guide_lines(4);
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0].len(), 13);
        assert_eq!(lines[0][12], [30.0, 0.0]);
    }
}
