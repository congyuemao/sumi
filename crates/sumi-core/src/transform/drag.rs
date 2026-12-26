//! The live transform preview follows SAI 2 (build 2024-08-14) while a handle is dragged.
//!
//! - the result is computed at the resolution the view shows, one level of a
//!   halving pyramid of the source (level n = 1/2^n), and each sample fills a
//!   2^n × 2^n block of the result;
//! - only the part of the result inside the canvas is computed;
//! - the drag kernel is nearest or bilinear on that level, without widening
//!   the kernel when shrinking (SAI's drag kernels only look up a precomputed
//!   source point);
//! - the source pyramid is built once and reused for every frame of the drag.
//!
//! The stationary preview and final edit use the exact result from
//! [`super::warp_pixels`] or [`crate::gridwarp::warp_pixels`]. The drag
//! preview builds a pyramid lazily using 2×2 box averages of premultiplied
//! pixels. Tiles stay at full resolution, so each level-n sample fills
//! its whole block.

use std::collections::HashSet;

use super::{Bounds, Warp, kept, over, read_warp_pixels};
use crate::gridwarp::{self, GridInverse, GridWarp};
use crate::resample::Mode;
use crate::selection::{Mask, Tiles, content_bounds};
use crate::tile::{self, Px, TILE, TILE_I32, Tile, TileKey, expand, quantize, tile_key};

/// The highest pyramid level (1/32; SAI keeps levels 0–5 for this).
pub const MAX_LEVEL: u32 = 5;

/// What the drag previews.
#[derive(Clone, Copy)]
pub enum DragTarget<'a> {
    Warp(Warp),
    Grid(&'a GridWarp),
}

/// The pyramid level for a view zoom: the coarsest level that still has at
/// least one source pixel per screen pixel (sumi's rule; SAI's view stores
/// its level, how it picks it was not traced).
pub fn level_for_zoom(zoom: f32) -> u32 {
    if zoom.is_nan() || zoom <= 0.0 || zoom >= 1.0 {
        return 0;
    }
    ((1.0 / f64::from(zoom)).log2().floor() as u32).min(MAX_LEVEL)
}

/// One pyramid level: premultiplied pixels of the source rectangle, origin
/// and size in level pixels.
struct Level {
    ox: i32,
    oy: i32,
    w: usize,
    h: usize,
    px: Vec<Px>,
}

impl Level {
    #[inline]
    fn get(&self, x: i32, y: i32) -> Px {
        self.local(x - self.ox, y - self.oy)
    }

    /// The pixel at (`i`, `j`) from the level's origin.
    #[inline]
    fn local(&self, i: i32, j: i32) -> Px {
        if i < 0 || j < 0 || i as usize >= self.w || j as usize >= self.h {
            tile::TRANSPARENT
        } else {
            self.px[j as usize * self.w + i as usize]
        }
    }

    /// Half resolution: each pixel the mean of a 2×2 block.
    fn halve(&self) -> Level {
        let ox = self.ox.div_euclid(2);
        let oy = self.oy.div_euclid(2);
        let w = ((self.ox + self.w as i32 + 1).div_euclid(2) - ox).max(0) as usize;
        let h = ((self.oy + self.h as i32 + 1).div_euclid(2) - oy).max(0) as usize;
        let mut px = vec![tile::TRANSPARENT; w * h];
        super::for_row_bands(&mut px, w.max(1), |row, band| {
            for (n, p) in band.iter_mut().enumerate() {
                let (i, j) = ((n % w) as i32, (row + n / w) as i32);
                let (x, y) = (2 * (ox + i), 2 * (oy + j));
                let mut acc = [0.0f32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let q = self.get(x + dx, y + dy);
                    for c in 0..4 {
                        acc[c] += q[c];
                    }
                }
                *p = acc.map(|c| c * 0.25);
            }
        });
        Level { ox, oy, w, h, px }
    }

    /// The pixel at (`u`, `v`) in level pixels (centers at +0.5), clamped
    /// to premultiplied RGBA; transparent when nothing is there.
    #[inline]
    fn sample(&self, u: f64, v: f64, bilinear: bool) -> Px {
        // from the level's origin before rounding, in the exact warp's
        // order (`warp_core` subtracts the source origin, then floors)
        let (u, v) = (u - f64::from(self.ox), v - f64::from(self.oy));
        let p = if bilinear {
            let (fx, fy) = (u - 0.5, v - 0.5);
            let (ix, iy) = (fx.floor(), fy.floor());
            let (tx, ty) = ((fx - ix) as f32, (fy - iy) as f32);
            let (ix, iy) = (ix as i32, iy as i32);
            let (a, b) = (self.local(ix, iy), self.local(ix + 1, iy));
            let (c, d) = (self.local(ix, iy + 1), self.local(ix + 1, iy + 1));
            let mut p = [0.0f32; 4];
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * tx;
                let bottom = c[k] + (d[k] - c[k]) * tx;
                p[k] = top + (bottom - top) * ty;
            }
            p
        } else {
            self.local(u.floor() as i32, v.floor() as i32)
        };
        if p[3].is_nan() || p[3] <= 0.0 {
            return tile::TRANSPARENT;
        }
        if !bilinear {
            // as the exact warp: a stored pixel, clamped channel by channel
            return p.map(|c| c.clamp(0.0, 1.0));
        }
        // as `resample::sample_one`: alpha to 0..1, color to 0..alpha
        let a = p[3].min(1.0);
        [
            p[0].clamp(0.0, a),
            p[1].clamp(0.0, a),
            p[2].clamp(0.0, a),
            a,
        ]
    }
}

/// The source of one layer's (or mask's) drag preview, kept for the whole
/// drag: the moving part as a lazily built pyramid and what stays behind.
pub struct DragSource {
    /// Source rectangle (canvas pixels).
    bounds: Bounds,
    /// Pyramid levels built so far (index = level).
    levels: Vec<Option<Level>>,
    /// The moving part at full resolution until level 0 exists (source
    /// tiles and per-pixel amounts are read from these).
    src: Tiles,
    sel: Mask,
    /// What stays in place (empty without a selection).
    base: Tiles,
    /// Tiles that differ from the source before anything is laid on top.
    base_touched: Vec<TileKey>,
}

/// One frame of a drag preview: replacement tiles (fully transparent ones
/// left out) and every tile that may differ from the layer.
pub struct DragFrame {
    pub tiles: Tiles,
    pub touched: Vec<TileKey>,
}

/// Refuse a preview the commit would refuse: a source or result area over
/// the transform limit (the same check as `TransformLayer` and friends), so
/// a sparse layer with far-apart pixels cannot ask for a huge buffer.
pub fn check_area(bounds: Bounds, target: DragTarget<'_>) -> crate::error::Result<()> {
    use crate::command::ops;
    match target {
        DragTarget::Warp(w) => {
            ops::check_area(bounds, &ops::corners_of(bounds, |x, y| w.apply(x, y)))
        }
        DragTarget::Grid(g) => ops::check_area(bounds, &ops::grid_samples(g, bounds)),
    }
}

/// The source rectangle the exact warp reads for `target` (see
/// [`super::warp_pixels`] and [`crate::gridwarp::warp_pixels`]); `None` when
/// nothing moves.
pub fn source_bounds(src: &Tiles, sel: &Mask, target: DragTarget<'_>) -> Option<Bounds> {
    let moving = if sel.tiles.is_empty() {
        content_bounds(src)
    } else {
        sel.bounds()
    }?;
    Some(match target {
        DragTarget::Warp(_) => moving,
        DragTarget::Grid(g) => gridwarp::source_rect(g),
    })
}

impl DragSource {
    /// `bounds` from [`source_bounds`].
    pub fn new(src: &Tiles, sel: &Mask, bounds: Bounds) -> DragSource {
        // paint outside a grid stays, as in `gridwarp::warp_pixels`
        let part = (sel.tiles.is_empty())
            .then(|| gridwarp::part_inside(content_bounds(src)?, bounds))
            .flatten();
        let whole = sel.tiles.is_empty() && part.is_none();
        let sel = part.as_ref().unwrap_or(sel);
        let base = if whole { Tiles::new() } else { kept(src, sel) };
        let mut base_touched: Vec<TileKey> = src
            .keys()
            .filter(|k| whole || base.get(k) != src.get(k))
            .copied()
            .collect();
        base_touched.sort_unstable();
        DragSource {
            bounds,
            levels: Vec::new(),
            src: src.clone(),
            sel: sel.clone(),
            base,
            base_touched,
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    fn ensure_level(&mut self, n: u32) {
        let n = n.min(MAX_LEVEL) as usize;
        if self.levels.len() <= n {
            self.levels.resize_with(n + 1, || None);
        }
        if self.levels[0].is_none() {
            let (x0, y0, x1, y1) = self.bounds;
            let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
            let amounts = (!self.sel.tiles.is_empty()).then(|| self.sel.read_rect(x0, y0, w, h));
            let px = read_warp_pixels(&self.src, self.bounds, amounts.as_deref());
            self.levels[0] = Some(Level {
                ox: x0,
                oy: y0,
                w,
                h,
                px,
            });
        }
        for i in 1..=n {
            if self.levels[i].is_none() {
                let half = self.levels[i - 1].as_ref().map(Level::halve);
                self.levels[i] = half;
            }
        }
    }

    /// The preview for `target` at pyramid `level` (see [`level_for_zoom`]),
    /// limited to the canvas (`canvas`: width, height). `mode` is the drag
    /// kernel: [`Mode::Nearest`], anything else is bilinear.
    pub fn render(
        &mut self,
        target: DragTarget<'_>,
        level: u32,
        mode: Mode,
        canvas: (u32, u32),
    ) -> DragFrame {
        let level = level.min(MAX_LEVEL);
        let s = 1i32 << level;
        let clip = (0, 0, canvas.0 as i32, canvas.1 as i32);
        let (cw, ch) = (clip.2, clip.3);
        let bilinear = mode != Mode::Nearest;
        self.ensure_level(level);
        let this = &*self;
        let bounds = this.bounds;
        let src = this.levels[level as usize]
            .as_ref()
            .expect("level built above");
        // the inverse mapping (result point → source point, canvas pixels)
        // and the result area, whole blocks inside the canvas
        enum Back {
            Warp(Box<super::BackMap<'static>>),
            Grid(GridInverse),
        }
        let (back, dest) = match target {
            DragTarget::Warp(w) => {
                let Some(inv) = w.inverse() else {
                    return DragFrame::unchanged();
                };
                let (x0, y0, x1, y1) = bounds;
                let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                    .map(|(x, y)| w.apply(f64::from(x), f64::from(y)));
                let fx0 = corners.iter().map(|c| c.0).fold(f64::MAX, f64::min);
                let fy0 = corners.iter().map(|c| c.1).fold(f64::MAX, f64::min);
                let fx1 = corners.iter().map(|c| c.0).fold(f64::MIN, f64::max);
                let fy1 = corners.iter().map(|c| c.1).fold(f64::MIN, f64::max);
                let dest = (
                    (fx0.floor() as i32 - 1).max(clip.0).div_euclid(s) * s,
                    (fy0.floor() as i32 - 1).max(clip.1).div_euclid(s) * s,
                    ((fx1.ceil() as i32 + 1).min(clip.2) + s - 1).div_euclid(s) * s,
                    ((fy1.ceil() as i32 + 1).min(clip.3) + s - 1).div_euclid(s) * s,
                );
                (Back::Warp(Box::new(inv)), dest)
            }
            DragTarget::Grid(g) => {
                let Some(inv) = GridInverse::new(g, s as u32, Some(clip)) else {
                    return DragFrame::unchanged();
                };
                let dest = inv.dest;
                (Back::Grid(inv), dest)
            }
        };
        let (dx0, dy0, dx1, dy1) = dest;
        let mut keys: Vec<TileKey> = Vec::new();
        if dx0 < dx1 && dy0 < dy1 {
            let (a, b) = (tile_key(dx0, dy0), tile_key(dx1 - 1, dy1 - 1));
            for ty in a.1..=b.1 {
                for tx in a.0..=b.0 {
                    keys.push((tx, ty));
                }
            }
        }
        let sf = f64::from(s);
        // source points of one block center, one per overlay layer
        let points = |cx: f64, cy: f64, out: &mut [Option<(f64, f64)>; 2]| match &back {
            Back::Warp(f) => {
                out[0] = f(cx, cy);
                out[1] = None;
            }
            Back::Grid(g) => {
                out[0] = g.first(cx, cy);
                out[1] = if g.blends() { g.second(cx, cy) } else { None };
            }
        };
        let base = &this.base;
        let render_tile = |key: TileKey| -> Option<Tile> {
            let (tx0, ty0) = (key.0 * TILE_I32, key.1 * TILE_I32);
            let (x0, y0) = (tx0.max(dx0), ty0.max(dy0));
            let (x1, y1) = ((tx0 + TILE_I32).min(dx1), (ty0 + TILE_I32).min(dy1));
            let mut tile = base.get(&key).cloned();
            let mut pts = [None; 2];
            // blocks never straddle tiles: TILE and dest are multiples of s
            let mut by = y0;
            while by < y1 {
                let mut bx = x0;
                while bx < x1 {
                    points(f64::from(bx) + sf * 0.5, f64::from(by) + sf * 0.5, &mut pts);
                    let mut layers = [tile::TRANSPARENT; 2];
                    let mut n = 0;
                    for (sx, sy) in pts.iter().flatten() {
                        let p = src.sample(sx / sf, sy / sf, bilinear);
                        if p[3] > 0.0 {
                            layers[n] = p;
                            n += 1;
                        }
                    }
                    if n > 0 {
                        let t = tile.get_or_insert_with(Tile::transparent);
                        let raw = t.raw_mut();
                        let flat = (!base.contains_key(&key)).then(|| {
                            let mut v = tile::TRANSPARENT;
                            for p in &layers[..n] {
                                v = over(*p, v);
                            }
                            quantize(v)
                        });
                        // a block can stick out of the canvas: write only inside
                        for y in by..(by + s).min(ch) {
                            let row = (y - ty0) as usize * TILE;
                            for x in bx..(bx + s).min(cw) {
                                let i = row + (x - tx0) as usize;
                                raw[i] = match flat {
                                    Some(v) => v,
                                    None => {
                                        let mut v = expand(raw[i]);
                                        for p in &layers[..n] {
                                            v = over(*p, v);
                                        }
                                        quantize(v)
                                    }
                                };
                            }
                        }
                    }
                    bx += s;
                }
                by += s;
            }
            tile.filter(|t| !t.is_empty())
        };
        let mut tiles = Tiles::new();
        let config = crate::parallelism::snapshot();
        let workers = config.workers().min(keys.len()).max(1);
        if workers == 1 {
            for &k in &keys {
                if let Some(t) = render_tile(k) {
                    tiles.insert(k, t);
                }
            }
        } else {
            let chunk = keys.len().div_ceil(workers);
            config.scope(|scope| {
                let handles: Vec<_> = keys
                    .chunks(chunk)
                    .map(|part| {
                        let render_tile = &render_tile;
                        scope.spawn(move || {
                            part.iter()
                                .filter_map(|&k| render_tile(k).map(|t| (k, t)))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                for h in handles {
                    tiles.extend(h.join().expect("drag preview worker panicked"));
                }
            });
        }
        // what stays behind where nothing was laid on top
        for k in &this.base_touched {
            if !tiles.contains_key(k)
                && let Some(t) = base.get(k)
            {
                tiles.insert(*k, t.clone());
            }
        }
        let mut touched: HashSet<TileKey> = this.base_touched.iter().copied().collect();
        touched.extend(keys);
        let mut touched: Vec<TileKey> = touched.into_iter().collect();
        touched.sort_unstable();
        DragFrame { tiles, touched }
    }
}

impl DragFrame {
    /// The layer as it is (a singular mapping moves nothing).
    fn unchanged() -> DragFrame {
        DragFrame {
            tiles: Tiles::new(),
            touched: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
