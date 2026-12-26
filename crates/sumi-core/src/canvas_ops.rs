//! Whole-canvas and whole-layer operations: flip, rotate by 90°, canvas size
//! (with an anchor) and resolution (resampling), plus the matrices for
//! flipping and rotating one layer (or its selected part) in place.
//!
//! Ported from GrazySAI (`crates/paint-core/src/canvas_ops.rs`, and the
//! mappings of `flip_canvas`, `rotate_canvas`, `reframe_canvas`,
//! `flip_layer` and `rotate_layer` in `crates/paint-core/src/document.rs`;
//! commit 0dece6ff075471c662c1aaf62d67ff750df37fc9).
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! These functions work on one tile map (a layer's tiles or a [`Mask`]) and
//! return a new one; applying them to every layer, and clearing the
//! selection after a canvas-level change (as GrazySAI does), is the caller's
//! job.

use crate::resample::{Mode, resize_tiles};
use crate::selection::{Mask, Tiles, quantize};
use crate::tile::{TILE, TILE_I32, Tile, TileKey, expand, tile_key};

/// Move pixels by the rule `f(x, y) -> (x', y')` (whole pixels). Fully
/// transparent pixels are skipped; pixels mapped onto the same place
/// overwrite each other.
pub fn remap(src: &Tiles, f: impl Fn(i32, i32) -> (i32, i32)) -> Tiles {
    let mut out = Tiles::new();
    for (&(kx, ky), t) in src {
        let mut cur: Option<(TileKey, &mut Tile)> = None;
        for (i, &p) in t.raw().iter().enumerate() {
            if p == [0; 4] {
                continue;
            }
            let (x, y) = f(
                kx * TILE_I32 + (i % TILE) as i32,
                ky * TILE_I32 + (i / TILE) as i32,
            );
            let key = tile_key(x, y);
            if cur.as_ref().map(|c| c.0) != Some(key) {
                cur = Some((key, out.entry(key).or_insert_with(Tile::transparent)));
            }
            let Some((_, tile)) = cur.as_mut() else {
                continue;
            };
            tile.raw_mut()
                [y.rem_euclid(TILE_I32) as usize * TILE + x.rem_euclid(TILE_I32) as usize] = p;
        }
    }
    out
}

/// [`remap`] for a mask (zero values are skipped).
pub fn remap_mask(src: &Mask, f: impl Fn(i32, i32) -> (i32, i32)) -> Mask {
    let mut out = Mask::new();
    for (&(kx, ky), t) in &src.tiles {
        for (i, &v) in t.iter().enumerate() {
            if v == 0.0 {
                continue;
            }
            let (x, y) = f(
                kx * TILE_I32 + (i % TILE) as i32,
                ky * TILE_I32 + (i / TILE) as i32,
            );
            out.set(x, y, v);
        }
    }
    out
}

/// The mapping of a canvas flip: horizontal (`x → w − 1 − x`) or vertical
/// (`y → h − 1 − y`).
pub fn flip_map(
    width: u32,
    height: u32,
    horizontal: bool,
) -> impl Fn(i32, i32) -> (i32, i32) + Copy {
    let (w, h) = (width as i32, height as i32);
    move |x, y| {
        if horizontal {
            (w - 1 - x, y)
        } else {
            (x, h - 1 - y)
        }
    }
}

/// The mapping of a canvas rotation by 90°, clockwise (`clockwise`) or
/// counter-clockwise, for a canvas `width`×`height` (y down). The new canvas
/// is `height`×`width`.
pub fn rotate_map(
    width: u32,
    height: u32,
    clockwise: bool,
) -> impl Fn(i32, i32) -> (i32, i32) + Copy {
    let (w, h) = (width as i32, height as i32);
    move |x, y| {
        if clockwise {
            (h - 1 - y, x)
        } else {
            (y, w - 1 - x)
        }
    }
}

/// Flip a layer's tiles within the canvas.
pub fn flip(src: &Tiles, width: u32, height: u32, horizontal: bool) -> Tiles {
    remap(src, flip_map(width, height, horizontal))
}

/// Rotate a layer's tiles with the canvas by 90° (the new canvas is
/// `height`×`width`).
pub fn rotate90(src: &Tiles, width: u32, height: u32, clockwise: bool) -> Tiles {
    use std::collections::HashSet;
    let rotate = rotate_map(width, height, clockwise);
    let inverse = rotate_map(height, width, !clockwise);
    // A source tile maps to a square that straddles at most two destination
    // tiles. Include off-canvas pixels, just as the integer remap does.
    let mut keys = HashSet::new();
    for &(tx, ty) in src.keys() {
        let (x, y) = (tx * TILE_I32, ty * TILE_I32);
        let (a, b) = rotate(x, y);
        let (c, d) = rotate(x + TILE_I32 - 1, y + TILE_I32 - 1);
        keys.insert(tile_key(a, b));
        keys.insert(tile_key(c, d));
    }
    let keys: Vec<_> = keys.into_iter().collect();
    let render = |key: TileKey| {
        let (x0, y0) = (key.0 * TILE_I32, key.1 * TILE_I32);
        let (x1, y1) = (x0 + TILE_I32 - 1, y0 + TILE_I32 - 1);
        let (a, b) = inverse(x0, y0);
        let (c, d) = inverse(x1, y1);
        let (lo, hi) = (tile_key(a.min(c), b.min(d)), tile_key(a.max(c), b.max(d)));
        let mut tile = Tile::transparent();
        let dst = tile.raw_mut();
        for ty in lo.1..=hi.1 {
            for tx in lo.0..=hi.0 {
                let Some(input) = src.get(&(tx, ty)) else {
                    continue;
                };
                let (sx, sy) = (tx * TILE_I32, ty * TILE_I32);
                let (u, v) = rotate(sx, sy);
                let (s, t) = rotate(sx + TILE_I32 - 1, sy + TILE_I32 - 1);
                let (left, right) = (u.min(s).max(x0), u.max(s).min(x1) + 1);
                let (top, bottom) = (v.min(t).max(y0), v.max(t).min(y1) + 1);
                // Transpose short strips so both source and destination cache
                // lines are reused. Copy raw words, with no color conversion.
                let raw = input.raw();
                for band in (top..bottom).step_by(8) {
                    for x in left..right {
                        let (ix, iy) = inverse(x, band);
                        let start = ((iy - sy) as usize) * TILE + (ix - sx) as usize;
                        for row in 0..(bottom - band).min(8) as usize {
                            let from = if clockwise { start + row } else { start - row };
                            dst[((band - y0) as usize + row) * TILE + (x - x0) as usize] =
                                raw[from];
                        }
                    }
                }
            }
        }
        dst.iter().any(|&p| p != [0; 4]).then_some((key, tile))
    };
    if keys.len() < 8 {
        return keys.into_iter().filter_map(render).collect();
    }
    crate::document::par_tiles(&keys, |key, _| render(key))
        .into_iter()
        .flatten()
        .collect()
}

/// Shift a layer's tiles by (`dx`, `dy`) and drop everything outside the
/// new `width`×`height` canvas (canvas resize with an anchor; see
/// [`anchor_offset`]; also "trim to selection" with `dx = −x0`,
/// `dy = −y0`).
pub fn reframe(src: &Tiles, width: u32, height: u32, dx: i32, dy: i32) -> Tiles {
    let mut out = remap(src, |x, y| (x + dx, y + dy));
    crop(&mut out, width, height);
    out
}

/// [`reframe`] for a mask.
pub fn reframe_mask(src: &Mask, width: u32, height: u32, dx: i32, dy: i32) -> Mask {
    let mut out = src.shifted(dx, dy);
    crop_mask(&mut out, width, height);
    out
}

/// Clear everything outside the `width`×`height` canvas and drop empty tiles.
pub fn crop(tiles: &mut Tiles, width: u32, height: u32) {
    let (w, h) = (width as i32, height as i32);
    for (&(kx, ky), t) in tiles.iter_mut() {
        let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
        if tx >= 0 && ty >= 0 && tx + TILE_I32 <= w && ty + TILE_I32 <= h {
            continue;
        }
        for (i, p) in t.raw_mut().iter_mut().enumerate() {
            let (x, y) = (tx + (i % TILE) as i32, ty + (i / TILE) as i32);
            if x < 0 || y < 0 || x >= w || y >= h {
                *p = [0; 4];
            }
        }
    }
    tiles.retain(|_, t| !t.is_empty());
}

/// [`crop`] for a mask.
pub fn crop_mask(mask: &mut Mask, width: u32, height: u32) {
    let (w, h) = (width as i32, height as i32);
    for (&(kx, ky), t) in mask.tiles.iter_mut() {
        let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
        for (i, v) in t.iter_mut().enumerate() {
            let (x, y) = (tx + (i % TILE) as i32, ty + (i / TILE) as i32);
            if x < 0 || y < 0 || x >= w || y >= h {
                *v = 0.0;
            }
        }
    }
    mask.prune();
}

/// Resample a layer's tiles from a `w`×`h` canvas to `nw`×`nh` (canvas
/// resolution). Only the canvas area is resampled. Works tile by tile
/// ([`resize_tiles`]; GrazySAI resizes one dense image): same result, no
/// canvas-sized buffer.
pub fn resample(src: &Tiles, w: u32, h: u32, nw: u32, nh: u32, mode: Mode) -> Tiles {
    resize_tiles(src, w as usize, h as usize, nw as usize, nh as usize, mode)
}

/// Resample a mask the same way as a layer (values rounded to GrazySAI's
/// mask grid).
pub fn resample_mask(src: &Mask, w: u32, h: u32, nw: u32, nh: u32, mode: Mode) -> Mask {
    let resized = resample(&mask_as_tiles(src), w, h, nw, nh, mode);
    let mut out = tiles_as_mask(&resized);
    for v in out.tiles.values_mut().flat_map(|t| t.iter_mut()) {
        *v = quantize(*v);
    }
    out.prune();
    out
}

/// As GrazySAI's `mask_as_color`: store each value v as [v,v,v,v] for resampling.
pub(crate) fn mask_as_tiles(m: &Mask) -> Tiles {
    let mut out = Tiles::new();
    for (&k, t) in &m.tiles {
        if t.iter().all(|&v| v == 0.0) {
            continue;
        }
        let mut tile = Tile::transparent();
        tile.update(|i, _| Some([t[i]; 4]));
        out.insert(k, tile);
    }
    out
}

/// The reverse of [`mask_as_tiles`]: a mask from the tiles' alpha.
pub(crate) fn tiles_as_mask(t: &Tiles) -> Mask {
    let mut out = Mask::new();
    for (&k, tile) in t {
        if tile.is_empty() {
            continue;
        }
        let dst = out.tile_mut(k);
        for (d, p) in dst.iter_mut().zip(tile.raw()) {
            *d = expand(*p)[3];
        }
    }
    out.prune();
    out
}

/// Offset for a new canvas size by an anchor: `anchor` is 0, 1 or 2 per axis
/// (left/center/right, top/center/bottom).
pub fn anchor_offset(w: u32, h: u32, nw: u32, nh: u32, anchor: (u8, u8)) -> (i32, i32) {
    let d = |old: u32, new: u32, a: u8| (new as i32 - old as i32) * a as i32 / 2;
    (d(w, nw, anchor.0), d(h, nh, anchor.1))
}

/// Matrix (source → result, for [`crate::transform::transform_pixels`] with
/// [`Mode::Nearest`]) that flips one layer within `bounds` (x0, y0, x1, y1):
/// the selection's bounds, or the whole canvas `(0, 0, w, h)` without a
/// selection, as in GrazySAI's `flip_layer`.
pub fn layer_flip_matrix(bounds: (i32, i32, i32, i32), horizontal: bool) -> [f64; 6] {
    let (x0, y0, x1, y1) = bounds;
    if horizontal {
        [-1.0, 0.0, (x0 + x1) as f64, 0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0, 0.0, -1.0, (y0 + y1) as f64]
    }
}

/// Matrix (source → result, for [`crate::transform::transform_pixels`] with
/// [`Mode::Nearest`]) that rotates one layer by 90° (`cw` = clockwise)
/// around the middle of `bounds` — the selection's bounds, or
/// [`crate::selection::content_bounds`] of the layer without a selection —
/// like SAI 2017's "Rotate Layer 90deg." (GrazySAI's `rotate_layer`). The
/// middle is a whole point so pixels land on the grid.
pub fn layer_rotate_matrix(bounds: (i32, i32, i32, i32), cw: bool) -> [f64; 6] {
    let (x0, y0, x1, y1) = bounds;
    // i64: the lines of a file can reach further than half of i32
    let middle = |a: i32, b: i32| ((i64::from(a) + i64::from(b)) / 2) as f64;
    let (cx, cy) = (middle(x0, x1), middle(y0, y1));
    // clockwise (y down): (dx, dy) → (−dy, dx)
    if cw {
        [0.0, -1.0, cx + cy, 1.0, 0.0, cy - cx]
    } else {
        [0.0, 1.0, cx - cy, -1.0, 0.0, cx + cy]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::{content_bounds, pixel, rect};
    use crate::tile::TRANSPARENT;
    use crate::transform::transform_pixels;

    const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    fn put(t: &mut Tiles, x: i32, y: i32, p: [f32; 4]) {
        t.entry(tile_key(x, y))
            .or_insert_with(Tile::transparent)
            .set(x.rem_euclid(256) as usize, y.rem_euclid(256) as usize, p);
    }

    /// GrazySAI's `canvas_flip_rotate_resize_and_resolution`, on one layer.
    #[test]
    fn canvas_flip_rotate_resize_and_resolution() {
        let mut l = Tiles::new();
        put(&mut l, 1, 2, BLACK);
        let f = flip(&l, 40, 20, true);
        assert_eq!(pixel(&f, 38, 2), BLACK);
        assert_eq!(pixel(&f, 1, 2), TRANSPARENT);
        assert_eq!(pixel(&flip(&l, 40, 20, false), 1, 17), BLACK);
        // clockwise: 40×20 → 20×40
        let r = rotate90(&l, 40, 20, true);
        assert_eq!(pixel(&r, 17, 1), BLACK);
        assert_eq!(
            rotate90(&r, 20, 40, false),
            l,
            "counter-clockwise undoes clockwise"
        );
        // larger canvas, centered anchor: the point moves by half the increase
        let (dx, dy) = anchor_offset(40, 20, 60, 40, (1, 1));
        assert_eq!((dx, dy), (10, 10));
        assert_eq!(pixel(&reframe(&l, 60, 40, dx, dy), 11, 12), BLACK);
        assert_eq!(anchor_offset(40, 20, 60, 40, (2, 0)), (20, 0));
        assert_eq!(anchor_offset(40, 20, 30, 10, (2, 2)), (-10, -10));
        // what leaves the canvas is dropped
        assert!(reframe(&l, 40, 20, -5, 0).is_empty());
        // resolution ×2 by nearest: the pixel becomes 2×2
        let big = resample(&l, 40, 20, 80, 40, Mode::Nearest);
        for (x, y) in [(2, 4), (3, 4), (2, 5), (3, 5)] {
            assert_eq!(pixel(&big, x, y), BLACK, "({x}, {y})");
        }
        assert_eq!(pixel(&big, 4, 4), TRANSPARENT);
    }

    #[test]
    fn rotate_four_times_and_flip_twice_are_identity() {
        let mut l = Tiles::new();
        for (i, (x, y)) in [(0, 0), (299, 0), (5, 199), (150, 77)]
            .into_iter()
            .enumerate()
        {
            put(&mut l, x, y, [0.0, 0.0, i as f32 / 4.0, 1.0]);
        }
        let (w, h) = (300, 200);
        let mut r = l.clone();
        for k in 0..4 {
            let (cw, ch) = if k % 2 == 0 { (w, h) } else { (h, w) };
            r = rotate90(&r, cw, ch, true);
        }
        assert_eq!(r, l);
        assert_eq!(flip(&flip(&l, w, h, true), w, h, true), l);
        assert_eq!(pixel(&flip(&l, w, h, true), 0, 0), pixel(&l, 299, 0));
    }

    #[test]
    fn masks_follow_canvas_ops() {
        let m = rect(2.0, 3.0, 6.0, 5.0);
        let f = remap_mask(&m, flip_map(10, 10, true));
        assert_eq!(f.bounds(), Some((4, 3, 8, 5)));
        let r = remap_mask(&m, rotate_map(10, 10, true));
        assert_eq!(r.bounds(), Some((5, 2, 7, 6)));
        let c = reframe_mask(&m, 5, 10, 1, 0);
        assert_eq!(c.bounds(), Some((3, 3, 5, 5)));
        let big = resample_mask(&m, 10, 10, 20, 20, Mode::Nearest);
        assert_eq!(big.bounds(), Some((4, 6, 12, 10)));
        assert_eq!(big.get(4, 6), 1.0);
        let mut e = m.clone();
        crop_mask(&mut e, 2, 2);
        assert!(e.tiles.is_empty());
    }

    #[test]
    fn resample_keeps_flat_color_and_crop_clears_outside() {
        let mut l = Tiles::new();
        for y in 0..10 {
            for x in 0..10 {
                put(&mut l, x, y, [0.1, 0.2, 0.3, 0.5]);
            }
        }
        for mode in Mode::ALL {
            let s = resample(&l, 10, 10, 25, 7, mode);
            let p = pixel(&s, 12, 3);
            assert!(
                (p[3] - 0.5).abs() < 1e-5 && (p[0] - 0.1).abs() < 1e-5,
                "{mode:?} {p:?}"
            );
            assert_eq!(pixel(&s, 25, 3), TRANSPARENT);
        }
        put(&mut l, 300, 300, BLACK);
        put(&mut l, -1, 0, BLACK);
        crop(&mut l, 10, 10);
        assert_eq!(l.len(), 1);
        assert_eq!(pixel(&l, -1, 0), TRANSPARENT);
    }

    /// GrazySAI's `rotate_layer_and_merge_visible_like_sai` (rotation part):
    /// around the middle of the drawing (25, 25), a 30×10 strip becomes 10×30
    /// in the same place.
    #[test]
    fn rotate_layer_like_sai() {
        let mut l = Tiles::new();
        for x in 10..40 {
            for y in 20..30 {
                put(&mut l, x, y, BLACK);
            }
        }
        let b = content_bounds(&l).unwrap();
        let r = transform_pixels(
            &l,
            &Mask::new(),
            layer_rotate_matrix(b, true),
            Mode::Nearest,
        );
        assert_eq!(content_bounds(&r.tiles), Some((20, 10, 30, 40)));
        let b = content_bounds(&r.tiles).unwrap();
        let back = transform_pixels(
            &r.tiles,
            &Mask::new(),
            layer_rotate_matrix(b, false),
            Mode::Nearest,
        );
        assert_eq!(content_bounds(&back.tiles), Some((10, 20, 40, 30)));
        assert_eq!(back.tiles, l);
    }

    /// GrazySAI's `flip_layer` (in `canvas_flip_rotate_resize_and_resolution`):
    /// flipping vertically within the canvas moves (1, 2) to (1, 17).
    #[test]
    fn flip_layer_in_canvas_and_in_selection() {
        let mut l = Tiles::new();
        put(&mut l, 1, 2, BLACK);
        let f = transform_pixels(
            &l,
            &Mask::new(),
            layer_flip_matrix((0, 0, 40, 20), false),
            Mode::Nearest,
        );
        assert_eq!(pixel(&f.tiles, 1, 17), BLACK);
        assert_eq!(f.tiles.len(), 1);
        // in a selection 0..10: horizontally (1, 2) → (8, 2), the selection stays
        let sel = rect(0.0, 0.0, 10.0, 10.0);
        let f = transform_pixels(
            &l,
            &sel,
            layer_flip_matrix(sel.bounds().unwrap(), true),
            Mode::Nearest,
        );
        assert_eq!(pixel(&f.tiles, 8, 2), BLACK);
        assert_eq!(pixel(&f.tiles, 1, 2), TRANSPARENT);
        assert_eq!(f.mask, sel);
    }
    fn reference_rotate90(src: &Tiles, width: u32, height: u32, clockwise: bool) -> Tiles {
        remap(src, rotate_map(width, height, clockwise))
    }

    #[test]
    fn perf_rotate90_matches_original() {
        use crate::selection::perf_tests::Rng;
        let mut rng = Rng::new(0x18c42a6);
        for case in 0..256 {
            let (w, h) = match case % 8 {
                0 => (1, 1),
                1 => (256, 512),
                2 => (257, 255),
                3 => (crate::document::MAX_SIDE, 23),
                _ => (1 + rng.next(673), 1 + rng.next(471)),
            };
            let mut src = Tiles::new();
            if case % 5 == 0 {
                let mut tile = Tile::transparent();
                for p in tile.raw_mut() {
                    *p = crate::tile::quantize(rng.pixel());
                }
                src.insert((-1, 0), tile);
            }
            for _ in 0..25 {
                let (x, y) = (
                    rng.next(w.min(800) + 6) as i32 - 3,
                    rng.next(h + 6) as i32 - 3,
                );
                put(&mut src, x, y, rng.pixel());
            }
            src.entry((1, 1)).or_insert_with(Tile::transparent);
            for clockwise in [true, false] {
                assert_eq!(
                    rotate90(&src, w, h, clockwise),
                    reference_rotate90(&src, w, h, clockwise),
                    "case {case}"
                );
            }
        }
    }
}
