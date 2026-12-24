//! Moving pixels: shifting by whole pixels, affine transforms, perspective
//! and SAI 2017's free deform. Without a selection the whole layer moves;
//! with one, the selected part is cut out and laid over the rest at its new
//! place, and the selection moves with it.
//!
//! Ported from GrazySAI (`crates/paint-core/src/selection.rs`: `shift_pixels`,
//! `transform_pixels`, `Warp`, `warp_pixels`, `warp_core`; notes from
//! `docs/17-selection-move.md`; commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9).
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! Pixels are sampled through [`crate::resample::sample_map`] with the same
//! kernels as SAI's resampling; beyond the source edge is transparency, so
//! edges do not smear when rotating. The functions never mutate their input:
//! they return the new tiles (see [`Moved`]) so the caller can keep the old
//! ones for undo.

use std::ops::Range;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::resample::{Mode, invert3, mul3, sample_map, square_to_quad};
use crate::selection::{
    Mask, Tiles, content_bounds, quantize, read_pixels, read_pixels_into, write_pixels,
};
use crate::tile::{self, Px, Px16, TILE, TILE_I32, Tile, TileKey, expand, tile_key};

pub mod drag;

/// The result of moving a layer's pixels.
#[derive(Clone, Debug)]
pub struct Moved {
    /// The layer's new tiles (all of them, not only the changed ones; fully
    /// transparent tiles are pruned).
    pub tiles: Tiles,
    /// The selection after the move (moved with the pixels). Empty when there
    /// was no selection.
    pub mask: Mask,
    /// Tiles whose pixels differ between the source and [`Moved::tiles`]
    /// (present in only one of them, or different), sorted. Snapshot these
    /// from the original layer for undo; they are also the tiles to redraw.
    pub touched: Vec<TileKey>,
}

impl Moved {
    fn new(src: &Tiles, tiles: Tiles, mask: Mask) -> Moved {
        let mut touched: Vec<TileKey> = src
            .keys()
            .chain(tiles.keys())
            .copied()
            .filter(|k| src.get(k) != tiles.get(k))
            .collect();
        touched.sort_unstable();
        touched.dedup();
        Moved {
            tiles,
            mask,
            touched,
        }
    }

    fn unchanged(src: &Tiles, sel: &Mask) -> Moved {
        Moved {
            tiles: src.clone(),
            mask: sel.clone(),
            touched: Vec::new(),
        }
    }
}

/// `m` over `under`, premultiplied, clamped to 1.
#[inline]
fn over(m: Px, under: Px) -> Px {
    let inv = 1.0 - m[3].min(1.0);
    [0, 1, 2, 3].map(|c| (m[c] + under[c] * inv).min(1.0))
}

/// What stays in place when the selected part is cut out: each pixel times
/// `1 − amount`.
fn kept(src: &Tiles, sel: &Mask) -> Tiles {
    let mut out = Tiles::new();
    if sel.tiles.is_empty() {
        return out;
    }
    // The immutable source keeps all identities alive for this cut. A
    // missing selection tile keeps the whole stored tile. Normalize each
    // distinct buffer once, including on layers with shared flat fills.
    let mut stationary = std::collections::HashMap::new();
    for (&key, t) in src {
        let Some(amounts) = sel.tile(key) else {
            let kept = stationary
                .entry(t.pixels_id())
                .or_insert_with(|| t.normalized());
            if let Some(tile) = kept {
                out.insert(key, tile.clone());
            }
            continue;
        };
        let mut nt = Tile::transparent();
        let mut any = false;
        for ((dst, &p), &a) in nt.raw_mut().iter_mut().zip(t.raw()).zip(amounts) {
            let keep = 1.0 - a;
            if keep > 0.0 && p[3] > 0 {
                *dst = tile::quantize(expand(p).map(|c| c * keep));
                any = true;
            }
        }
        if any {
            out.insert(key, nt);
        }
    }
    out
}

/// The layer's pixels after a shift by (`dx`, `dy`): without a selection
/// everything moves; with one the selected part is cut out and laid over the
/// rest at the new place. The selection is shifted too.
pub fn shift_pixels(src: &Tiles, sel: &Mask, dx: i32, dy: i32) -> Moved {
    if sel.tiles.is_empty() {
        return shift_whole(src, dx, dy);
    }
    Moved::new(src, shift_selected(src, sel, dx, dy), sel.shifted(dx, dy))
}

/// The rectangular part of one shifted source tile that lands in one output tile.
struct TileOverlap {
    src: usize,
    dst: usize,
    x: Range<i32>,
    y: Range<i32>,
}

impl TileOverlap {
    fn row_starts(&self) -> impl Iterator<Item = (usize, usize)> {
        (0..self.y.len()).map(|row| (self.src + row * TILE, self.dst + row * TILE))
    }
}

fn shifted_overlaps(
    (kx, ky): TileKey,
    dx: i32,
    dy: i32,
    mut visit: impl FnMut(TileKey, TileOverlap),
) {
    let side = i64::from(TILE_I32);
    let sx = i64::from(kx) * side + i64::from(dx);
    let sy = i64::from(ky) * side + i64::from(dy);
    let tiles = |s: i64| {
        s.max(i64::from(i32::MIN)).div_euclid(side)
            ..=(s + side - 1).min(i64::from(i32::MAX)).div_euclid(side)
    };
    for ny in tiles(sy) {
        for nx in tiles(sx) {
            let (tx, ty) = (nx * side, ny * side);
            let (x, y) = (sx.max(tx), sy.max(ty));
            let right = (sx + side).min(tx + side);
            let bottom = (sy + side).min(ty + side);
            if x >= right || y >= bottom {
                continue;
            }
            visit(
                (nx as i32, ny as i32),
                TileOverlap {
                    src: ((y - sy) * side + (x - sx)) as usize,
                    dst: ((y - ty) * side + (x - tx)) as usize,
                    x: (x - tx) as i32..(right - tx) as i32,
                    y: (y - ty) as i32..(bottom - ty) as i32,
                },
            );
        }
    }
}

/// Exact integer form of `tile::quantize(expand(p))`, including invalid raw pixels.
fn clamp_stored(p: Px16) -> Px16 {
    let a = p[3].min(tile::ONE);
    [p[0].min(a), p[1].min(a), p[2].min(a), a]
}

/// The whole layer moved: every result pixel comes from at most one source
/// pixel (the source tiles do not overlap), so rows are copied as they are
/// stored. What the per-pixel path makes of a stored pixel (a transparent
/// one stays out, color is limited to alpha) is done in integers: the same
/// result, much faster (a layer move's preview is recomputed while dragging).
///
/// Each result tile is made on its own core from the (at most four) source
/// tiles landing in it, and compared with the tile it replaces there: the
/// move preview redoes this every frame on the interface thread.
fn shift_whole(src: &Tiles, dx: i32, dy: i32) -> Moved {
    let mut parts: std::collections::HashMap<TileKey, Vec<(&Tile, TileOverlap)>> =
        std::collections::HashMap::new();
    for (&key, t) in src {
        shifted_overlaps(key, dx, dy, |dest, overlap| {
            parts.entry(dest).or_default().push((t, overlap));
        });
    }
    let keys: Vec<TileKey> = parts.keys().copied().collect();
    let made = crate::document::par_tiles(&keys, |dest, _| {
        let mut tile = Tile::transparent();
        let to = tile.raw_mut();
        for (t, overlap) in &parts[&dest] {
            let n = (overlap.x.end - overlap.x.start) as usize;
            for (s, d) in overlap.row_starts() {
                for (o, &p) in to[d..d + n].iter_mut().zip(&t.raw()[s..s + n]) {
                    *o = clamp_stored(p);
                }
            }
        }
        let tile = (!tile.is_empty()).then_some(tile);
        let changed = src.get(&dest) != tile.as_ref();
        (tile, changed)
    });
    let mut tiles = Tiles::new();
    let mut touched = Vec::new();
    for (key, (tile, changed)) in keys.into_iter().zip(made) {
        if changed {
            touched.push(key);
        }
        if let Some(t) = tile {
            tiles.insert(key, t);
        }
    }
    // source tiles nothing lands on are gone
    touched.extend(src.keys().filter(|k| !parts.contains_key(k)).copied());
    touched.sort_unstable();
    touched.dedup();
    Moved {
        tiles,
        mask: Mask::new(),
        touched,
    }
}

struct SelectedPart<'a> {
    pixels: &'a [Px16],
    amounts: &'a [f32],
    overlap: TileOverlap,
}

/// Cut into storage first, then composite over that quantized background.
fn selected_tile(src: Option<&Tile>, amounts: Option<&[f32]>, moved: &[SelectedPart]) -> Tile {
    let mut tile = Tile::transparent();
    let dst = tile.raw_mut();
    if let Some(t) = src {
        if let Some(amounts) = amounts {
            for ((d, &p), &k) in dst.iter_mut().zip(t.raw()).zip(amounts) {
                let keep = 1.0 - k;
                if keep == 1.0 {
                    *d = clamp_stored(p);
                } else if keep > 0.0 && p[3] != 0 {
                    *d = tile::quantize(expand(p).map(|c| c * keep));
                }
            }
        } else {
            // A missing mask tile within an active selection has zero coverage.
            for (d, &p) in dst.iter_mut().zip(t.raw()) {
                *d = clamp_stored(p);
            }
        }
    }
    for part in moved {
        let n = part.overlap.x.len();
        for (s, d) in part.overlap.row_starts() {
            let inputs = part.pixels[s..s + n].iter().zip(&part.amounts[s..s + n]);
            for (out, (&p, &k)) in dst[d..d + n].iter_mut().zip(inputs) {
                if p[3] == 0 || k == 0.0 {
                    continue;
                }
                // The stored background is premultiplied. It contributes zero
                // if transparent or if the unscaled source is already opaque.
                if k == 1.0 && (out[3] == 0 || p[3] >= tile::ONE) {
                    *out = clamp_stored(p);
                } else {
                    let m = expand(p).map(|c| c * k);
                    *out = tile::quantize(over(m, expand(*out)));
                }
            }
        }
    }
    tile
}

fn shift_selected(src: &Tiles, sel: &Mask, dx: i32, dy: i32) -> Tiles {
    let mut parts = std::collections::HashMap::with_capacity(src.len());
    for (&key, t) in src {
        parts.entry(key).or_insert_with(Vec::new);
        if let Some(amounts) = sel.tile(key)
            && amounts.iter().any(|&k| k != 0.0)
        {
            shifted_overlaps(key, dx, dy, |dest, overlap| {
                parts.entry(dest).or_default().push(SelectedPart {
                    pixels: t.raw(),
                    amounts,
                    overlap,
                });
            });
        }
    }
    let jobs: Vec<_> = parts.into_iter().collect();
    let render = |(key, moved): &(TileKey, Vec<SelectedPart>)| {
        let t = selected_tile(src.get(key), sel.tile(*key), moved);
        (!t.is_empty()).then_some((*key, t))
    };
    let config = crate::parallelism::snapshot();
    let workers = config.workers().min(jobs.len());
    if workers <= 1 {
        return jobs.iter().filter_map(render).collect();
    }
    config.scope(|scope| {
        let handles: Vec<_> = jobs
            .chunks(jobs.len().div_ceil(workers))
            .map(|chunk| scope.spawn(|| chunk.iter().filter_map(render).collect::<Vec<_>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}

/// Independent per-pixel reference used by equivalence tests and sumi-bench.
#[doc(hidden)]
pub fn shift_slow(src: &Tiles, sel: &Mask, dx: i32, dy: i32) -> Moved {
    let whole = sel.tiles.is_empty();
    let mut out = if whole { Tiles::new() } else { kept(src, sel) };
    for (&(kx, ky), t) in src {
        let amounts = sel.limit_tile((kx, ky));
        if amounts.is_some_and(|a| a.iter().all(|&v| v == 0.0)) {
            continue;
        }
        // the moved copy of this tile lands on up to four tiles
        let (sx0, sy0) = (kx * TILE_I32 + dx, ky * TILE_I32 + dy);
        let (k0, k1) = (
            tile_key(sx0, sy0),
            tile_key(sx0 + TILE_I32 - 1, sy0 + TILE_I32 - 1),
        );
        for ny in k0.1..=k1.1 {
            for nx in k0.0..=k1.0 {
                let (tx, ty) = (nx * TILE_I32, ny * TILE_I32);
                let (xs, xe) = (sx0.max(tx), (sx0 + TILE_I32).min(tx + TILE_I32));
                let (ys, ye) = (sy0.max(ty), (sy0 + TILE_I32).min(ty + TILE_I32));
                let d = out.entry((nx, ny)).or_insert_with(Tile::transparent);
                for y in ys..ye {
                    for x in xs..xe {
                        let si = ((y - sy0) * TILE_I32 + (x - sx0)) as usize;
                        let p = t.at(si);
                        if p[3] <= 0.0 {
                            continue;
                        }
                        let k = amounts.map_or(1.0, |a| a[si]);
                        if k == 0.0 {
                            continue;
                        }
                        let m = p.map(|c| c * k);
                        let (ox, oy) = ((x - tx) as usize, (y - ty) as usize);
                        d.set(ox, oy, over(m, d.get(ox, oy)));
                    }
                }
            }
        }
    }
    out.retain(|_, t| !t.is_empty());
    let mask = if whole {
        Mask::new()
    } else {
        sel.shifted(dx, dy)
    };
    Moved::new(src, out, mask)
}

/// The layer's pixels after the transform `m` (source point → result point,
/// `x' = m0·x + m1·y + m2`, `y' = m3·x + m4·y + m5`): without a selection the
/// whole layer, with one the selected part over the rest. The selection is
/// transformed the same way.
pub fn transform_pixels(src: &Tiles, sel: &Mask, m: [f64; 6], mode: Mode) -> Moved {
    warp_pixels(src, sel, Warp::Affine(m), mode)
}

/// A mapping from a source point to a result point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Warp {
    /// `x' = m0·x + m1·y + m2`, `y' = m3·x + m4·y + m5`.
    Affine([f64; 6]),
    /// A 3×3 matrix, row-major (perspective).
    Projective([f64; 9]),
    /// Free deform, as in SAI 2017: the rectangle `src` (x0, y0, x1, y1) to
    /// the quadrilateral `quad` (clockwise from the top-left). A point is a
    /// mix of the bilinear and the perspective mapping in the proportion
    /// `perspective` (0..=1, the "Perspective" slider 0–100; checked against
    /// live SAI: at 0 exactly bilinear, at 100 projective, in between a
    /// linear mix of the two; SAI's default is 0).
    Quad {
        src: [f64; 4],
        quad: [[f64; 2]; 4],
        perspective: f64,
    },
}

impl Warp {
    fn full(self) -> [f64; 9] {
        match self {
            Warp::Affine(m) => [m[0], m[1], m[2], m[3], m[4], m[5], 0.0, 0.0, 1.0],
            Warp::Projective(m) => m,
            Warp::Quad { src, quad, .. } => {
                let [x0, y0, x1, y1] = src;
                let (sw, sh) = ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9));
                let to_unit = [
                    1.0 / sw,
                    0.0,
                    -x0 / sw,
                    0.0,
                    1.0 / sh,
                    -y0 / sh,
                    0.0,
                    0.0,
                    1.0,
                ];
                mul3(square_to_quad(quad), to_unit)
            }
        }
    }

    /// Where the source point (`x`, `y`) goes.
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        self.apply_with(&self.full(), x, y)
    }

    /// [`Self::apply`] with `m` = [`Self::full`], for the many calls per pixel
    /// that [`Self::inverse`] makes: for a free deform the matrix comes from
    /// solving for the perspective, which costs far more than using it.
    fn apply_with(self, m: &[f64; 9], x: f64, y: f64) -> (f64, f64) {
        let w = m[6] * x + m[7] * y + m[8];
        let proj = (
            (m[0] * x + m[1] * y + m[2]) / w,
            (m[3] * x + m[4] * y + m[5]) / w,
        );
        match self {
            Warp::Quad {
                src,
                quad,
                perspective,
            } if perspective < 1.0 => {
                let u = (x - src[0]) / (src[2] - src[0]).max(1e-9);
                let v = (y - src[1]) / (src[3] - src[1]).max(1e-9);
                let [a, b, c, d] = quad;
                let bil = |i: usize| {
                    (1.0 - u) * (1.0 - v) * a[i]
                        + u * (1.0 - v) * b[i]
                        + u * v * c[i]
                        + (1.0 - u) * v * d[i]
                };
                let t = perspective;
                (
                    (1.0 - t) * bil(0) + t * proj.0,
                    (1.0 - t) * bil(1) + t * proj.1,
                )
            }
            _ => proj,
        }
    }

    /// The inverse mapping: result point → source point.
    fn inverse(self) -> Option<impl Fn(f64, f64) -> Option<(f64, f64)> + Sync> {
        let full = self.full();
        let inv = invert3(full)?;
        let blend = matches!(self, Warp::Quad { perspective, .. } if perspective < 1.0);
        Some(move |x: f64, y: f64| {
            let w = inv[6] * x + inv[7] * y + inv[8];
            if w.abs() < 1e-12 {
                return None;
            }
            let mut p = (
                (inv[0] * x + inv[1] * y + inv[2]) / w,
                (inv[3] * x + inv[4] * y + inv[5]) / w,
            );
            if !blend {
                return Some(p);
            }
            // mixed with bilinear: Newton's method from the perspective answer
            for _ in 0..12 {
                let f = self.apply_with(&full, p.0, p.1);
                let (ex, ey) = (f.0 - x, f.1 - y);
                if ex * ex + ey * ey < 1e-8 {
                    return Some(p);
                }
                let h = 1e-3;
                let fx = self.apply_with(&full, p.0 + h, p.1);
                let fy = self.apply_with(&full, p.0, p.1 + h);
                let (a, b, c, d) = (
                    (fx.0 - f.0) / h,
                    (fy.0 - f.0) / h,
                    (fx.1 - f.1) / h,
                    (fy.1 - f.1) / h,
                );
                let det = a * d - b * c;
                if det.abs() < 1e-12 {
                    return None;
                }
                p = (p.0 - (d * ex - b * ey) / det, p.1 - (a * ey - c * ex) / det);
            }
            let f = self.apply_with(&full, p.0, p.1);
            ((f.0 - x).hypot(f.1 - y) < 0.01).then_some(p)
        })
    }
}

/// Like [`transform_pixels`], with any mapping `warp`. A singular mapping, or
/// nothing to move, returns the input unchanged.
pub fn warp_pixels(src: &Tiles, sel: &Mask, warp: Warp, mode: Mode) -> Moved {
    warp_pixels_with(src, sel, warp, mode, warp_core)
}

/// Pre-optimization affine transform, for the comparison benchmark.
#[doc(hidden)]
pub fn transform_pixels_reference(src: &Tiles, sel: &Mask, m: [f64; 6], mode: Mode) -> Moved {
    warp_pixels_with(src, sel, Warp::Affine(m), mode, warp_core_reference)
}

type Bounds = (i32, i32, i32, i32);
type WarpCore = fn(&Tiles, &Mask, Bounds, Bounds, Mode, &[&BackMap<'_>]) -> Moved;

fn warp_pixels_with(src: &Tiles, sel: &Mask, warp: Warp, mode: Mode, core: WarpCore) -> Moved {
    let whole = sel.tiles.is_empty();
    // source area
    let bounds = if whole {
        content_bounds(src)
    } else {
        sel.bounds()
    };
    let Some((x0, y0, x1, y1)) = bounds else {
        return Moved::unchanged(src, sel);
    };
    let Some(inverse) = warp.inverse() else {
        return Moved::unchanged(src, sel);
    };
    // result area: the image of the corners
    let corners =
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| warp.apply(x as f64, y as f64));
    let dx0 = corners.iter().map(|c| c.0).fold(f64::MAX, f64::min).floor() as i32 - 1;
    let dy0 = corners.iter().map(|c| c.1).fold(f64::MAX, f64::min).floor() as i32 - 1;
    let dx1 = corners.iter().map(|c| c.0).fold(f64::MIN, f64::max).ceil() as i32 + 1;
    let dy1 = corners.iter().map(|c| c.1).fold(f64::MIN, f64::max).ceil() as i32 + 1;
    core(
        src,
        sel,
        (x0, y0, x1, y1),
        (dx0, dy0, dx1, dy1),
        mode,
        &[&inverse],
    )
}

/// An inverse mapping: result point → source point (`None` = no point).
pub(crate) type BackMap<'a> = dyn Fn(f64, f64) -> Option<(f64, f64)> + Sync + 'a;

// Amortize scoped thread creation over at least this many pixels per worker.
fn warp_workers(config: crate::parallelism::Config, pixels: usize) -> usize {
    const GRAIN: usize = TILE * TILE;
    if pixels < 2 * GRAIN {
        1
    } else {
        config.workers().min(pixels / GRAIN)
    }
}

fn for_row_bands<T: Send>(buf: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if buf.is_empty() {
        return;
    }
    let h = buf.len() / w;
    let config = crate::parallelism::snapshot();
    let workers = warp_workers(config, buf.len()).min(h);
    if workers == 1 {
        f(0, buf);
        return;
    }
    let rows = h.div_ceil(workers);
    config.scope(|scope| {
        let f = &f;
        for (i, band) in buf.chunks_mut(rows * w).enumerate() {
            scope.spawn(move || f(i * rows, band));
        }
    });
}

fn read_warp_pixels(src: &Tiles, bounds: Bounds, amounts: Option<&[f32]>) -> Vec<Px> {
    let (x0, y0, x1, y1) = bounds;
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut pixels = vec![tile::TRANSPARENT; w * h];
    for_row_bands(&mut pixels, w, |row, band| {
        read_pixels_into(src, x0, y0 + row as i32, w, band.len() / w, band);
        if let Some(amounts) = amounts {
            for (p, &amount) in band.iter_mut().zip(&amounts[row * w..]) {
                *p = p.map(|c| c * amount);
            }
        }
    });
    pixels
}

/// Split only at tile boundaries so each worker owns every tile it writes.
fn write_warp_pixels(out: &mut Tiles, dest: Bounds, data: &[Px]) {
    let (x0, y0, x1, y1) = dest;
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if data.is_empty() {
        return;
    }
    let (first, last) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
    let tile_rows = (last.1 - first.1 + 1) as usize;
    let config = crate::parallelism::snapshot();
    let workers = warp_workers(config, data.len()).min(tile_rows);
    if workers == 1 {
        write_pixels(out, x0, y0, w, h, data);
        return;
    }
    config.scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for i in 0..workers {
            let ky = first.1 + (i * tile_rows / workers) as i32;
            let end = first.1 + ((i + 1) * tile_rows / workers) as i32;
            let ys = y0.max(ky * TILE_I32);
            let ye = if i + 1 == workers { y1 } else { end * TILE_I32 };
            let mut tiles = Tiles::new();
            if !out.is_empty() {
                for ty in ky..end {
                    for tx in first.0..=last.0 {
                        if let Some(tile) = out.remove(&(tx, ty)) {
                            tiles.insert((tx, ty), tile);
                        }
                    }
                }
            }
            let band = &data[(ys - y0) as usize * w..(ye - y0) as usize * w];
            handles.push(scope.spawn(move || {
                write_pixels(&mut tiles, x0, ys, w, (ye - ys) as usize, band);
                tiles
            }));
        }
        for handle in handles {
            out.extend(handle.join().unwrap());
        }
    });
}

/// The common part of the transforms: the source is the rectangle `bounds`
/// (with a selection, its selected part), the result lies in the rectangle
/// `dest`; `layers` are the inverse mappings per overlay layer (the first is
/// at the bottom; a grid warp with "Blend" lays folds as a second layer).
pub(crate) fn warp_core(
    src: &Tiles,
    sel: &Mask,
    bounds @ (x0, y0, x1, y1): Bounds,
    dest @ (dx0, dy0, dx1, dy1): Bounds,
    mode: Mode,
    layers: &[&BackMap<'_>],
) -> Moved {
    let whole = sel.tiles.is_empty();
    let (sw, sh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let (dw, dh) = ((dx1 - dx0) as usize, (dy1 - dy0) as usize);
    let amounts = (!whole).then(|| sel.read_rect(x0, y0, sw, sh));
    let part = read_warp_pixels(src, bounds, amounts.as_deref());
    if let (Some(amounts), [inverse]) = (amounts.as_deref(), layers) {
        return warp_selected(src, sel, bounds, dest, mode, *inverse, (&part, amounts));
    }
    let mpart = amounts.map(|a| a.into_iter().map(|v| [v; 4]).collect::<Vec<_>>());
    let sample = |pixels: &[Px], inverse: &BackMap<'_>| {
        let back = |x, y| inverse(x, y).map(|(sx, sy)| (sx - x0 as f64, sy - y0 as f64));
        sample_map(pixels, sw, sh, dx0, dy0, dw, dh, mode, back)
    };

    let mut out = if whole { Tiles::new() } else { kept(src, sel) };
    let mut layers = layers.iter();
    let mut dout = if whole && let Some(&first) = layers.next() {
        // Over transparent, the clamped source survives if alpha > 0.
        // Smooth kernels already clamp to premultiplied RGBA. Nearest
        // can return any raw channel, including hidden RGB at zero alpha.
        let mut moved = sample(&part, first);
        if mode == Mode::Nearest {
            for_row_bands(&mut moved, dw, |_, band| {
                for p in band {
                    *p = if p[3] > 0.0 {
                        p.map(|c| c.clamp(0.0, 1.0))
                    } else {
                        tile::TRANSPARENT
                    };
                }
            });
        }
        moved
    } else {
        read_warp_pixels(&out, dest, None)
    };
    let mut dmask = if whole {
        Vec::new()
    } else {
        vec![0.0_f32; dw * dh]
    };
    for &inverse in layers {
        let moved = sample(&part, inverse);
        for_row_bands(&mut dout, dw, |row, band| {
            for (d, &p) in band.iter_mut().zip(&moved[row * dw..]) {
                if p[3] > 0.0 {
                    *d = over(p.map(|c| c.clamp(0.0, 1.0)), *d);
                }
            }
        });
        if let Some(mpart) = &mpart {
            let mmask = sample(mpart, inverse);
            for_row_bands(&mut dmask, dw, |row, band| {
                for (d, p) in band.iter_mut().zip(&mmask[row * dw..]) {
                    *d = d.max(quantize(p[3]));
                }
            });
        }
    }
    write_warp_pixels(&mut out, dest, &dout);
    let mut mask = Mask::new();
    if !whole {
        mask.write_rect(dx0, dy0, dw, dh, &dmask);
    }
    out.retain(|_, t| !t.is_empty());
    mask.prune();
    Moved::new(src, out, mask)
}

// Render the selected color and mask together into their final tiles. Each
// destination is owned by one worker; blend and quantize at the same points
// as the dense path, preserving any cut-layer pixels outside the destination.
fn warp_selected(
    src: &Tiles,
    sel: &Mask,
    bounds: Bounds,
    dest: Bounds,
    mode: Mode,
    inverse: &BackMap<'_>,
    source: (&[Px], &[f32]),
) -> Moved {
    let (part, amounts) = source;
    let (x0, y0, x1, y1) = bounds;
    let (sw, sh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let (dx0, dy0, dx1, dy1) = dest;
    let mut out = kept(src, sel);
    let mut mask = Mask::new();
    let first = tile_key(dx0, dy0);
    let last = tile_key(dx1 - 1, dy1 - 1);
    let keys: Vec<_> = (first.1..=last.1)
        .flat_map(|y| (first.0..=last.0).map(move |x| (x, y)))
        .collect();
    let kernel = crate::resample::MapKernel::new(mode);
    let back = |x, y| inverse(x, y).map(|(sx, sy)| (sx - x0 as f64, sy - y0 as f64));
    let get = |x: isize, y: isize| {
        if x < 0 || y < 0 || x >= sw as isize || y >= sh as isize {
            return [0.0; 5];
        }
        let i = y as usize * sw + x as usize;
        let [r, g, b, a] = part[i];
        [r, g, b, a, amounts[i]]
    };
    let render = |key: TileKey| {
        let (tx, ty) = (key.0 * TILE_I32, key.1 * TILE_I32);
        let mut tile = out.get(&key).cloned().unwrap_or_else(Tile::transparent);
        let raw = tile.raw_mut();
        let mut coverage = vec![0.0; TILE * TILE].into_boxed_slice();
        for y in dy0.max(ty)..dy1.min(ty + TILE_I32) {
            let row = (y - ty) as usize * TILE;
            for x in dx0.max(tx)..dx1.min(tx + TILE_I32) {
                let i = row + (x - tx) as usize;
                let [r, g, b, a, m] = kernel.sample((x, y), (sw, sh), &back, &get);
                if a > 0.0 {
                    raw[i] = tile::quantize(over(
                        [r, g, b, a].map(|c| c.clamp(0.0, 1.0)),
                        expand(raw[i]),
                    ));
                }
                coverage[i] = 0.0_f32.max(quantize(m));
            }
        }
        (key, tile, coverage)
    };
    let done = if (dx1 - dx0) as i64 * i64::from(dy1 - dy0) < (2 * TILE * TILE) as i64 {
        keys.into_iter().map(render).collect()
    } else {
        crate::document::par_tiles(&keys, |key, _| render(key))
    };
    for (key, tile, coverage) in done {
        out.insert(key, tile);
        if coverage.iter().any(|&m| m != 0.0) {
            mask.tiles.insert(key, coverage);
        }
    }
    out.retain(|_, tile| !tile.is_empty());
    Moved::new(src, out, mask)
}

/// Original warp core kept as the oracle for equivalence tests and sumi-bench.
fn warp_core_reference(
    src: &Tiles,
    sel: &Mask,
    (x0, y0, x1, y1): (i32, i32, i32, i32),
    (dx0, dy0, dx1, dy1): (i32, i32, i32, i32),
    mode: Mode,
    layers: &[&BackMap<'_>],
) -> Moved {
    let whole = sel.tiles.is_empty();
    let (sw, sh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    // source and selected amount as dense buffers (by tile rows, not a lookup
    // per point)
    let amounts: Vec<f32> = if whole {
        Vec::new()
    } else {
        sel.read_rect(x0, y0, sw, sh)
    };
    let f_at = |i: usize| if whole { 1.0 } else { amounts[i] };
    let part: Vec<[f32; 4]> = read_pixels(src, x0, y0, sw, sh)
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let f = f_at(i);
            p.map(|c| c * f)
        })
        .collect();
    let mpart: Vec<[f32; 4]> = if whole {
        Vec::new()
    } else {
        (0..sw * sh).map(|i| [f_at(i); 4]).collect()
    };
    let mut out = if whole { Tiles::new() } else { kept(src, sel) };
    let (dw, dh) = ((dx1 - dx0) as usize, (dy1 - dy0) as usize);
    let mut mask = Mask::new();
    // result and mask as dense buffers of the result area, into tiles at the end
    let mut dout: Vec<Px> = read_pixels(&out, dx0, dy0, dw, dh);
    let mut dmask: Vec<f32> = if whole {
        Vec::new()
    } else {
        vec![0.0; dw * dh]
    };
    for inverse in layers {
        // the inverse mapping into the source buffer's coordinates
        let back = |x: f64, y: f64| inverse(x, y).map(|(sx, sy)| (sx - x0 as f64, sy - y0 as f64));
        let moved = sample_map(&part, sw, sh, dx0, dy0, dw, dh, mode, back);
        // the moved mask is needed only with a selection (it is not read without)
        let mmask = if whole {
            Vec::new()
        } else {
            sample_map(&mpart, sw, sh, dx0, dy0, dw, dh, mode, back)
        };
        for (i, p) in moved.iter().enumerate() {
            if p[3] > 0.0 {
                dout[i] = over(p.map(|c| c.clamp(0.0, 1.0)), dout[i]);
            }
            if !whole {
                dmask[i] = dmask[i].max(quantize(mmask[i][3]));
            }
        }
    }
    write_pixels(&mut out, dx0, dy0, dw, dh, &dout);
    if !whole {
        mask.write_rect(dx0, dy0, dw, dh, &dmask);
    }
    out.retain(|_, t| !t.is_empty());
    mask.prune();
    Moved::new(src, out, mask)
}

/// Matrix (source -> result) that scales by `scale` (x, y), then rotates by
/// `degrees` (positive = clockwise on screen, since y points down), both
/// around `center`, then moves by `translate`. A sumi addition (not in
/// GrazySAI), so callers need not write matrices by hand.
pub fn scale_rotate_matrix(
    scale: (f64, f64),
    degrees: f64,
    translate: (f64, f64),
    center: (f64, f64),
) -> [f64; 6] {
    let (s, c) = degrees.to_radians().sin_cos();
    let (sx, sy) = scale;
    let (cx, cy) = center;
    let (tx, ty) = translate;
    // rotation after scaling: R·S
    let (a, b, d, e) = (c * sx, -s * sy, s * sx, c * sy);
    [
        a,
        b,
        cx + tx - a * cx - b * cy,
        d,
        e,
        cy + ty - d * cx - e * cy,
    ]
}

#[cfg(test)]
mod tests;
