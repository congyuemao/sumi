//! Resampling (resizing and transforming) by PaintTool SAI 2's rules.
//!
//! Ported from GrazySAI (`crates/paint-core/src/resample.rs`, commit
//! 0dece6f, MIT License, Copyright (c) 2026 grazyping; format notes in its
//! `docs/12-resampling.md`); see THIRD-PARTY-NOTICES.md.
//!
//! - Interpolate linearly between kernel values tabulated every 1/64 px from −4 to +4.
//! - When shrinking, the kernel is stretched by the reduction factor.
//! - Bicubic and Lanczos 2 use a 2D window without "corners": a sample is
//!   taken only if it is within one kernel unit along at least one axis
//!   (12 of the 4×4 samples). Lanczos 3 uses the full window.
//! - Bilinear averages by area when shrinking and is a triangle when
//!   enlarging.
//! - Weights are normalized by the samples taken; beyond the edge the edge
//!   pixel repeats.
//! - Result: alpha 0..=1, color 0..=alpha (premultiplied).
//!
//! Checked there against the live program (build 2017-01-19, Canvas → Change
//! Canvas Resolution at 300%, 150% and 37%, all five modes): differences of at
//! most 1/255. The same reference images are this crate's resample test.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::selection::{Tiles, read_pixels};
use crate::tile::{TILE, Tile, tile_key};

/// Resampling method, in the order of SAI's list (`SmplMode_*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Nearest,
    Bilinear,
    #[default]
    Bicubic,
    Lanczos2,
    Lanczos3,
}

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::Nearest,
        Mode::Bilinear,
        Mode::Bicubic,
        Mode::Lanczos2,
        Mode::Lanczos3,
    ];

    /// By index, as in SAI (`SmplMode_*`).
    pub fn from_index(i: u32) -> Option<Mode> {
        Mode::ALL.get(i as usize).copied()
    }

    /// Kernel support in kernel units.
    pub fn support(self) -> f64 {
        match self {
            Mode::Nearest => 0.0,
            Mode::Bilinear => 1.0,
            Mode::Bicubic | Mode::Lanczos2 => 2.0,
            Mode::Lanczos3 => 3.0,
        }
    }

    /// Exact kernel value.
    pub fn kernel(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Mode::Nearest => f64::from(x < 0.5),
            Mode::Bilinear => (1.0 - x).max(0.0),
            // Keys cubic with a = −0.8.
            Mode::Bicubic => {
                if x < 1.0 {
                    1.2 * x * x * x - 2.2 * x * x + 1.0
                } else if x < 2.0 {
                    -0.8 * x * x * x + 4.0 * x * x - 6.4 * x + 3.2
                } else {
                    0.0
                }
            }
            Mode::Lanczos2 | Mode::Lanczos3 => {
                let a = self.support();
                if x == 0.0 {
                    1.0
                } else if x >= a {
                    0.0
                } else {
                    let p = std::f64::consts::PI * x;
                    (p.sin() / p) * ((p / a).sin() / (p / a))
                }
            }
        }
    }

    /// 512 values at 1/64 steps; `table[i]` is the kernel at (i − 256)/64.
    fn table(self) -> Vec<f32> {
        (0..512)
            .map(|i| self.kernel((f64::from(i) - 256.0) / 64.0) as f32)
            .collect()
    }
}

/// Kernel value from the table with linear interpolation (`t` in kernel units, |t| < 4).
fn lookup(table: &[f32], t: f64) -> f64 {
    let q = (t * 4096.0) as i32; // 1/4096 fixed point, as in SAI
    let idx = ((q >> 6) + 256).clamp(0, 510) as usize;
    let frac = f64::from(q & 63) / 64.0;
    let (a, b) = (f64::from(table[idx]), f64::from(table[idx + 1]));
    a + (b - a) * frac
}

/// Samples along one axis for output pixel `i`: (source index, weight, "near" sample).
fn taps(mode: Mode, table: &[f32], i: usize, src: usize, dst: usize) -> Vec<(usize, f64, bool)> {
    let scale = src as f64 / dst as f64;
    let kscale = scale.max(1.0);
    let pos = (i as f64 + 0.5) * scale; // output pixel center in source coordinates
    let last_px = src as isize - 1;
    if mode == Mode::Nearest {
        let j = (pos.floor() as isize).clamp(0, last_px) as usize;
        return vec![(j, 1.0, true)];
    }
    if mode == Mode::Bilinear && scale > 1.0 {
        // Shrinking: the share of each source pixel's area inside the output pixel.
        let (a, b) = (i as f64 * scale, (i + 1) as f64 * scale);
        return (a.floor() as isize..b.ceil() as isize)
            .filter_map(|j| {
                let w = (b.min(j as f64 + 1.0) - a.max(j as f64)).max(0.0);
                (w > 0.0).then_some((j.clamp(0, last_px) as usize, w, true))
            })
            .collect();
    }
    let reach = mode.support() * kscale;
    let first = (pos - 0.5 - reach).floor() as isize + 1;
    let last = (pos - 0.5 + reach).ceil() as isize;
    (first..last)
        .map(|j| {
            let t = (j as f64 + 0.5 - pos) / kscale;
            let w = lookup(table, t);
            (j.clamp(0, last_px) as usize, w, t.abs() < 1.0)
        })
        .collect()
}

/// Resize an image (premultiplied RGBA, 0..=1, row-major `sw × sh`) to `dw × dh`.
pub fn resize(
    src: &[[f32; 4]],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    mode: Mode,
) -> Vec<[f32; 4]> {
    let mut out = vec![[0f32; 4]; dw * dh];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let table = mode.table();
    let xt: Vec<_> = (0..dw).map(|x| taps(mode, &table, x, sw, dw)).collect();
    let yt: Vec<_> = (0..dh).map(|y| taps(mode, &table, y, sh, dh)).collect();
    let cross = matches!(mode, Mode::Bicubic | Mode::Lanczos2);
    // Output rows are independent: split them over threads (same result).
    let config = crate::parallelism::snapshot();
    let rows = dh.div_ceil(config.workers().min(16)).max(1);
    config.scope(|scope| {
        for (n, chunk) in out.chunks_mut(rows * dw).enumerate() {
            let (xt, yt) = (&xt, &yt);
            scope.spawn(move || {
                for (jj, orow) in chunk.chunks_mut(dw).enumerate() {
                    let ty = &yt[n * rows + jj];
                    for (o, tx) in orow.iter_mut().zip(xt) {
                        *o = kernel_pixel(ty, tx, cross, |sx, sy| src[sy * sw + sx]);
                    }
                }
            });
        }
    });
    out
}

/// Samples of one axis for one output pixel (see [`taps`]).
type Taps = Vec<(usize, f64, bool)>;

/// One output pixel of [`resize`] from its row and column taps; `at(sx, sy)`
/// reads a source pixel.
#[inline]
fn kernel_pixel(
    ty: &[(usize, f64, bool)],
    tx: &[(usize, f64, bool)],
    cross: bool,
    at: impl Fn(usize, usize) -> [f32; 4],
) -> [f32; 4] {
    let mut acc = [0f64; 4];
    let mut total = 0f64;
    for &(sy, wy, ny) in ty {
        for &(sx, wx, nx) in tx {
            if cross && !(nx || ny) {
                continue; // SAI leaves out the window's corners
            }
            let w = wx * wy;
            let p = at(sx, sy);
            for c in 0..4 {
                acc[c] += f64::from(p[c]) * w;
            }
            total += w;
        }
    }
    let k = if total != 0.0 { 1.0 / total } else { 0.0 };
    let a = (acc[3] * k).clamp(0.0, 1.0) as f32;
    [
        ((acc[0] * k) as f32).clamp(0.0, a),
        ((acc[1] * k) as f32).clamp(0.0, a),
        ((acc[2] * k) as f32).clamp(0.0, a),
        a,
    ]
}

// On flat input, indices do not affect the kernel. Two tap lists with
// bit-identical weights and near flags perform exactly the same operations
// in the same order. Keep a small palette for repeating resize phases.
struct TapPhases {
    ids: Vec<usize>,
    representatives: Vec<usize>,
}

impl TapPhases {
    fn repeated(taps: &[Taps]) -> Option<Self> {
        let mut reps: Vec<usize> = Vec::new();
        let mut ids = Vec::with_capacity(taps.len());
        for (i, axis) in taps.iter().enumerate() {
            let same = |&j: &usize| {
                let other = &taps[j];
                axis.len() == other.len()
                    && axis
                        .iter()
                        .zip(other)
                        .all(|(&(_, w, near), &(_, v, n))| w.to_bits() == v.to_bits() && near == n)
            };
            let id = match reps.iter().position(same) {
                Some(id) => id,
                None if reps.len() < 16 => {
                    reps.push(i);
                    reps.len() - 1
                }
                None => return None,
            };
            ids.push(id);
        }
        (reps.len() < taps.len()).then_some(Self {
            ids,
            representatives: reps,
        })
    }
}

/// Largest source span (px per axis) one block of [`resize_tiles`] reads.
const BLOCK_SPAN: usize = 1024;

/// [`resize`] for a sparse tile map (sumi addition, not in GrazySAI): the
/// `sw × sh` canvas area of `src` resized to `dw × dh`, with exactly the same
/// result as [`resize`] on the dense image, but without canvas-sized
/// buffers. Output tiles are computed in blocks whose source window is at
/// most [`BLOCK_SPAN`] px per side; blocks over empty source are skipped.
pub fn resize_tiles(src: &Tiles, sw: usize, sh: usize, dw: usize, dh: usize, mode: Mode) -> Tiles {
    let mut out = Tiles::new();
    if src.is_empty() || sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let table = mode.table();
    let xt: Vec<Taps> = (0..dw).map(|x| taps(mode, &table, x, sw, dw)).collect();
    let yt: Vec<Taps> = (0..dh).map(|y| taps(mode, &table, y, sh, dh)).collect();
    let phases = (dw >= 32 && dh >= 8)
        .then(|| Some((TapPhases::repeated(&xt)?, TapPhases::repeated(&yt)?)))
        .flatten();
    let cross = matches!(mode, Mode::Bicubic | Mode::Lanczos2);
    let span = |t: &Taps| {
        t.iter()
            .fold((usize::MAX, 0), |(a, b), &(j, _, _)| (a.min(j), b.max(j)))
    };
    let xs: Vec<(usize, usize)> = xt.iter().map(span).collect();
    let ys: Vec<(usize, usize)> = yt.iter().map(span).collect();
    // Split `range` of output pixels into blocks whose source span stays
    // within BLOCK_SPAN (at least one pixel per block).
    let blocks = |range: std::ops::Range<usize>, spans: &[(usize, usize)]| {
        let mut v = Vec::new();
        let mut start = range.start;
        while start < range.end {
            let (mut lo, mut hi) = spans[start];
            let mut end = start + 1;
            while end < range.end {
                let (a, b) = spans[end];
                if hi.max(b) - lo.min(a) + 1 > BLOCK_SPAN {
                    break;
                }
                (lo, hi) = (lo.min(a), hi.max(b));
                end += 1;
            }
            v.push((start..end, lo, hi));
            start = end;
        }
        v
    };
    let (ntx, nty) = (dw.div_ceil(TILE), dh.div_ceil(TILE));
    let keys: Vec<(usize, usize)> = (0..nty)
        .flat_map(|ty| (0..ntx).map(move |tx| (tx, ty)))
        .collect();
    let config = crate::parallelism::snapshot();
    let per = keys.len().div_ceil(config.workers().min(16)).max(1);
    let has_tiles = |x0: usize, y0: usize, x1: usize, y1: usize| {
        let (k0, k1) = (
            tile_key(x0 as i32, y0 as i32),
            tile_key(x1 as i32, y1 as i32),
        );
        (k0.1..=k1.1).any(|ky| (k0.0..=k1.0).any(|kx| src.contains_key(&(kx, ky))))
    };
    let render = |part: &[(usize, usize)]| {
        let mut done = Vec::new();
        for &(tx, ty) in part {
            let xr = tx * TILE..((tx + 1) * TILE).min(dw);
            let yr = ty * TILE..((ty + 1) * TILE).min(dh);
            let mut tile: Option<Tile> = None;
            for (yb, sy0, sy1) in blocks(yr.clone(), &ys) {
                for (xb, sx0, sx1) in blocks(xr.clone(), &xs) {
                    if !has_tiles(sx0, sy0, sx1, sy1) {
                        continue;
                    }
                    let (bw, bh) = (sx1 - sx0 + 1, sy1 - sy0 + 1);
                    let buf = read_pixels(src, sx0 as i32, sy0 as i32, bw, bh);
                    let t = tile.get_or_insert_with(Tile::transparent);
                    let dst = t.raw_mut();
                    if let Some((xp, yp)) = &phases
                        && xb.len() * yb.len() > xp.representatives.len() * yp.representatives.len()
                        && buf.iter().all(|p| *p == buf[0])
                    {
                        let flat = buf[0];
                        let mut pattern =
                            Vec::with_capacity(xp.representatives.len() * yp.representatives.len());
                        for &j in &yp.representatives {
                            for &i in &xp.representatives {
                                pattern.push(crate::tile::quantize(kernel_pixel(
                                    &yt[j],
                                    &xt[i],
                                    cross,
                                    |_, _| flat,
                                )));
                            }
                        }
                        let first = pattern[0];
                        let solid = pattern.iter().all(|&p| p == first);
                        for y in yb.clone() {
                            let start = (y - ty * TILE) * TILE + (xb.start - tx * TILE);
                            let row = &mut dst[start..start + xb.len()];
                            if solid {
                                row.fill(first);
                            } else {
                                let palette = &pattern[yp.ids[y] * xp.representatives.len()..];
                                for (p, &i) in row.iter_mut().zip(&xp.ids[xb.clone()]) {
                                    *p = palette[i];
                                }
                            }
                        }
                        continue;
                    }
                    for y in yb.clone() {
                        for x in xb.clone() {
                            let p = kernel_pixel(&yt[y], &xt[x], cross, |sx, sy| {
                                buf[(sy - sy0) * bw + sx - sx0]
                            });
                            dst[(y - ty * TILE) * TILE + (x - tx * TILE)] =
                                crate::tile::quantize(p);
                        }
                    }
                }
            }
            if let Some(t) = tile.filter(|t| !t.is_empty()) {
                done.push(((tx as i32, ty as i32), t));
            }
        }
        done
    };
    if keys.len() == 1 || config.workers() == 1 {
        return render(&keys).into_iter().collect();
    }
    config.scope(|scope| {
        let handles: Vec<_> = keys
            .chunks(per)
            .map(|part| scope.spawn(|| render(part)))
            .collect();
        for h in handles {
            out.extend(h.join().expect("resample worker panicked"));
        }
    });
    out
}

/// Sample by an arbitrary mapping from an output point to a source point
/// (`map`; `None` = no point). Same kernel as [`resize`]; when shrinking it is
/// stretched by the local scale (from neighbouring points). Beyond the
/// source edge is transparency; weights are normalized over the whole window.
/// The result is `dw × dh` with its top-left corner at (`ox`, `oy`).
#[allow(
    clippy::too_many_arguments,
    reason = "hot inner function: parameters kept separate"
)]
pub fn sample_map(
    src: &[[f32; 4]],
    sw: usize,
    sh: usize,
    ox: i32,
    oy: i32,
    dw: usize,
    dh: usize,
    mode: Mode,
    map: impl Fn(f64, f64) -> Option<(f64, f64)> + Sync,
) -> Vec<[f32; 4]> {
    let kernel = MapKernel::new(mode);
    let get = |x: isize, y: isize| -> [f32; 4] {
        if x < 0 || y < 0 || x >= sw as isize || y >= sh as isize {
            [0.0; 4]
        } else {
            src[y as usize * sw + x as usize]
        }
    };
    let mut out = vec![[0f32; 4]; dw * dh];
    if dw == 0 {
        return out;
    }
    let config = crate::parallelism::snapshot();
    if dw * dh < 65536 || config.workers() == 1 {
        for (j, row) in out.chunks_mut(dw).enumerate() {
            for (i, p) in row.iter_mut().enumerate() {
                *p = kernel.sample((ox + i as i32, oy + j as i32), (sw, sh), &map, &get);
            }
        }
        return out;
    }
    let rows = dh.div_ceil(config.workers().min(16)).max(1);
    config.scope(|scope| {
        for (n, chunk) in out.chunks_mut(rows * dw).enumerate() {
            let (map, kernel, get) = (&map, &kernel, &get);
            scope.spawn(move || {
                for (jj, orow) in chunk.chunks_mut(dw).enumerate() {
                    let j = n * rows + jj;
                    for (i, o) in orow.iter_mut().enumerate() {
                        let p = (ox + i as i32, oy + j as i32);
                        *o = kernel.sample(p, (sw, sh), map, get);
                    }
                }
            });
        }
    });
    out
}

pub(crate) struct MapKernel {
    mode: Mode,
    weights: &'static [f64],
    cross: bool,
}

impl MapKernel {
    pub(crate) fn new(mode: Mode) -> Self {
        use std::sync::OnceLock;
        static WEIGHTS: [OnceLock<Box<[f64]>>; 5] = [const { OnceLock::new() }; 5];
        if mode == Mode::Nearest {
            return Self {
                mode,
                weights: &[],
                cross: false,
            };
        }
        let weights = WEIGHTS[mode as usize].get_or_init(|| {
            let table = mode.table();
            // lookup first truncates to the 1/4096 grid. Evaluating that
            // exact grid once gives bit-identical weights for every call.
            (-16384..=16384)
                .map(|q| lookup(&table, f64::from(q) / 4096.0))
                .collect()
        });
        Self {
            mode,
            weights,
            cross: matches!(mode, Mode::Bicubic | Mode::Lanczos2),
        }
    }

    #[inline]
    fn weight(&self, t: f64) -> f64 {
        let q = (t * 4096.0) as i32;
        // The end intervals of every table are zero, also outside support.
        self.weights[(q.clamp(-16384, 16384) + 16384) as usize]
    }

    // A fifth channel, when present, is selection coverage. Its alpha
    // uses exactly the same weights and accumulation order as a second
    // sample of [coverage; 4]. The pixel and mask share the inverse map.
    #[inline]
    pub(crate) fn sample<const N: usize>(
        &self,
        (px, py): (i32, i32),
        (sw, sh): (usize, usize),
        map: &impl Fn(f64, f64) -> Option<(f64, f64)>,
        get: &impl Fn(isize, isize) -> [f32; N],
    ) -> [f32; N] {
        let (cx, cy) = (f64::from(px) + 0.5, f64::from(py) + 0.5);
        let Some((sx, sy)) = map(cx, cy) else {
            return [0.0; N];
        };
        if self.mode == Mode::Nearest {
            return get(sx.floor() as isize, sy.floor() as isize);
        }
        let k = match (map(cx + 1.0, cy), map(cx, cy + 1.0)) {
            (Some((ax, ay)), Some((bx, by))) => {
                let (u, v) = ((ax - sx, ay - sy), (bx - sx, by - sy));
                // The 1-norm bounds hypot. Below this conservative cutoff
                // both lengths (including rounding) are discarded by max(1).
                if u.0.abs() + u.1.abs() < 0.99 && v.0.abs() + v.1.abs() < 0.99 {
                    1.0
                } else {
                    u.0.hypot(u.1).max(v.0.hypot(v.1)).max(1.0)
                }
            }
            _ => 1.0,
        };
        let reach = self.mode.support() * k;
        let (x0, x1) = (
            (sx - 0.5 - reach).floor() as isize + 1,
            (sx - 0.5 + reach).ceil() as isize,
        );
        let (y0, y1) = (
            (sy - 0.5 - reach).floor() as isize + 1,
            (sy - 0.5 + reach).ceil() as isize,
        );
        if x1 < 0 || y1 < 0 || x0 >= sw as isize || y0 >= sh as isize {
            return [0.0; N];
        }

        let tap = |x: isize| {
            let tx = (x as f64 + 0.5 - sx) / k;
            (tx.abs() >= 1.0, self.weight(tx))
        };
        // Most windows are at most six pixels wide. Reuse each horizontal
        // weight across the rows without changing their summation order.
        let mut xt = [(false, 0.0); 6];
        let count = x1.saturating_sub(x0) as usize;
        let cached = count <= xt.len();
        if cached {
            for (v, x) in xt.iter_mut().zip(x0..x1) {
                *v = tap(x);
            }
        }
        let mut acc = [0f64; N];
        let mut total = 0f64;
        for y in y0..y1 {
            let ty = (y as f64 + 0.5 - sy) / k;
            let wy = self.weight(ty);
            let omit_far = self.cross && ty.abs() >= 1.0;
            let mut add = |x, (far, wx): (bool, f64)| {
                if omit_far && far {
                    return;
                }
                let w = wx * wy;
                if w == 0.0 {
                    return;
                }
                total += w;
                let p = get(x, y);
                for c in 0..N {
                    acc[c] += f64::from(p[c]) * w;
                }
            };
            if cached {
                for (x, &t) in (x0..x1).zip(&xt) {
                    add(x, t);
                }
            } else {
                for x in x0..x1 {
                    add(x, tap(x));
                }
            }
        }
        let mut out = [0.0; N];
        if total.abs() > 1e-9 {
            let a = (acc[3] / total).clamp(0.0, 1.0);
            for c in 0..3 {
                out[c] = (acc[c] / total).clamp(0.0, a) as f32;
            }
            out[3] = a as f32;
            if N == 5 {
                out[4] = (acc[4] / total).clamp(0.0, 1.0) as f32;
            }
        }
        out
    }
}

/// Sample by an affine matrix: `inv` maps an output point to a source point,
/// `x = inv[0]·X + inv[1]·Y + inv[2]`, `y = inv[3]·X + inv[4]·Y + inv[5]`.
#[allow(clippy::too_many_arguments, reason = "mirrors sample_map's parameters")]
pub fn affine(
    src: &[[f32; 4]],
    sw: usize,
    sh: usize,
    inv: [f64; 6],
    ox: i32,
    oy: i32,
    dw: usize,
    dh: usize,
    mode: Mode,
) -> Vec<[f32; 4]> {
    sample_map(src, sw, sh, ox, oy, dw, dh, mode, |x, y| {
        Some((
            inv[0] * x + inv[1] * y + inv[2],
            inv[3] * x + inv[4] * y + inv[5],
        ))
    })
}

/// Projective 3×3 matrix (row-major) mapping the unit square
/// (0,0)-(1,0)-(1,1)-(0,1) to the quadrilateral `q` (same corner order).
pub fn square_to_quad(q: [[f64; 2]; 4]) -> [f64; 9] {
    let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = q;
    let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let det = dx1 * dy2 - dx2 * dy1;
    let (g, h) = if det.abs() < 1e-12 {
        (0.0, 0.0)
    } else {
        ((dx3 * dy2 - dx2 * dy3) / det, (dx1 * dy3 - dx3 * dy1) / det)
    };
    [
        x1 - x0 + g * x1,
        x3 - x0 + h * x3,
        x0,
        y1 - y0 + g * y1,
        y3 - y0 + h * y3,
        y0,
        g,
        h,
        1.0,
    ]
}

/// Inverse of a 3×3 matrix (`None` = singular).
pub fn invert3(m: [f64; 9]) -> Option<[f64; 9]> {
    let [a, b, c, d, e, f, g, h, i] = m;
    let (ca, cb, cc) = (e * i - f * h, -(d * i - f * g), d * h - e * g);
    let det = a * ca + b * cb + c * cc;
    if det.abs() < 1e-12 {
        return None;
    }
    let r = [
        ca,
        -(b * i - c * h),
        b * f - c * e,
        cb,
        a * i - c * g,
        -(a * f - c * d),
        cc,
        -(a * h - b * g),
        a * e - b * d,
    ];
    Some(r.map(|v| v / det))
}

/// Product of two 3×3 matrices.
pub fn mul3(a: [f64; 9], b: [f64; 9]) -> [f64; 9] {
    let mut r = [0.0; 9];
    for i in 0..3 {
        for j in 0..3 {
            r[i * 3 + j] = (0..3).map(|k| a[i * 3 + k] * b[k * 3 + j]).sum();
        }
    }
    r
}

/// Inverse of an affine matrix (`None` = singular).
pub fn invert_affine(m: [f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[4] - m[1] * m[3];
    if det.abs() < 1e-12 {
        return None;
    }
    let (a, b, d, e) = (m[4] / det, -m[1] / det, -m[3] / det, m[0] / det);
    Some([a, b, -(a * m[2] + b * m[5]), d, e, -(d * m[2] + e * m[5])])
}

#[cfg(test)]
pub(crate) use tests::reference_sample_map;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bicubic_kernel_is_keys_with_minus_0_8() {
        let k = |x| Mode::Bicubic.kernel(x);
        assert_eq!(k(0.0), 1.0);
        assert!(k(1.0).abs() < 1e-12 && k(2.0).abs() < 1e-12);
        // a = −0.8: the value at 1.5 is a/8
        assert!((k(1.5) + 0.1).abs() < 1e-12);
    }

    #[test]
    fn same_size_is_identity_and_flat_stays_flat() {
        let src: Vec<[f32; 4]> = (0..12 * 9)
            .map(|i| {
                let a = (i % 7) as f32 / 6.0;
                [a * 0.5, a * 0.25, a, a]
            })
            .collect();
        for mode in Mode::ALL {
            let out = resize(&src, 12, 9, 12, 9, mode);
            for (a, b) in out.iter().zip(&src) {
                for c in 0..4 {
                    assert!((a[c] - b[c]).abs() < 1e-5, "{mode:?}");
                }
            }
            let flat = vec![[0.2, 0.3, 0.4, 0.5]; 30 * 20];
            for p in resize(&flat, 30, 20, 71, 9, mode) {
                assert!(
                    (p[3] - 0.5).abs() < 1e-5 && (p[0] - 0.2).abs() < 1e-5,
                    "{mode:?}"
                );
            }
        }
    }

    #[test]
    fn affine_identity_and_matrix_helpers() {
        let src: Vec<[f32; 4]> = (0..16).map(|i| [0.0, 0.0, i as f32 / 15.0, 1.0]).collect();
        let out = affine(
            &src,
            4,
            4,
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            0,
            0,
            4,
            4,
            Mode::Nearest,
        );
        assert_eq!(out, src);
        let m = [2.0, 0.5, 3.0, -1.0, 1.5, 7.0];
        let inv = invert_affine(m).unwrap();
        let back = invert_affine(inv).unwrap();
        for (a, b) in m.iter().zip(back) {
            assert!((a - b).abs() < 1e-9);
        }
        let q = square_to_quad([[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]]);
        let i3 = invert3(q).unwrap();
        let id = mul3(q, i3);
        for (k, v) in id.iter().enumerate() {
            let want = if k % 4 == 0 { 1.0 } else { 0.0 };
            assert!((v - want).abs() < 1e-9);
        }
    }

    /// The tiled resize gives exactly what the dense one gives, for growing,
    /// shrinking (including a strong reduction whose blocks get split) and
    /// mixed scales, with tiles missing here and there.
    #[test]
    fn resize_tiles_matches_dense_resize() {
        use crate::selection::{read_pixels, write_pixels};
        let (sw, sh) = (2100usize, 300usize);
        let mut dense = vec![[0f32; 4]; sw * sh];
        let mut seed = 12345u32;
        for (i, p) in dense.iter_mut().enumerate() {
            let (x, y) = (i % sw, i / sw);
            // leave a whole tile column empty, to exercise skipping
            if (256..512).contains(&x) && y < 256 {
                continue;
            }
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let a = ((seed >> 16) % 256) as f32 / 255.0;
            // on the stored grid, so the tiles hold exactly `dense`
            *p = crate::tile::round_trip([a * 0.3, a * 0.6, a, a]);
        }
        let mut tiles = Tiles::new();
        write_pixels(&mut tiles, 0, 0, sw, sh, &dense);
        tiles.retain(|_, t| !t.is_empty());
        for (dw, dh) in [(3000, 420), (37, 19), (600, 90), (5, 700), (1, 1)] {
            for mode in Mode::ALL {
                let want: Vec<_> = resize(&dense, sw, sh, dw, dh, mode)
                    .into_iter()
                    .map(crate::tile::round_trip)
                    .collect();
                let got = read_pixels(&resize_tiles(&tiles, sw, sh, dw, dh, mode), 0, 0, dw, dh);
                assert!(want == got, "{mode:?} {dw}x{dh}");
            }
        }
    }
    fn reference_resize_tiles(
        src: &Tiles,
        sw: usize,
        sh: usize,
        dw: usize,
        dh: usize,
        mode: Mode,
    ) -> Tiles {
        let mut out = Tiles::new();
        if src.is_empty() || sw == 0 || sh == 0 || dw == 0 || dh == 0 {
            return out;
        }
        let table = mode.table();
        let xt: Vec<Taps> = (0..dw).map(|x| taps(mode, &table, x, sw, dw)).collect();
        let yt: Vec<Taps> = (0..dh).map(|y| taps(mode, &table, y, sh, dh)).collect();
        let cross = matches!(mode, Mode::Bicubic | Mode::Lanczos2);
        let span = |t: &Taps| {
            t.iter()
                .fold((usize::MAX, 0), |(a, b), &(j, _, _)| (a.min(j), b.max(j)))
        };
        let xs: Vec<(usize, usize)> = xt.iter().map(span).collect();
        let ys: Vec<(usize, usize)> = yt.iter().map(span).collect();
        // Split `range` of output pixels into blocks whose source span stays
        // within BLOCK_SPAN (at least one pixel per block).
        let blocks = |range: std::ops::Range<usize>, spans: &[(usize, usize)]| {
            let mut v = Vec::new();
            let mut start = range.start;
            while start < range.end {
                let (mut lo, mut hi) = spans[start];
                let mut end = start + 1;
                while end < range.end {
                    let (a, b) = spans[end];
                    if hi.max(b) - lo.min(a) + 1 > BLOCK_SPAN {
                        break;
                    }
                    (lo, hi) = (lo.min(a), hi.max(b));
                    end += 1;
                }
                v.push((start..end, lo, hi));
                start = end;
            }
            v
        };
        let (ntx, nty) = (dw.div_ceil(TILE), dh.div_ceil(TILE));
        let keys: Vec<(usize, usize)> = (0..nty)
            .flat_map(|ty| (0..ntx).map(move |tx| (tx, ty)))
            .collect();
        let config = crate::parallelism::snapshot();
        let per = keys.len().div_ceil(config.workers().min(16)).max(1);
        let has_tiles = |x0: usize, y0: usize, x1: usize, y1: usize| {
            let (k0, k1) = (
                tile_key(x0 as i32, y0 as i32),
                tile_key(x1 as i32, y1 as i32),
            );
            (k0.1..=k1.1).any(|ky| (k0.0..=k1.0).any(|kx| src.contains_key(&(kx, ky))))
        };
        config.scope(|scope| {
            let handles: Vec<_> = keys
                .chunks(per)
                .map(|part| {
                    let (xt, yt, xs, ys) = (&xt, &yt, &xs, &ys);
                    let (blocks, has_tiles) = (&blocks, &has_tiles);
                    scope.spawn(move || {
                        let mut done = Vec::new();
                        for &(tx, ty) in part {
                            let xr = tx * TILE..((tx + 1) * TILE).min(dw);
                            let yr = ty * TILE..((ty + 1) * TILE).min(dh);
                            let mut tile: Option<Tile> = None;
                            for (yb, sy0, sy1) in blocks(yr.clone(), ys) {
                                for (xb, sx0, sx1) in blocks(xr.clone(), xs) {
                                    if !has_tiles(sx0, sy0, sx1, sy1) {
                                        continue;
                                    }
                                    let (bw, bh) = (sx1 - sx0 + 1, sy1 - sy0 + 1);
                                    let buf = read_pixels(src, sx0 as i32, sy0 as i32, bw, bh);
                                    let t = tile.get_or_insert_with(Tile::transparent);
                                    for y in yb.clone() {
                                        for x in xb.clone() {
                                            let p =
                                                kernel_pixel(&yt[y], &xt[x], cross, |sx, sy| {
                                                    buf[(sy - sy0) * bw + sx - sx0]
                                                });
                                            t.set(x - tx * TILE, y - ty * TILE, p);
                                        }
                                    }
                                }
                            }
                            if let Some(t) = tile.filter(|t| !t.is_empty()) {
                                done.push(((tx as i32, ty as i32), t));
                            }
                        }
                        done
                    })
                })
                .collect();
            for h in handles {
                out.extend(h.join().expect("resample worker panicked"));
            }
        });
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn reference_sample_one(
        o: &mut [f32; 4],
        (px, py): (i32, i32),
        (sw, sh): (usize, usize),
        mode: Mode,
        cross: bool,
        table: &[f32],
        map: &impl Fn(f64, f64) -> Option<(f64, f64)>,
        get: &impl Fn(isize, isize) -> [f32; 4],
    ) {
        let (cx, cy) = (f64::from(px) + 0.5, f64::from(py) + 0.5);
        let Some((sx, sy)) = map(cx, cy) else { return };
        if mode == Mode::Nearest {
            *o = get(sx.floor() as isize, sy.floor() as isize);
            return;
        }
        // Local scale: how far the source point moves per output pixel.
        let k = match (map(cx + 1.0, cy), map(cx, cy + 1.0)) {
            (Some((ax, ay)), Some((bx, by))) => ((ax - sx).hypot(ay - sy))
                .max((bx - sx).hypot(by - sy))
                .max(1.0),
            _ => 1.0,
        };
        let reach = mode.support() * k;
        let (x0, x1) = (
            (sx - 0.5 - reach).floor() as isize + 1,
            (sx - 0.5 + reach).ceil() as isize,
        );
        let (y0, y1) = (
            (sy - 0.5 - reach).floor() as isize + 1,
            (sy - 0.5 + reach).ceil() as isize,
        );
        if x1 < 0 || y1 < 0 || x0 >= sw as isize || y0 >= sh as isize {
            return;
        }
        let mut acc = [0f64; 4];
        let mut total = 0f64;
        for y in y0..y1 {
            let ty = (y as f64 + 0.5 - sy) / k;
            let wy = lookup(table, ty);
            for x in x0..x1 {
                let tx = (x as f64 + 0.5 - sx) / k;
                if cross && tx.abs() >= 1.0 && ty.abs() >= 1.0 {
                    continue;
                }
                let w = lookup(table, tx) * wy;
                if w == 0.0 {
                    continue;
                }
                total += w;
                let p = get(x, y);
                for c in 0..4 {
                    acc[c] += f64::from(p[c]) * w;
                }
            }
        }
        if total.abs() > 1e-9 {
            let a = (acc[3] / total).clamp(0.0, 1.0);
            let px = [0, 1, 2].map(|c| (acc[c] / total).clamp(0.0, a) as f32);
            *o = [px[0], px[1], px[2], a as f32];
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reference_sample_map(
        src: &[[f32; 4]],
        sw: usize,
        sh: usize,
        ox: i32,
        oy: i32,
        dw: usize,
        dh: usize,
        mode: Mode,
        map: impl Fn(f64, f64) -> Option<(f64, f64)> + Sync,
    ) -> Vec<[f32; 4]> {
        let table = mode.table();
        let cross = matches!(mode, Mode::Bicubic | Mode::Lanczos2);
        let get = |x: isize, y: isize| -> [f32; 4] {
            if x < 0 || y < 0 || x >= sw as isize || y >= sh as isize {
                [0.0; 4]
            } else {
                src[y as usize * sw + x as usize]
            }
        };
        let mut out = vec![[0f32; 4]; dw * dh];
        if dw == 0 {
            return out;
        }
        let config = crate::parallelism::snapshot();
        let rows = dh.div_ceil(config.workers().min(16)).max(1);
        config.scope(|scope| {
            for (n, chunk) in out.chunks_mut(rows * dw).enumerate() {
                let (map, table, get) = (&map, &table, &get);
                scope.spawn(move || {
                    for (jj, orow) in chunk.chunks_mut(dw).enumerate() {
                        let j = n * rows + jj;
                        for (i, o) in orow.iter_mut().enumerate() {
                            let p = (ox + i as i32, oy + j as i32);
                            reference_sample_one(o, p, (sw, sh), mode, cross, table, map, get);
                        }
                    }
                });
            }
        });
        out
    }

    #[test]
    fn perf_resize_tiles_matches_original() {
        use crate::selection::{perf_tests::Rng, write_pixels};
        let mut rng = Rng::new(0x6252ed1);
        for case in 0..255 {
            let sw = if case % 11 == 0 {
                263
            } else {
                1 + rng.next(30) as usize
            };
            let sh = 1 + rng.next(23) as usize;
            let (dw, dh) = match case % 6 {
                0 => (1, 1),
                1 => (sw * 2, sh * 2),
                2 => (sw.div_ceil(3), sh.div_ceil(2)),
                3 => (sw, sh),
                4 => (sw.div_ceil(2), sh * 3),
                _ => (1 + rng.next(280) as usize, 1 + rng.next(35) as usize),
            };
            let p = rng.pixel();
            let mut tiles = Tiles::new();
            let dense: Vec<_> = (0..sw * sh)
                .map(|i| {
                    if case % 3 == 0 || (case % 3 == 1 && i % sw > sw / 2) {
                        p
                    } else {
                        rng.pixel()
                    }
                })
                .collect();
            write_pixels(&mut tiles, 0, 0, sw, sh, &dense);
            if case % 11 == 0 {
                tiles.remove(&(0, 0));
            }
            let mode = Mode::ALL[case % 5];
            assert_eq!(
                resize_tiles(&tiles, sw, sh, dw, dh, mode),
                reference_resize_tiles(&tiles, sw, sh, dw, dh, mode),
                "case {case}"
            );
        }
    }
    #[test]
    fn perf_resize_max_side_strip_matches_original() {
        let side = crate::document::MAX_SIDE as usize;
        let mut tiles = Tiles::new();
        let mut edge = Tile::transparent();
        edge.set((side - 1) % TILE, 0, [0.125, 0.25, 0.375, 0.5]);
        tiles.insert((((side - 1) / TILE) as i32, 0), edge);
        for mode in Mode::ALL {
            assert_eq!(
                resize_tiles(&tiles, side, 1, 37, 3, mode),
                reference_resize_tiles(&tiles, side, 1, 37, 3, mode)
            );
        }
    }
    #[test]
    fn perf_mapped_float_bits_match_original() {
        use crate::selection::perf_tests::Rng;
        let mut rng = Rng::new(0xd4533eb);
        for case in 0..200 {
            let (sw, sh) = (1 + rng.next(14) as usize, 1 + rng.next(15) as usize);
            let src: Vec<_> = (0..sw * sh).map(|_| rng.pixel()).collect();
            let scale = [
                0.25,
                0.99,
                1.0,
                f64::from_bits(1f64.to_bits() + 1),
                1.35,
                3.5,
            ][case % 6];
            let offset = (f64::from(rng.next(8192)) - 4096.0) / 4096.0;
            let map = |x: f64, y: f64| {
                if x + y < 0.0 {
                    None
                } else {
                    Some((
                        scale * x + offset,
                        scale * y + x * y * (case % 3) as f64 / 128.0,
                    ))
                }
            };
            let mode = Mode::ALL[case % 5];
            let old = reference_sample_map(&src, sw, sh, -2, -1, 19, 17, mode, map);
            let new = sample_map(&src, sw, sh, -2, -1, 19, 17, mode, map);
            assert!(
                new.iter()
                    .zip(old)
                    .all(|(p, q)| p.map(f32::to_bits) == q.map(f32::to_bits)),
                "case {case}"
            );
        }
    }
}
