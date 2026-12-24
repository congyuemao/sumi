//! Selection: a mask of 0..=1 over the canvas. An empty mask means "no
//! selection": painting is allowed everywhere.
//!
//! As in PaintTool SAI 2: rectangle, lasso, magic wand; a new area replaces
//! the selection, with Shift it is added, with Alt subtracted, with Shift+Alt
//! only the intersection stays. Also: select all / invert, grow and shrink
//! (SAI 2017's "Dilate/Erode Selection"), marching-ants outline, selection
//! from layer opacity, the closing-gaps fill (`magic_wand_closing`) and the
//! lasso fill with enclosed areas (`lasso_fill`).
//!
//! Ported from GrazySAI (`crates/paint-core/src/selection.rs`, the mask and
//! selection-building half; the pixel-moving half is in
//! [`crate::transform`]; notes from `docs/17-selection-move.md`; commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9).
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! GrazySAI stores masks as `u16` in 0..=2^15 in 64 px tiles; here a mask is
//! `f32` in 0..=1 in sumi's 256 px tiles. Where GrazySAI's results depend on
//! that quantization (polygon coverage, thresholds, the 8-bit color compare
//! of the magic wand), the values are rounded the same way, so results match
//! value for value.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geometry::{HI, LO, Pt, coverage};
use crate::tile::{self, Px, TILE, TILE_I32, TRANSPARENT, Tile, TileKey, expand, tile_key};

/// A layer's pixel tiles (the type of [`crate::Layer::tiles`]).
pub type Tiles = HashMap<TileKey, Tile>;

/// Values per mask tile.
pub const MASK_LEN: usize = TILE * TILE;

/// GrazySAI's fixed-point "one" (masks and pixels are `u16` in 0..=ONE).
/// Used to reproduce its rounding.
const ONE: f32 = 32768.0;

/// Round to GrazySAI's mask grid (multiples of 1/2^15), as its
/// `(c * ONE + 0.5) as u16` does. Exact in `f32`.
#[inline]
pub(crate) fn quantize(v: f32) -> f32 {
    (v.clamp(0.0, 1.0) * ONE + 0.5).floor() / ONE
}

static ZERO_TILE: [f32; MASK_LEN] = [0.0; MASK_LEN];

/// How a new area is combined with the current selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

impl Combine {
    /// From the modifier keys, as in SAI: Shift adds, Alt subtracts,
    /// Shift+Alt intersects.
    pub fn from_modifiers(shift: bool, alt: bool) -> Combine {
        match (shift, alt) {
            (true, true) => Combine::Intersect,
            (true, false) => Combine::Add,
            (false, true) => Combine::Subtract,
            (false, false) => Combine::Replace,
        }
    }
}

/// A sparse selection mask: 256×256 tiles of `f32` in 0..=1 (row-major,
/// same keys as layer tiles). A missing tile is all zeros.
///
/// A mask without tiles means "no selection" (see [`Mask::amount`]);
/// operations that build or change a selection prune all-zero tiles, so a
/// selection that ends up empty becomes "no selection", as in GrazySAI.
///
/// Tiles are owned boxes, so cloning a mask copies all of them. Documents
/// share whole masks instead (the selection and `LayerMask::hide` are
/// `Arc<Mask>`), so copying a document copies no mask and only an edit
/// copies one; sharing tile by tile would touch about 70 places for little.
#[derive(Clone, Default, PartialEq)]
pub struct Mask {
    pub tiles: HashMap<TileKey, Box<[f32]>>,
}

impl std::fmt::Debug for Mask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mask")
            .field("tiles", &self.tiles.len())
            .field("bounds", &self.bounds())
            .finish()
    }
}

#[inline]
fn local(x: i32, y: i32) -> usize {
    (y.rem_euclid(TILE_I32) * TILE_I32 + x.rem_euclid(TILE_I32)) as usize
}

impl Mask {
    pub fn new() -> Self {
        Self::default()
    }

    /// No value is selected (no tiles, or only zeros).
    pub fn is_empty(&self) -> bool {
        self.tiles.values().all(|t| t.iter().all(|&v| v == 0.0))
    }

    /// The value at a pixel (0 where there is no tile).
    pub fn get(&self, x: i32, y: i32) -> f32 {
        self.tiles
            .get(&tile_key(x, y))
            .map_or(0.0, |t| t[local(x, y)])
    }

    /// Set the value at a pixel, allocating its tile.
    pub fn set(&mut self, x: i32, y: i32, v: f32) {
        self.tile_mut(tile_key(x, y))[local(x, y)] = v;
    }

    pub fn tile(&self, key: TileKey) -> Option<&[f32]> {
        self.tiles.get(&key).map(|t| &t[..])
    }

    /// A tile's values, allocating a zero tile if needed.
    pub fn tile_mut(&mut self, key: TileKey) -> &mut [f32] {
        self.tiles
            .entry(key)
            .or_insert_with(|| vec![0.0; MASK_LEN].into_boxed_slice())
    }

    /// How much of a pixel is selected, 0..=1; without a selection (no
    /// tiles), 1 everywhere.
    pub fn amount(&self, x: i32, y: i32) -> f32 {
        if self.tiles.is_empty() {
            return 1.0;
        }
        self.get(x, y)
    }

    /// The selection tile that limits editing in tile `key`: `None` = no
    /// limit (there is no selection). A missing tile while a selection exists
    /// is all zeros: editing there is not allowed.
    pub fn limit_tile(&self, key: TileKey) -> Option<&[f32]> {
        if self.tiles.is_empty() {
            return None;
        }
        Some(self.tile(key).unwrap_or(&ZERO_TILE))
    }

    /// Drop all-zero tiles.
    pub fn prune(&mut self) {
        self.tiles.retain(|_, t| t.iter().any(|&v| v != 0.0));
    }

    /// Bounds of the non-zero values: (x0, y0, x1, y1), x1 and y1 exclusive.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        self.bounds_in(i32::MIN, i32::MIN, i32::MAX, i32::MAX)
    }

    /// Bounds of selected pixels inside an exclusive rectangle.
    pub(crate) fn bounds_in(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> Option<(i32, i32, i32, i32)> {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (&(tx, ty), tile) in &self.tiles {
            let (ox, oy) = (i64::from(tx) * TILE as i64, i64::from(ty) * TILE as i64);
            let local =
                |edge: i32, origin: i64| (i64::from(edge) - origin).clamp(0, TILE as i64) as usize;
            let cols = local(left, ox)..local(right, ox);
            if cols.is_empty() {
                continue;
            }
            for row in local(top, oy)..local(bottom, oy) {
                let start = row * TILE + cols.start;
                let line = &tile[start..start + cols.len()];
                let Some(first) = line.iter().position(|&v| v != 0.0) else {
                    continue;
                };
                let last = line.iter().rposition(|&v| v != 0.0).unwrap_or(first);
                let x = ox + cols.start as i64;
                let y = (oy + row as i64) as i32;
                x0 = x0.min((x + first as i64) as i32);
                x1 = x1.max((x + last as i64 + 1) as i32);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
        (x0 < x1).then_some((x0, y0, x1, y1))
    }

    /// Read a `w`×`h` rectangle from (`x0`, `y0`) into a row-major buffer.
    pub fn read_rect(&self, x0: i32, y0: i32, w: usize, h: usize) -> Vec<f32> {
        let mut out = vec![0.0; w * h];
        if w == 0 || h == 0 {
            return out;
        }
        let (x1, y1) = (x0 + w as i32, y0 + h as i32);
        let (k0, k1) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
        for ky in k0.1..=k1.1 {
            for kx in k0.0..=k1.0 {
                let Some(t) = self.tiles.get(&(kx, ky)) else {
                    continue;
                };
                let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
                let (xs, xe) = (x0.max(tx), x1.min(tx + TILE_I32));
                for y in y0.max(ty)..y1.min(ty + TILE_I32) {
                    let row = ((y - ty) * TILE_I32) as usize;
                    let src = &t[row + (xs - tx) as usize..row + (xe - tx) as usize];
                    let o = (y - y0) as usize * w + (xs - x0) as usize;
                    out[o..o + src.len()].copy_from_slice(src);
                }
            }
        }
        out
    }

    /// Write a `w`×`h` rectangle at (`x0`, `y0`) from a row-major buffer
    /// (the inverse of [`Mask::read_rect`]); missing tiles are created.
    pub fn write_rect(&mut self, x0: i32, y0: i32, w: usize, h: usize, data: &[f32]) {
        if w == 0 || h == 0 {
            return;
        }
        let (x1, y1) = (x0 + w as i32, y0 + h as i32);
        let (k0, k1) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
        for ky in k0.1..=k1.1 {
            for kx in k0.0..=k1.0 {
                let t = self.tile_mut((kx, ky));
                let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
                let (xs, xe) = (x0.max(tx), x1.min(tx + TILE_I32));
                for y in y0.max(ty)..y1.min(ty + TILE_I32) {
                    let row = ((y - ty) * TILE_I32) as usize;
                    let o = (y - y0) as usize * w + (xs - x0) as usize;
                    t[row + (xs - tx) as usize..row + (xe - tx) as usize]
                        .copy_from_slice(&data[o..o + (xe - xs) as usize]);
                }
            }
        }
    }

    /// Set every value in the rectangle `[x0, x1) × [y0, y1)` to `v`.
    fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, v: f32) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (k0, k1) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
        for ky in k0.1..=k1.1 {
            for kx in k0.0..=k1.0 {
                let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
                let (xs, xe) = (x0.max(tx), x1.min(tx + TILE_I32));
                let (ys, ye) = (y0.max(ty), y1.min(ty + TILE_I32));
                let t = self.tile_mut((kx, ky));
                for y in ys..ye {
                    let row = ((y - ty) * TILE_I32) as usize;
                    t[row + (xs - tx) as usize..row + (xe - tx) as usize].fill(v);
                }
            }
        }
    }

    /// Combine the area `area` with this selection.
    ///
    /// Add keeps the larger value, Subtract multiplies by `1 − area`,
    /// Intersect keeps the smaller value.
    pub fn combine(&mut self, area: &Mask, mode: Combine) {
        match mode {
            Combine::Replace => *self = area.clone(),
            Combine::Add => {
                for (k, t) in &area.tiles {
                    let dst = self.tile_mut(*k);
                    for (d, &s) in dst.iter_mut().zip(t.iter()) {
                        *d = d.max(s);
                    }
                }
            }
            Combine::Subtract => {
                for (k, t) in &area.tiles {
                    if let Some(dst) = self.tiles.get_mut(k) {
                        for (d, &s) in dst.iter_mut().zip(t.iter()) {
                            // (GrazySAI rounds this down to its 1/2^15 grid)
                            *d *= 1.0 - s;
                        }
                    }
                }
            }
            Combine::Intersect => {
                let keys: Vec<TileKey> = self.tiles.keys().copied().collect();
                for k in keys {
                    match area.tiles.get(&k) {
                        Some(t) => {
                            let dst = self.tile_mut(k);
                            for (d, &s) in dst.iter_mut().zip(t.iter()) {
                                *d = d.min(s);
                            }
                        }
                        None => {
                            self.tiles.remove(&k);
                        }
                    }
                }
            }
        }
        self.prune();
    }

    /// Select the whole `width`×`height` canvas.
    pub fn all(width: u32, height: u32) -> Mask {
        rect(0.0, 0.0, width as f64, height as f64)
    }

    /// Invert the selection within the `width`×`height` canvas.
    pub fn invert(&mut self, width: u32, height: u32) {
        *self = self.inverted(width, height);
    }

    /// [`Self::invert`] into a new mask: the inverse is built from scratch,
    /// so a caller keeping the original needs no copy of it first.
    pub fn inverted(&self, width: u32, height: u32) -> Mask {
        let (w, h) = (width as i32, height as i32);
        let mut out = Mask::new();
        if w > 0 && h > 0 {
            let (k0, k1) = (tile_key(0, 0), tile_key(w - 1, h - 1));
            for ky in k0.1..=k1.1 {
                for kx in k0.0..=k1.0 {
                    let src = self.tile((kx, ky)).unwrap_or(&ZERO_TILE);
                    let mut t = vec![0.0; MASK_LEN].into_boxed_slice();
                    let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
                    for y in ty..(ty + TILE_I32).min(h) {
                        for x in tx..(tx + TILE_I32).min(w) {
                            let i = ((y - ty) * TILE_I32 + x - tx) as usize;
                            t[i] = 1.0 - src[i];
                        }
                    }
                    out.tiles.insert((kx, ky), t);
                }
            }
        }
        out.prune();
        out
    }

    /// Grow (`grow`) or shrink the selection by 1 px: the largest or smallest
    /// value among a pixel and its eight neighbours.
    pub fn grow(&mut self, grow: bool) {
        self.grow_by(1, grow);
    }

    /// Grow or shrink by `n` pixels. Steps alternate a 3×3 square and a
    /// cross, starting with the square. The resulting corners are cut at
    /// 45°. Growing a rectangle by 25 px cuts 12 px off each corner.
    pub fn grow_by(&mut self, n: u32, grow: bool) {
        let Some((x0, y0, x1, y1)) = self.bounds() else {
            return;
        };
        let pad = if grow { n as i32 } else { 0 };
        let (ox, oy) = (x0 - pad, y0 - pad);
        let (bw, bh) = ((x1 - x0 + 2 * pad) as usize, (y1 - y0 + 2 * pad) as usize);
        let buf = self.read_rect(ox, oy, bw, bh);
        let buf = morph(buf, bw, bh, n, grow, 0.0);
        let mut out = Mask::new();
        out.write_rect(ox, oy, bw, bh, &buf);
        *self = out;
        self.prune();
    }

    /// Border segments of the selection (thresholded at one half) in canvas
    /// coordinates, for the "marching ants". Neighbouring segments of one
    /// line are joined. Each segment is `[start, end]` along a pixel edge:
    /// horizontal segments lie between rows `y − 1` and `y`, vertical ones
    /// between columns `x − 1` and `x`.
    pub fn outline(&self) -> Vec<[(i32, i32); 2]> {
        let Some((x0, y0, x1, y1)) = self.bounds() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        self.outline_axis::<false>((x0, x1), (y0, y1), &mut out);
        self.outline_axis::<true>((y0, y1), (x0, x1), &mut out);
        out
    }

    // Scan along u at fixed v, with the axes swapped for vertical edges.
    // Sorting tile positions rather than individual segments preserves the
    // original line order even for noisy masks with many one-pixel edges.
    fn outline_axis<const VERTICAL: bool>(
        &self,
        (u0, u1): (i32, i32),
        (v0, v1): (i32, i32),
        out: &mut Vec<[(i32, i32); 2]>,
    ) {
        let point = |u, v| if VERTICAL { (v, u) } else { (u, v) };
        let index = |u, v| if VERTICAL { u * TILE + v } else { v * TILE + u };
        let mut spans = Vec::new();
        for (&(x, y), tile) in &self.tiles {
            let (tu, tv) = point(x, y);
            if !(u0.div_euclid(TILE_I32)..=(u1 - 1).div_euclid(TILE_I32)).contains(&tu)
                // Include the final seam even if the mask stores a
                // completely empty tile just beyond its nonzero bounds.
                || !(v0.div_euclid(TILE_I32)..=v1.div_euclid(TILE_I32)).contains(&tv)
            {
                continue;
            }
            let prev = self.tile(point(tu, tv - 1)).unwrap_or(&ZERO_TILE);
            spans.push((tv, tu, &tile[..], prev));
            // Each seam belongs to the tile after it. If that tile is
            // missing, we still need the edge against transparent space.
            if self.tile(point(tu, tv + 1)).is_none() {
                spans.push((tv + 1, tu, &ZERO_TILE[..], &tile[..]));
            }
        }
        spans.sort_unstable_by_key(|&(tv, tu, ..)| (tv, tu));
        for band in spans.chunk_by(|a, b| a.0 == b.0) {
            let origin = i64::from(band[0].0) * TILE as i64;
            let lo = origin.max(i64::from(v0));
            let hi = (origin + TILE as i64 - 1).min(i64::from(v1));
            for line in lo..=hi {
                let v = (line - origin) as usize;
                let mut end = None;
                for &(.., tu, tile, prev) in band {
                    let before = if v == 0 { prev } else { tile };
                    let row = (v + TILE - 1) % TILE;
                    let start = tu * TILE_I32;
                    let from = u0.max(start);
                    let to = u1.min(start.saturating_add(TILE_I32));
                    let mut run = None;
                    for u in from..=to {
                        let x = (u - start) as usize;
                        let edge =
                            u < to && (tile[index(x, v)] >= 0.5) != (before[index(x, row)] >= 0.5);
                        match (edge, run) {
                            (true, None) => run = Some(u),
                            (false, Some(a)) => {
                                let b = point(u, line as i32);
                                // Join a run split at the tile boundary, even
                                // if the selected side changes at that point.
                                if end == Some(a) {
                                    out.last_mut().unwrap()[1] = b;
                                } else {
                                    out.push([point(a, line as i32), b]);
                                }
                                end = Some(u);
                                run = None;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// This mask moved by whole pixels (`dx`, `dy`) (GrazySAI's `shift_mask`).
    pub fn shifted(&self, dx: i32, dy: i32) -> Mask {
        let mut out = Mask::new();
        for (&(kx, ky), t) in &self.tiles {
            out.write_rect(kx * TILE_I32 + dx, ky * TILE_I32 + dy, TILE, TILE, t);
        }
        out.prune();
        out
    }
}

/// Grow (`grow`, maximum) or shrink (minimum) the values of a dense
/// `bw`×`bh` map by `n` px, like SAI 2017 (selection and "Outline"): steps
/// alternate a 3×3 square and a cross, the first being the square, so corners
/// are cut at 45°. Beyond the map edge the value is `outside`. Rows are split
/// over threads.
pub fn morph(
    mut buf: Vec<f32>,
    bw: usize,
    bh: usize,
    n: u32,
    grow: bool,
    outside: f32,
) -> Vec<f32> {
    if bw == 0 || bh == 0 || n == 0 {
        return buf;
    }
    let binary = |p: f32| p.to_bits() == 0 || p.to_bits() == 1.0f32.to_bits();
    if binary(outside) && buf.len() == bw * bh && buf.iter().all(|&p| binary(p)) {
        morph_bits(&mut buf, bw, bh, n, grow, outside);
        return buf;
    }
    let pick = |a: f32, b: f32| if grow { a.max(b) } else { a.min(b) };
    let at = |buf: &[f32], x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= bw as isize || y >= bh as isize {
            outside
        } else {
            buf[y as usize * bw + x as usize]
        }
    };
    let config = crate::parallelism::snapshot();
    let rows = bh.div_ceil(config.workers().min(16)).max(1);
    // one pass: each result row by `f(x, y)`
    let pass = |f: &(dyn Fn(isize, isize) -> f32 + Sync)| -> Vec<f32> {
        let mut out = vec![0.0; bw * bh];
        if out.len() < 65536 {
            for (y, line) in out.chunks_mut(bw).enumerate() {
                for (x, p) in line.iter_mut().enumerate() {
                    *p = f(x as isize, y as isize);
                }
            }
            return out;
        }
        config.scope(|scope| {
            for (k, chunk) in out.chunks_mut(rows * bw).enumerate() {
                scope.spawn(move || {
                    for (i, o) in chunk.iter_mut().enumerate() {
                        let idx = k * rows * bw + i;
                        *o = f((idx % bw) as isize, (idx / bw) as isize);
                    }
                });
            }
        });
        out
    };
    for step in 0..n {
        buf = if step % 2 == 0 {
            // square: along the row, then along the column
            let row =
                pass(&|x, y| pick(pick(at(&buf, x - 1, y), at(&buf, x, y)), at(&buf, x + 1, y)));
            pass(&|x, y| pick(pick(at(&row, x, y - 1), at(&row, x, y)), at(&row, x, y + 1)))
        } else {
            pass(&|x, y| {
                [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .fold(at(&buf, x, y), |v, &(dx, dy)| {
                        pick(v, at(&buf, x + dx, y + dy))
                    })
            })
        };
    }
    buf
}

// For a hard mask, union is maximum and intersection is minimum. Pack
// the foreground for dilation (the background for erosion), then propagate
// 64 decisions at once. The halo and unused bits keep the outside value
// at every step, even when the final word is only partly inside the map.
fn morph_bits(buf: &mut [f32], w: usize, h: usize, n: u32, grow: bool, outside: f32) {
    let words = w.div_ceil(64);
    let stride = words + 2;
    let border = if (outside == 1.0) == grow {
        u64::MAX
    } else {
        0
    };
    let mut bits = vec![border; (h + 2) * stride];
    let mut next = bits.clone();
    let tail = u64::MAX >> ((64 - w % 64) % 64);
    for (y, row) in buf.chunks_exact(w).enumerate() {
        let start = (y + 1) * stride + 1;
        for (word, pixels) in bits[start..start + words].iter_mut().zip(row.chunks(64)) {
            *word = pixels
                .iter()
                .enumerate()
                .fold(0, |v, (i, &p)| v | (u64::from((p == 1.0) == grow) << i));
        }
        bits[start + words - 1] |= border & !tail;
    }
    let horizontal = |row: &[u64], x: usize| {
        row[x] | (row[x] << 1) | (row[x - 1] >> 63) | (row[x] >> 1) | (row[x + 1] << 63)
    };
    for step in 0..n {
        for y in 1..=h {
            let top = &bits[(y - 1) * stride..y * stride];
            let mid = &bits[y * stride..(y + 1) * stride];
            let bottom = &bits[(y + 1) * stride..(y + 2) * stride];
            let dst = &mut next[y * stride..(y + 1) * stride];
            if step % 2 == 0 {
                for (i, word) in dst[1..=words].iter_mut().enumerate() {
                    let x = i + 1;
                    *word = horizontal(top, x) | horizontal(mid, x) | horizontal(bottom, x);
                }
            } else {
                for (i, word) in dst[1..=words].iter_mut().enumerate() {
                    let x = i + 1;
                    *word = top[x] | horizontal(mid, x) | bottom[x];
                }
            }
            dst[words] = (dst[words] & tail) | (border & !tail);
        }
        std::mem::swap(&mut bits, &mut next);
    }
    for (y, row) in buf.chunks_exact_mut(w).enumerate() {
        let start = (y + 1) * stride + 1;
        for (&word, pixels) in bits[start..start + words].iter().zip(row.chunks_mut(64)) {
            for (i, p) in pixels.iter_mut().enumerate() {
                *p = f32::from(((word >> i) & 1 != 0) == grow);
            }
        }
    }
}

/// A rectangle (canvas coordinates; edges may be fractional, giving partial
/// coverage).
pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Mask {
    let ints = [x0, y0, x1, y1]
        .iter()
        .all(|v| v.is_finite() && v.fract() == 0.0);
    if !ints {
        return polygon(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
    }
    // Whole-pixel edges: coverage is exactly 1 inside and 0 outside, so fill
    // directly (same result as `polygon`, without 16 sub-rows per row).
    let c = |v: f64| v.clamp(LO, HI) as i32;
    let (l, r) = (c(x0.min(x1)), c(x0.max(x1)));
    let (t, b) = (c(y0.min(y1)), c(y0.max(y1)));
    let mut out = Mask::new();
    if (r - l) as u64 * (b - t) as u64 > 1 << 29 {
        return out;
    }
    out.fill_rect(l, t, r, b, 1.0);
    out
}

/// Rasterize an inscribed ellipse using exact horizontal spans and 32 sub-rows
/// per pixel, so edges have area coverage instead of polygon facets.
/// `clip` bounds allocation without moving the ellipse's center or changing its
/// radii; degenerate/non-finite rectangles produce an empty mask.
pub fn ellipse(rect: [f64; 4], antialias: bool, clip: [i32; 4]) -> Mask {
    let mut out = Mask::new();
    if !rect.iter().all(|v| v.is_finite()) {
        return out;
    }
    let [x0, y0, x1, y1] = rect;
    let (x0, x1, y0, y1) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
    // Halve before adding/subtracting to keep finite extreme corners usable.
    let (cx, cy) = (x0 * 0.5 + x1 * 0.5, y0 * 0.5 + y1 * 0.5);
    let (rx, ry) = (x1 * 0.5 - x0 * 0.5, y1 * 0.5 - y0 * 0.5);
    if rx <= 0.0 || ry <= 0.0 {
        return out;
    }
    let left = x0.max(f64::from(clip[0])).clamp(LO, HI).floor() as i32;
    let right = x1.min(f64::from(clip[2])).clamp(LO, HI).ceil() as i32;
    let top = y0.max(f64::from(clip[1])).clamp(LO, HI).floor() as i32;
    let bottom = y1.min(f64::from(clip[3])).clamp(LO, HI).ceil() as i32;
    if left >= right || top >= bottom || (right - left) as u64 * (bottom - top) as u64 > 1 << 29 {
        return out;
    }
    for y in top..bottom {
        let lo = f64::from(y).max(y0);
        let hi = (f64::from(y) + 1.0).min(y1);
        let row = ellipse_row([cx, cy, rx, ry], [lo, hi], left..right, antialias);
        out.write_rect(left, y, row.len(), 1, &row);
    }
    out.prune();
    out
}

/// Integrate only the row's overlap with the ellipse bounds so subpixel ellipses
/// cannot fall between fixed samples and disappear arbitrarily.
fn ellipse_row(
    [cx, cy, rx, ry]: [f64; 4],
    [lo, hi]: [f64; 2],
    columns: std::ops::Range<i32>,
    antialias: bool,
) -> Vec<f32> {
    let spans: [(f64, f64); 32] = std::array::from_fn(|i| {
        let y = lo + (hi - lo) * (i as f64 + 0.5) / 32.0;
        let dy = (y - cy) / ry;
        let half = rx * (1.0 - dy * dy).max(0.0).sqrt();
        (cx - half, cx + half)
    });
    let inner_left = spans.iter().map(|s| s.0).fold(f64::NEG_INFINITY, f64::max);
    let inner_right = spans.iter().map(|s| s.1).fold(f64::INFINITY, f64::min);
    columns
        .map(|x| {
            let x = f64::from(x);
            let area = if x >= inner_left && x + 1.0 <= inner_right {
                hi - lo
            } else {
                spans
                    .iter()
                    .map(|&(left, right)| ((x + 1.0).min(right) - x.max(left)).max(0.0))
                    .sum::<f64>()
                    * (hi - lo)
                    / 32.0
            };
            if antialias {
                quantize(area as f32)
            } else {
                f32::from(area > 0.5)
            }
        })
        .collect()
}

/// A polygon (lasso) with an antialiased edge: each value is the exact
/// fraction of the pixel's area inside (non-zero winding).
pub fn polygon(points: &[Pt]) -> Mask {
    let mut out = Mask::new();
    if points.len() < 3 {
        return out;
    }
    let (left, top, w, h, cov) = coverage(&[points.to_vec()]);
    let q: Vec<f32> = cov.iter().map(|&c| quantize(c)).collect();
    out.write_rect(left, top, w, h, &q);
    out.prune();
    out
}

/// The lasso polygon with or without antialiasing (without it a pixel is
/// selected when more than half of it is covered): the tool's
/// "Antialiasing" checkbox, as in SAI.
pub fn polygon_aa(points: &[Pt], aa: bool) -> Mask {
    let mut m = polygon(points);
    if !aa {
        for t in m.tiles.values_mut() {
            for v in t.iter_mut() {
                *v = if *v > 0.5 { 1.0 } else { 0.0 };
            }
        }
        m.prune();
    }
    m
}

/// A premultiplied pixel as straight 8-bit RGBA, rounded exactly like
/// GrazySAI (through its `u16` premultiplied format and `to_rgba8`), so the
/// tolerance compares match.
pub fn to_rgba8(p: Px) -> [u8; 4] {
    let q = p.map(|c| (c.clamp(0.0, 1.0) * ONE + 0.5) as u32);
    let a = q[3];
    if a == 0 {
        return [0; 4];
    }
    let f = |v: u32| -> u8 { ((v.min(a) * 255 + a / 2) / a) as u8 };
    [
        f(q[0]),
        f(q[1]),
        f(q[2]),
        ((a * 255 + ONE as u32 / 2) / ONE as u32) as u8,
    ]
}

/// Read a `w`×`h` rectangle of pixels from (`x0`, `y0`), row-major.
pub fn read_pixels(tiles: &Tiles, x0: i32, y0: i32, w: usize, h: usize) -> Vec<Px> {
    let mut out = vec![TRANSPARENT; w * h];
    read_pixels_into(tiles, x0, y0, w, h, &mut out);
    out
}

/// Expand present tiles into a pre-zeroed rectangle (missing tiles stay transparent).
pub(crate) fn read_pixels_into(
    tiles: &Tiles,
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    out: &mut [Px],
) {
    if w == 0 || h == 0 {
        return;
    }
    let (x1, y1) = (x0 + w as i32, y0 + h as i32);
    let (k0, k1) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
    for ky in k0.1..=k1.1 {
        for kx in k0.0..=k1.0 {
            let Some(t) = tiles.get(&(kx, ky)) else {
                continue;
            };
            let px = t.raw();
            let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
            let (xs, xe) = (x0.max(tx), x1.min(tx + TILE_I32));
            for y in y0.max(ty)..y1.min(ty + TILE_I32) {
                let row = ((y - ty) * TILE_I32) as usize;
                let src = &px[row + (xs - tx) as usize..row + (xe - tx) as usize];
                let o = (y - y0) as usize * w + (xs - x0) as usize;
                for (d, &s) in out[o..o + src.len()].iter_mut().zip(src) {
                    *d = expand(s);
                }
            }
        }
    }
}

/// Write a `w`×`h` rectangle of pixels at (`x0`, `y0`) from a row-major
/// buffer; missing tiles are created (prune afterwards).
pub fn write_pixels(tiles: &mut Tiles, x0: i32, y0: i32, w: usize, h: usize, data: &[Px]) {
    if w == 0 || h == 0 {
        return;
    }
    let (x1, y1) = (x0 + w as i32, y0 + h as i32);
    let (k0, k1) = (tile_key(x0, y0), tile_key(x1 - 1, y1 - 1));
    for ky in k0.1..=k1.1 {
        for kx in k0.0..=k1.0 {
            let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
            let (xs, xe) = (x0.max(tx), x1.min(tx + TILE_I32));
            let (ys, ye) = (y0.max(ty), y1.min(ty + TILE_I32));
            let o0 = (ys - y0) as usize * w + (xs - x0) as usize;
            let seg = (xe - xs) as usize;
            // do not allocate a tile just to write transparency into it
            if !tiles.contains_key(&(kx, ky))
                && (ys..ye).all(|y| {
                    let o = o0 + (y - ys) as usize * w;
                    data[o..o + seg].iter().all(|p| *p == TRANSPARENT)
                })
            {
                continue;
            }
            let t = tiles
                .entry((kx, ky))
                .or_insert_with(Tile::transparent)
                .raw_mut();
            for y in ys..ye {
                let row = ((y - ty) * TILE_I32) as usize;
                let o = (y - y0) as usize * w + (xs - x0) as usize;
                for (d, &s) in t[row + (xs - tx) as usize..row + (xe - tx) as usize]
                    .iter_mut()
                    .zip(&data[o..o + seg])
                {
                    *d = tile::quantize(s);
                }
            }
        }
    }
}

/// Pixel at (x, y) of a tile map.
pub fn pixel(tiles: &Tiles, x: i32, y: i32) -> Px {
    tiles.get(&tile_key(x, y)).map_or(TRANSPARENT, |t| {
        t.get(
            x.rem_euclid(TILE_I32) as usize,
            y.rem_euclid(TILE_I32) as usize,
        )
    })
}

/// Bounding box of the layer's tiles (x0, y0, x1, y1).
pub(crate) fn tiles_box(pixels: &Tiles) -> Option<(i32, i32, i32, i32)> {
    pixels
        .keys()
        .fold(None, |b: Option<(i32, i32, i32, i32)>, &(kx, ky)| {
            let (x0, y0) = (kx * TILE_I32, ky * TILE_I32);
            Some(
                b.map_or((x0, y0, x0 + TILE_I32, y0 + TILE_I32), |(a, c, d, e)| {
                    (
                        a.min(x0),
                        c.min(y0),
                        d.max(x0 + TILE_I32),
                        e.max(y0 + TILE_I32),
                    )
                }),
            )
        })
}

/// Coordinates outside these bounds never block a search. Keeping the bounds
/// lets the scanline fill stay sparse even when the source and barrier differ.
pub(crate) struct WandExclusion<'a> {
    pub bounds: (i32, i32, i32, i32),
    pub contains: &'a dyn Fn(i32, i32) -> bool,
}

fn search_bounds(
    pixels: &Tiles,
    exclude: Option<&WandExclusion<'_>>,
    w: i32,
    h: i32,
) -> Option<(i32, i32, i32, i32)> {
    let source = tiles_box(pixels);
    let Some(barrier) = exclude else {
        return source;
    };
    let (mut x0, mut y0, mut x1, mut y1) = barrier.bounds;
    if let Some((a, b, c, d)) = source {
        (x0, y0, x1, y1) = (a.min(x0), b.min(y0), c.max(x1), d.max(y1));
    }
    // A barrier spanning the canvas can split the empty exterior in two.
    // Include one side in the search so the omitted exterior stays connected.
    if y0 <= 0 && y1 >= h && x0 > 0 && x1 < w {
        x0 = 0;
    } else if x0 <= 0 && x1 >= w && y0 > 0 && y1 < h {
        y0 = 0;
    }
    Some((x0, y0, x1, y1))
}

/// Magic wand: the area connected (by 4 neighbours) to (`x`, `y`) where the
/// color differs from the clicked color by at most `tolerance` (0..=255, by
/// the largest difference of the straight 8-bit RGBA channels).
pub fn magic_wand(pixels: &Tiles, width: u32, height: u32, x: i32, y: i32, tolerance: u8) -> Mask {
    wand_scanlines(pixels, (width, height), (x, y), tolerance, false, None)
}

fn wand_scanlines(
    pixels: &Tiles,
    (width, height): (u32, u32),
    (x, y): (i32, i32),
    tolerance: u8,
    antialias: bool,
    exclude: Option<&WandExclusion<'_>>,
) -> Mask {
    let mut out = Mask::new();
    let (w, h) = (width as i32, height as i32);
    if x < 0 || y < 0 || x >= w || y >= h {
        return out;
    }
    let seed = to_rgba8(pixel(pixels, x, y));
    let near =
        |c: [u8; 4]| (0..4).all(|i| (c[i] as i32 - seed[i] as i32).abs() <= tolerance as i32);
    // Dense buffers and the scanline fill cover only the box of the layer's
    // tiles plus one pixel: beyond it everything is empty and connected, so
    // that part is either filled entirely (by whole tiles) or not at all. A
    // huge canvas with a small drawing then needs no canvas-sized buffer.
    let full = |v: f32| v != 0.0;
    let tile_box = search_bounds(pixels, exclude, w, h);
    let (rx0, ry0, rx1, ry1) = match tile_box {
        Some((a, c, d, e)) => (
            (a - 1).max(0),
            (c - 1).max(0),
            (d + 1).min(w),
            (e + 1).min(h),
        ),
        None => (0, 0, 0, 0),
    };
    let inside = |px: i32, py: i32| px >= rx0 && py >= ry0 && px < rx1 && py < ry1;
    // a point of the box that lies outside the tiles (the margin) is part of
    // the empty space outside
    let outer = |px: i32, py: i32| {
        tile_box.is_none_or(|(a, c, d, e)| px < a || py < c || px >= d || py >= e)
    };
    let (wu, hu) = ((rx1 - rx0).max(0) as usize, (ry1 - ry0).max(0) as usize);
    let blocked = |i: usize| {
        exclude.is_some_and(|e| (e.contains)(rx0 + (i % wu) as i32, ry0 + (i / wu) as i32))
    };
    // Classify stored tile rows directly. Identical raw pixels necessarily
    // have identical straight RGBA8, including under partial transparency.
    // Only other colors need expansion and the original rounded comparison.
    let seed_raw = pixels
        .get(&tile_key(x, y))
        .map_or([0; 4], |t| t.raw()[local(x, y)]);
    let empty_near = near(to_rgba8(TRANSPARENT));
    let mut ok = vec![empty_near; wu * hu];
    if wu != 0 && hu != 0 {
        for (&(kx, ky), tile) in pixels {
            let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
            let (left, right) = (rx0.max(tx), rx1.min(tx + TILE_I32));
            if left >= right {
                continue;
            }
            for yy in ry0.max(ty)..ry1.min(ty + TILE_I32) {
                let start = local(left, yy);
                let len = (right - left) as usize;
                let row = &tile.raw()[start..start + len];
                let dst = (yy - ry0) as usize * wu + (left - rx0) as usize;
                let flags = &mut ok[dst..dst + len];
                if row.iter().all(|p| *p == seed_raw) {
                    flags.fill(true);
                } else {
                    for (flag, &p) in flags.iter_mut().zip(row) {
                        *flag = p == seed_raw || near(to_rgba8(expand(p)));
                    }
                }
            }
        }
    }
    if exclude.is_some() {
        for (i, eligible) in ok.iter_mut().enumerate() {
            *eligible = *eligible && !blocked(i);
        }
    }
    // With no barriers or color boundary, every point is connected to
    // the seed and corner AA is exactly one throughout the canvas.
    if (rx0, ry0, rx1, ry1) == (0, 0, w, h) && ok.iter().all(|&v| v) {
        out.fill_rect(0, 0, w, h, 1.0);
        return out;
    }
    let mut fill = vec![0.0f32; wu * hu];
    let mut stack = Vec::new();
    let mut outside_filled = false;
    if inside(x, y) {
        stack.push(((x - rx0) as usize, (y - ry0) as usize));
    } else {
        // seed in the empty space outside: all of it is filled, plus whatever
        // connects to it through the box margin
        outside_filled = true;
    }
    if outside_filled {
        for yy in 0..hu {
            for xx in 0..wu {
                let (gx, gy) = (rx0 + xx as i32, ry0 + yy as i32);
                if outer(gx, gy) && (xx == 0 || yy == 0 || xx + 1 == wu || yy + 1 == hu) {
                    stack.push((xx, yy));
                }
            }
        }
    }
    while let Some((sx, sy)) = stack.pop() {
        let row = sy * wu;
        if full(fill[row + sx]) || !ok[row + sx] {
            continue;
        }
        let (mut l, mut r) = (sx, sx);
        while l > 0 && !full(fill[row + l - 1]) && ok[row + l - 1] {
            l -= 1;
        }
        while r + 1 < wu && !full(fill[row + r + 1]) && ok[row + r + 1] {
            r += 1;
        }
        fill[row + l..=row + r].fill(1.0);
        if !outside_filled
            && empty_near
            && (l..=r).any(|xx| outer(rx0 + xx as i32, ry0 + sy as i32))
        {
            // reached the empty space outside the box: all of it is filled
            outside_filled = true;
        }
        for ny in [sy.wrapping_sub(1), sy + 1] {
            if ny >= hu {
                continue;
            }
            let nrow = ny * wu;
            let mut xx = l;
            while xx <= r {
                if !full(fill[nrow + xx]) && ok[nrow + xx] {
                    stack.push((xx, ny));
                    while xx <= r && ok[nrow + xx] {
                        xx += 1;
                    }
                } else {
                    xx += 1;
                }
            }
        }
    }
    // The outside is filled but inside the box the fill has not reached it
    // yet (the seed was outside): fill from the box edge.
    if outside_filled {
        let mut again = Vec::new();
        for yy in 0..hu {
            for xx in 0..wu {
                if outer(rx0 + xx as i32, ry0 + yy as i32)
                    && ok[yy * wu + xx]
                    && !full(fill[yy * wu + xx])
                {
                    again.push((xx, yy));
                }
            }
        }
        while let Some((sx, sy)) = again.pop() {
            let i = sy * wu + sx;
            if full(fill[i]) || !ok[i] {
                continue;
            }
            fill[i] = 1.0;
            if sx > 0 {
                again.push((sx - 1, sy));
            }
            if sx + 1 < wu {
                again.push((sx + 1, sy));
            }
            if sy > 0 {
                again.push((sx, sy - 1));
            }
            if sy + 1 < hu {
                again.push((sx, sy + 1));
            }
        }
    }
    if antialias {
        let hard = fill;
        fill = (0..hard.len())
            .map(|i| {
                if blocked(i) {
                    0.0
                } else {
                    corner_coverage(i, wu, hu, |p| hard[p] > 0.0)
                }
            })
            .collect();
    }
    out.write_rect(rx0, ry0, wu, hu, &fill);
    if outside_filled {
        fill_outside(&mut out, w, h, (rx0, ry0, rx1, ry1));
    }
    out.prune();
    out
}

/// SAI confirms edge AA. Its coverage kernel is unconfirmed. Sumi smooths
/// corners with quarter coverage while preserving straight pixel-aligned edges.
fn corner_coverage(i: usize, w: usize, h: usize, at: impl Fn(usize) -> bool) -> f32 {
    let (x, y) = (i % w, i / w);
    if at(y * w + x.saturating_sub(1)) != at(y * w + (x + 1).min(w - 1))
        && at(y.saturating_sub(1) * w + x) != at((y + 1).min(h - 1) * w + x)
    {
        if at(i) { 0.75 } else { 0.25 }
    } else if at(i) {
        1.0
    } else {
        0.0
    }
}

/// Fill all of the `w`×`h` canvas outside the box `r` (x0, y0, x1, y1): by
/// whole tiles, and pixel by pixel next to the box and the canvas edge.
fn fill_outside(out: &mut Mask, w: i32, h: i32, r: (i32, i32, i32, i32)) {
    let (rx0, ry0, rx1, ry1) = r;
    let inside = |px: i32, py: i32| px >= rx0 && py >= ry0 && px < rx1 && py < ry1;
    for ky in 0..(h + TILE_I32 - 1) / TILE_I32 {
        for kx in 0..(w + TILE_I32 - 1) / TILE_I32 {
            let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
            let clipped = tx + TILE_I32 > w || ty + TILE_I32 > h;
            let overlaps = tx < rx1 && ty < ry1 && tx + TILE_I32 > rx0 && ty + TILE_I32 > ry0;
            if !overlaps && !clipped {
                out.tiles
                    .insert((kx, ky), vec![1.0; MASK_LEN].into_boxed_slice());
                continue;
            }
            let t = out.tile_mut((kx, ky));
            for yy in ty..(ty + TILE_I32).min(h) {
                for xx in tx..(tx + TILE_I32).min(w) {
                    if !inside(xx, yy) {
                        t[((yy - ty) * TILE_I32 + xx - tx) as usize] = 1.0;
                    }
                }
            }
        }
    }
}

/// Box of the layer's tiles (x0, y0, x1, y1), grown by `pad` and clipped to
/// the canvas.
fn padded_tiles_box(
    pixels: &Tiles,
    exclude: Option<&WandExclusion<'_>>,
    w: i32,
    h: i32,
    pad: i32,
) -> Option<(i32, i32, i32, i32)> {
    let b = search_bounds(pixels, exclude, w, h)?;
    Some((
        (b.0 - pad).max(0),
        (b.1 - pad).max(0),
        (b.2 + pad).min(w),
        (b.3 + pad).min(h),
    ))
}

/// How the bucket and magic wand find pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillMode {
    /// Connected pixels with similar straight RGBA channels.
    #[default]
    Connected,
    /// Connected pixels whose alpha is at most tolerance. An opaque seed
    /// falls back to Connected for that click.
    Enclosed,
    /// All similar pixels, including disconnected regions; ignores gap.
    AllSimilar,
}

/// Tolerance of the wand and the fill, gap closing (px) and the margin under
/// the line (px).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WandOptions {
    #[serde(default)]
    pub mode: FillMode,
    /// 0..=255: largest straight 8-bit channel difference, or the maximum
    /// alpha in Enclosed mode (0 accepts only exactly transparent pixels).
    pub tolerance: u8,
    /// Gaps in outlines up to `2·gap` px are treated as closed.
    pub gap: u32,
    /// Grow the result by this many px (under the line, so no fringe stays).
    pub expand: u32,
    /// "Reduce Small Omissions" (SAI 2, 2026-08-31): next to the tips of
    /// tapering lines the fill leaves no light specks: it goes up to 2 px into
    /// semi-transparent pixels (opacity up to 80 %) next to the filled area.
    /// In transparency-based modes this fills pixels at the tip and tail
    /// of a stroke while leaving a solid line intact.
    pub omissions: bool,
    #[serde(default)]
    pub antialias: bool,
}

/// Canvases up to this many pixels are computed whole by
/// [`magic_wand_closing`]; larger ones only in the box of the layer's tiles.
/// (sumi canvases are at most 16384², below this limit.)
pub const DENSE_LIMIT: u64 = 1 << 29;

/// Fill with gap closing: like the magic wand, but gaps in the outline up to
/// `2·gap` px do not let the fill leak (the outline is thickened by `gap`,
/// the area is found inside, then returns to the line's edge by the same
/// `gap` px), and `expand` px is a margin under the line so no fringe stays at
/// the edge. `gap = 0`, `expand = 0` and no `omissions` is the plain wand.
///
/// Unlike [`magic_wand`] (4-connected scanline fill), the growth steps here
/// use 8 neighbours.
pub fn magic_wand_closing(
    pixels: &Tiles,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    o: WandOptions,
) -> Mask {
    magic_wand_search(pixels, (width, height), (x, y), o, None, DENSE_LIMIT)
}

// The first breadth-first step only needs the boundary. Look for its
// destinations before setting any of them, otherwise one pass could leak
// through a gap wider than requested. Later rounds visit just the new front.
fn grow_wand(set: &mut [bool], w: usize, steps: u32, pass: impl Fn(usize) -> bool) {
    if steps == 0 {
        return;
    }
    let h = set.len() / w;
    let mut front = Vec::new();
    for y in 0..h {
        let row = &set[y * w..][..w];
        let above = &set[y.saturating_sub(1) * w..][..w];
        let below = &set[(y + 1).min(h - 1) * w..][..w];
        for x in 0..w {
            if row[x] {
                continue;
            }
            let l = x.saturating_sub(1);
            let r = (x + 1).min(w - 1);
            if (row[l]
                || row[r]
                || above[l]
                || above[x]
                || above[r]
                || below[l]
                || below[x]
                || below[r])
                && pass(y * w + x)
            {
                front.push(y * w + x);
            }
        }
    }
    for &i in &front {
        set[i] = true;
    }
    for _ in 1..steps {
        if front.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for i in front {
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if !set[j] && pass(j) {
                        set[j] = true;
                        next.push(j);
                    }
                }
            }
        }
        front = next;
    }
}

// Four-connected flood: every pixel on the same open run is reachable.
// A single point per overlapping run above and below suffices. A run may
// be queued more than once, but is only ever expanded once.
fn wand_component(w: usize, seed: usize, open: &[bool]) -> Vec<bool> {
    let mut region = vec![false; open.len()];
    let mut stack = vec![seed];
    while let Some(i) = stack.pop() {
        if region[i] || !open[i] {
            continue;
        }
        let row = i - i % w;
        let mut left = i;
        let mut end = i + 1;
        while left > row && open[left - 1] {
            left -= 1;
        }
        while end < row + w && open[end] {
            end += 1;
        }
        region[left..end].fill(true);
        for start in [left.wrapping_sub(w), left + w] {
            if start >= open.len() {
                continue;
            }
            let mut in_run = false;
            for j in start..start + (end - left) {
                let fresh = open[j] && !region[j];
                if fresh && !in_run {
                    stack.push(j);
                }
                in_run = fresh;
            }
        }
    }
    region
}

pub(crate) fn magic_wand_search(
    pixels: &Tiles,
    (width, height): (u32, u32),
    (x, y): (i32, i32),
    o: WandOptions,
    exclude: Option<&WandExclusion<'_>>,
    dense_limit: u64,
) -> Mask {
    let WandOptions {
        mode,
        tolerance,
        gap,
        expand,
        omissions,
        antialias,
    } = o;
    // Compare alpha on the stored grid so tolerance zero does not mistake
    // very faint, nonzero paint for transparency after 8-bit rounding.
    let alpha_threshold = quantize(f32::from(tolerance) / 255.0);
    let enclosed = mode == FillMode::Enclosed && pixel(pixels, x, y)[3] <= alpha_threshold;
    let all = mode == FillMode::AllSimilar;
    let gap = if all { 0 } else { gap };
    if !enclosed && !all && gap == 0 && expand == 0 && !omissions {
        return wand_scanlines(
            pixels,
            (width, height),
            (x, y),
            tolerance,
            antialias,
            exclude,
        );
    }
    let (cw, ch) = (width as i32, height as i32);
    if x < 0 || y < 0 || x >= cw || y >= ch {
        return Mask::new();
    }
    // A canvas up to `dense_limit` pixels is computed whole. A larger one only
    // in the box of the layer's tiles with a margin larger than all the growth
    // steps: beyond it everything is empty, connected and untouched by the
    // thickened outline, so the fill is there either everywhere or nowhere.
    let huge = !all && u64::from(width) * u64::from(height) > dense_limit;
    let margin = (gap + expand) as i32 + 4;
    let (ox, oy, w, h) = if huge {
        let Some((a, b, c, d)) = padded_tiles_box(pixels, exclude, cw, ch, margin) else {
            return magic_wand(pixels, width, height, x, y, tolerance);
        };
        if u64::from((c - a) as u32) * u64::from((d - b) as u32) > dense_limit {
            return Mask::new();
        }
        (a, b, c - a, d - b)
    } else {
        (0, 0, cw, ch)
    };
    let has_outside = huge && (ox > 0 || oy > 0 || ox + w < cw || oy + h < ch);
    let seed = to_rgba8(pixel(pixels, x, y));
    // seed in the empty space beyond the box: start from a margin point at the
    // box edge (it belongs to the same empty space)
    let (x, y) = if x >= ox && y >= oy && x < ox + w && y < oy + h {
        (x - ox, y - oy)
    } else if !has_outside {
        return Mask::new();
    } else if ox > 0 {
        (0, (y - oy).clamp(0, h - 1))
    } else if oy > 0 {
        ((x - ox).clamp(0, w - 1), 0)
    } else if ox + w < cw {
        (w - 1, (y - oy).clamp(0, h - 1))
    } else {
        ((x - ox).clamp(0, w - 1), h - 1)
    };
    let idx = |x: i32, y: i32| (y * w + x) as usize;
    // As SAI 2's tooltips say, these pixels are left out of the search itself.
    let excluded =
        |i: usize| exclude.is_some_and(|e| (e.contains)(ox + i as i32 % w, oy + i as i32 / w));
    if excluded(idx(x, y)) {
        return Mask::new();
    }
    let (colors, fillable): (Vec<[u8; 4]>, Vec<bool>) =
        read_pixels(pixels, ox, oy, w as usize, h as usize)
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let c = to_rgba8(p);
                let fillable = if enclosed {
                    p[3] <= alpha_threshold
                } else {
                    (0..4).all(|i| (c[i] as i32 - seed[i] as i32).abs() <= tolerance as i32)
                };
                (c, fillable && !excluded(i))
            })
            .unzip();
    let w_px = w as usize;
    // AllSimilar ignores closing and connectivity. Otherwise the thick
    // outline includes all non-fillable points. A click inside that
    // outline falls back to the original, unthickened search.
    let mut region = if all {
        fillable
    } else if gap == 0 {
        wand_component(w_px, idx(x, y), &fillable)
    } else {
        let mut thick: Vec<bool> = fillable.iter().map(|f| !f).collect();
        grow_wand(&mut thick, w_px, gap, |_| true);
        if thick[idx(x, y)] {
            wand_component(w_px, idx(x, y), &fillable)
        } else {
            for v in &mut thick {
                *v = !*v;
            }
            let mut region = wand_component(w_px, idx(x, y), &thick);
            // Return to the line through fillable points only.
            grow_wand(&mut region, w_px, gap, |i| fillable[i]);
            region
        }
    };
    // Grow into light paint at tips before adding the under-line margin.
    if omissions {
        grow_wand(&mut region, w_px, 2, |i| {
            colors[i][3] <= 204 && !excluded(i)
        });
    }
    grow_wand(&mut region, w_px, expand, |i| !excluded(i));
    let mut out = Mask::new();
    let buf = region
        .iter()
        .enumerate()
        .map(|(i, &inside)| {
            if antialias && !excluded(i) {
                corner_coverage(i, w as usize, h as usize, |p| region[p])
            } else if inside {
                1.0
            } else {
                0.0
            }
        })
        .collect::<Vec<_>>();
    out.write_rect(ox, oy, w as usize, h as usize, &buf);
    // the fill reached the box edge beyond which lies the canvas's empty
    // space: all of that is filled too
    if has_outside {
        let edge = |xx: i32, yy: i32| {
            region[idx(xx, yy)]
                && ((xx == 0 && ox > 0)
                    || (yy == 0 && oy > 0)
                    || (xx == w - 1 && ox + w < cw)
                    || (yy == h - 1 && oy + h < ch))
        };
        if (0..w).any(|xx| edge(xx, 0) || edge(xx, h - 1))
            || (0..h).any(|yy| edge(0, yy) || edge(w - 1, yy))
        {
            fill_outside(&mut out, cw, ch, (ox, oy, ox + w, oy + h));
        }
    }
    out.prune();
    out
}

/// What counts as "fillable" for the lasso fill with enclosed areas (as in
/// SAI 2026).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FillRegion {
    /// Transparent (opacity at most the tolerance).
    #[default]
    Transparent,
    /// Transparent with tolerance: semi-transparent pixels are filled
    /// partially (the more transparent, the more).
    TransparentFuzzy,
    /// A color similar to the color at the start of the lasso stroke (within
    /// the tolerance).
    Similar,
    /// Opaque (opacity above the tolerance).
    Opaque,
}

/// Lasso fill settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LassoFill {
    /// Fill only the enclosed areas inside the lasso (not touching its edge).
    pub enclosed: bool,
    pub region: FillRegion,
    /// Tolerance 0..=255.
    pub range: u8,
    /// Gaps in lines up to `2·gap` px are treated as closed.
    pub gap: u32,
    /// Grow the fill by this many px (within the lasso).
    pub dilate: u32,
    /// Do not fill what is already painted (only fillable points).
    pub ignore_painted: bool,
}

/// Lasso fill: the fill amount of each pixel (0..=1). `lasso` is the lasso
/// mask (with an antialiased edge), `src` what to find areas in (the layer or
/// the merged image), `seed` the point where the lasso stroke started (for
/// "similar color").
///
/// Without enclosed areas this is just the lasso. With them: from the lasso's
/// edge the "outer" part is filled through the lines thickened by `gap`, and
/// returns to the lines' edge by the same `gap`; everything else inside the
/// lasso is filled — the enclosed areas together with their lines (as in
/// SAI: a ring is filled up to its outer edge, a gap is closed by an almost
/// straight segment between the line's ends).
pub fn lasso_fill(
    lasso: &Mask,
    src: &Tiles,
    width: u32,
    height: u32,
    seed: (i32, i32),
    o: LassoFill,
) -> Mask {
    if !o.enclosed {
        return lasso.clone();
    }
    let Some((x0, y0, x1, y1)) = lasso.bounds() else {
        return Mask::new();
    };
    // box with a 1 px border: everything beyond the lasso and beyond the
    // canvas edge is "outside"
    let (x0, y0, x1, y1) = (
        x0.max(0),
        y0.max(0),
        x1.min(width as i32),
        y1.min(height as i32),
    );
    if x1 <= x0 || y1 <= y0 {
        return Mask::new();
    }
    let (bx0, by0, bx1, by1) = (x0 - 1, y0 - 1, x1 + 1, y1 + 1);
    let (w, h) = ((bx1 - bx0) as usize, (by1 - by0) as usize);
    let n = w * h;
    let at = |i: usize| (bx0 + (i % w) as i32, by0 + (i / w) as i32);
    let lasso_v = lasso.read_rect(bx0, by0, w, h);
    let inside: Vec<bool> = (0..n)
        .map(|i| {
            let (x, y) = at(i);
            x >= 0 && y >= 0 && x < width as i32 && y < height as i32 && lasso_v[i] > 0.5
        })
        .collect();
    let seed_c = to_rgba8(pixel(src, seed.0, seed.1));
    let colors: Vec<[u8; 4]> = read_pixels(src, bx0, by0, w, h)
        .into_iter()
        .map(to_rgba8)
        .collect();
    let r = o.range as i32;
    // how "fillable" a point is: 0..=1
    let weight: Vec<f32> = colors
        .iter()
        .map(|c| match o.region {
            FillRegion::Transparent => (c[3] as i32 <= r) as u8 as f32,
            FillRegion::TransparentFuzzy => {
                if c[3] as i32 <= r {
                    1.0
                } else {
                    1.0 - (c[3] as i32 - r) as f32 / (255 - r).max(1) as f32
                }
            }
            FillRegion::Similar => {
                (0..4).all(|k| (c[k] as i32 - seed_c[k] as i32).abs() <= r) as u8 as f32
            }
            FillRegion::Opaque => (c[3] as i32 > r) as u8 as f32,
        })
        .collect();
    let fillable: Vec<bool> = weight.iter().map(|&v| v > 0.0).collect();
    const N8: [(i32, i32); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (1, -1),
        (-1, 1),
        (-1, -1),
    ];
    const N4: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let nb = |i: usize, dx: i32, dy: i32| -> Option<usize> {
        let (x, y) = ((i % w) as i32 + dx, (i / w) as i32 + dy);
        (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h)
            .then(|| y as usize * w + x as usize)
    };
    // growth by `steps` steps over 8 neighbours through points where `pass`
    let grow = |set: &mut Vec<bool>, steps: u32, pass: &dyn Fn(usize) -> bool| {
        let mut front: Vec<usize> = (0..n).filter(|&i| set[i]).collect();
        for _ in 0..steps {
            let mut next = Vec::new();
            for i in front {
                for (dx, dy) in N8 {
                    if let Some(j) = nb(i, dx, dy)
                        && !set[j]
                        && pass(j)
                    {
                        set[j] = true;
                        next.push(j);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            front = next;
        }
    };
    // 1. lines inside the lasso, thickened by gap
    let mut thick: Vec<bool> = (0..n).map(|i| inside[i] && !fillable[i]).collect();
    grow(&mut thick, o.gap, &|j| inside[j]);
    // 2. the outer part: everything beyond the lasso, and from there through
    //    fillable points outside the thickening
    let open = |i: usize| inside[i] && fillable[i] && !thick[i];
    let mut outer: Vec<bool> = inside.iter().map(|v| !v).collect();
    let mut stack: Vec<usize> = (0..n)
        .filter(|&i| {
            open(i)
                && N4
                    .iter()
                    .any(|&(dx, dy)| nb(i, dx, dy).is_some_and(|j| outer[j]))
        })
        .collect();
    while let Some(i) = stack.pop() {
        if outer[i] {
            continue;
        }
        outer[i] = true;
        for (dx, dy) in N4 {
            if let Some(j) = nb(i, dx, dy)
                && !outer[j]
                && open(j)
            {
                stack.push(j);
            }
        }
    }
    // 3. back to the lines' edge
    grow(&mut outer, o.gap, &|j| inside[j] && fillable[j]);
    // 4. the fill is the rest inside the lasso, but only the pieces that have
    //    fillable points (a line alone with no enclosed space is not filled —
    //    as in SAI at tolerance 0)
    let cand: Vec<bool> = (0..n).map(|i| inside[i] && !outer[i]).collect();
    let mut keep = vec![false; n];
    let mut seen = vec![false; n];
    for s0 in 0..n {
        if !cand[s0] || seen[s0] {
            continue;
        }
        let (mut part, mut any, mut st) = (Vec::new(), false, vec![s0]);
        seen[s0] = true;
        while let Some(i) = st.pop() {
            part.push(i);
            any |= fillable[i];
            for (dx, dy) in N8 {
                if let Some(j) = nb(i, dx, dy)
                    && cand[j]
                    && !seen[j]
                {
                    seen[j] = true;
                    st.push(j);
                }
            }
        }
        if any {
            for i in part {
                keep[i] = true;
            }
        }
    }
    let mut fill: Vec<bool> = (0..n)
        .map(|i| keep[i] && (!o.ignore_painted || fillable[i]))
        .collect();
    grow(&mut fill, o.dilate, &|j| inside[j]);
    let fuzzy_weight = o.region == FillRegion::TransparentFuzzy && o.ignore_painted;
    let buf: Vec<f32> = (0..n)
        .map(|i| {
            if !fill[i] {
                return 0.0;
            }
            let k = if fuzzy_weight { weight[i] } else { 1.0 };
            ((lasso_v[i] * k * ONE).round() / ONE).min(1.0)
        })
        .collect();
    let mut out = Mask::new();
    out.write_rect(bx0, by0, w, h, &buf);
    out.prune();
    out
}

/// Selection by pixel opacity: the selected amount is the alpha.
pub fn from_opacity(src: &Tiles) -> Mask {
    let mut out = Mask::new();
    for (k, t) in src {
        if t.is_empty() {
            continue;
        }
        let dst = out.tile_mut(*k);
        for (d, p) in dst.iter_mut().zip(t.raw()) {
            *d = expand(*p)[3];
        }
    }
    out
}

/// Bounds of the layer's non-transparent pixels (x0, y0, x1, y1), exclusive
/// ends.
pub fn content_bounds(src: &Tiles) -> Option<(i32, i32, i32, i32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (&(tx, ty), t) in src {
        for (row, line) in t.raw().as_chunks::<TILE>().0.iter().enumerate() {
            let Some(first) = line.iter().position(|p| p[3] > 0) else {
                continue;
            };
            let last = line.iter().rposition(|p| p[3] > 0).unwrap_or(first);
            let y = ty * TILE_I32 + row as i32;
            x0 = x0.min(tx * TILE_I32 + first as i32);
            x1 = x1.max(tx * TILE_I32 + last as i32 + 1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
    }
    (x0 < x1).then_some((x0, y0, x1, y1))
}

/// Limit a coverage `m` (0..=1) by the selected amount `sel` (0..=1).
#[inline]
pub fn limit(m: f32, sel: f32) -> f32 {
    m * sel
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod perf_tests;
