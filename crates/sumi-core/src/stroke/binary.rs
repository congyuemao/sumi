//! Binary pen grid placement.

use super::*;
use std::sync::OnceLock;

const CACHED_DIAMETERS: usize = 500;

/// One inset per scanline of a grid-aligned circle. Translating by an
/// integer preserves the half-pixel offsets exactly in this coordinate range.
/// Keep the original f32 edge test, including its square-root rounding.
fn insets(size: usize) -> &'static [u16] {
    static CACHE: [OnceLock<Box<[u16]>>; CACHED_DIAMETERS] =
        [const { OnceLock::new() }; CACHED_DIAMETERS];
    CACHE[size - 1].get_or_init(|| {
        let radius = size as f32 * 0.5;
        let mut rows = vec![0; size];
        let mut left = size / 2;
        for y in 0..size.div_ceil(2) {
            let cy = y as f32 + 0.5 - radius;
            while left > 0 {
                let cx = (left - 1) as f32 + 0.5 - radius;
                if (cx * cx + cy * cy).sqrt() > radius {
                    break;
                }
                left -= 1;
            }
            rows[y] = left as u16;
            rows[size - 1 - y] = left as u16;
        }
        rows.into_boxed_slice()
    })
}

/// Returns None for off-grid symmetry images or circles outside the cache.
/// The caller then evaluates the original dab directly.
pub(super) fn paint_grid_circle(
    center: (f32, f32),
    radius: f32,
    cap: u16,
    key: TileKey,
    bounds: [i32; 4],
    tile: &mut Option<Box<[u16]>>,
) -> Option<bool> {
    let size = (radius * 2.0) as usize;
    let (left, top) = (center.0 - radius, center.1 - radius);
    if !(1..=CACHED_DIAMETERS).contains(&size)
        || center.0.abs().max(center.1.abs()) >= (1 << 22) as f32
        || left as i32 as f32 + radius != center.0
        || top as i32 as f32 + radius != center.1
    {
        return None;
    }
    if cap == 0 {
        return Some(false);
    }
    let (left, top) = (left as i32, top as i32);
    let (bx, by) = (key.0 * TILE_I32, key.1 * TILE_I32);
    let [x0, y0, x1, y1] = bounds;
    let xa = bx.max(x0);
    let xb = (bx + TILE_I32 - 1).min(x1);
    let ya = by.max(y0).max(top);
    let yb = (by + TILE_I32 - 1).min(y1).min(top + size as i32 - 1);
    let rows = insets(size);
    let mut hit = false;
    for y in ya..=yb {
        let inset = i32::from(rows[(y - top) as usize]);
        let start = xa.max(left + inset);
        let end = xb.min(left + size as i32 - 1 - inset);
        if start <= end {
            let row = (y - by) as usize * TILE;
            let data = tile.get_or_insert_with(new_mask_tile);
            let span = &mut data[row + (start - bx) as usize..=row + (end - bx) as usize];
            // Binary coverage is the maximum of dab densities. The minimum
            // before the update tells whether this tile actually changed.
            let mut min = cap;
            for old in span {
                min = min.min(*old);
                *old = (*old).max(cap);
            }
            hit |= min < cap;
        }
    }
    Some(hit)
}

/// With full coverage, all terms multiplied by (1 - coverage) are zero:
/// the stored pixel is the quantized source, including for the eraser.
/// Zero coverage leaves the tile untouched. A pressure or density override
/// can leave intermediate values anywhere in the rectangle, even on a
/// later fully opaque dab, so check the actual coverage before copying.
pub(super) fn paint_full_coverage(
    tile: &mut Tile,
    mask: &[u16],
    source: Px,
    [x0, y0, x1, y1]: Area,
) -> bool {
    let cols = x0..=x1;
    let cover = &mask.as_chunks::<TILE>().0[y0..=y1];
    if cover
        .iter()
        .any(|row| row[cols.clone()].iter().any(|&m| m != 0 && m != ONE as u16))
    {
        return false;
    }
    let solid = quantize(source);
    let pixels = &mut tile.raw_mut().as_chunks_mut::<TILE>().0[y0..=y1];
    for (row, cover) in pixels.iter_mut().zip(cover) {
        for (dst, &m) in row[cols.clone()].iter_mut().zip(&cover[cols.clone()]) {
            if m != 0 {
                *dst = solid;
            }
        }
    }
    true
}

impl StrokeBuilder {
    /// The binary pen (GrazySAI): from
    /// the last placed point towards the current one take the crossings
    /// with the nearest grid lines x = round(x), y = round(y) (coordinates
    /// shifted by -0.5, rounding half to even); the crossing
    /// nearest the current point is used (a lone one only within 1 px). The
    /// dab sits on whole pixels: the size is rounded, odd sizes centred in
    /// a pixel. Returns the centre and radius.
    pub(super) fn binary_point(
        &mut self,
        x: f64,
        y: f64,
        diameter: f32,
    ) -> Option<(f32, f32, f32)> {
        #[cfg(test)]
        if tests::REFERENCE.get() {
            return self.reference_binary_point(x, y, diameter);
        }
        let rnd = |v: f64| v.round_ties_even();
        let (x, y) = (x - 0.5, y - 0.5);
        let at = match self.bin_prev {
            None => (x, y),
            Some((px, py)) => {
                let (dx, dy) = (x - px, y - py);
                let a = (dx != 0.0).then(|| (rnd(x), dy / dx * (rnd(x) - px) + py));
                let b = (dy != 0.0).then(|| (dx / dy * (rnd(y) - py) + px, rnd(y)));
                let d = |q: (f64, f64)| (q.0 - x).hypot(q.1 - y);
                match (a, b) {
                    (Some(a), Some(b)) => {
                        if d(b) < d(a) {
                            b
                        } else {
                            a
                        }
                    }
                    (Some(q), None) | (None, Some(q)) if d(q) <= 1.000001 => q,
                    _ => return None,
                }
            }
        };
        self.bin_prev = Some(at);
        let size = f64::from(diameter).round_ties_even().max(1.0);
        let half = if size as i64 % 2 == 1 { 0.5 } else { 0.0 };
        let circle = (
            (rnd(at.0) + half) as f32,
            (rnd(at.1) + half) as f32,
            (size / 2.0) as f32,
        );
        // Inside one push these dabs have the same cap. A second copy
        // cannot raise coverage, but its grid crossing still advances bin_prev.
        if self.symmetry.is_none()
            && (!self.brush.density_by_pressure || self.density_override.is_some())
            && self
                .queued
                .last()
                .is_some_and(|d| d.is_binary_circle(circle))
        {
            return None;
        }
        Some(circle)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{paint, pt};
    use super::*;

    impl StrokeBuilder {
        pub(super) fn reference_binary_point(
            &mut self,
            x: f64,
            y: f64,
            diameter: f32,
        ) -> Option<(f32, f32, f32)> {
            let rnd = |v: f64| v.round_ties_even();
            let (x, y) = (x - 0.5, y - 0.5);
            let at = match self.bin_prev {
                None => (x, y),
                Some((px, py)) => {
                    let (dx, dy) = (x - px, y - py);
                    let a = (dx != 0.0).then(|| (rnd(x), dy / dx * (rnd(x) - px) + py));
                    let b = (dy != 0.0).then(|| (dx / dy * (rnd(y) - py) + px, rnd(y)));
                    let d = |q: (f64, f64)| (q.0 - x).hypot(q.1 - y);
                    match (a, b) {
                        (Some(a), Some(b)) => {
                            if d(b) < d(a) {
                                b
                            } else {
                                a
                            }
                        }
                        (Some(q), None) | (None, Some(q)) if d(q) <= 1.000001 => q,
                        _ => return None,
                    }
                }
            };
            self.bin_prev = Some(at);
            let size = f64::from(diameter).round_ties_even().max(1.0);
            let half = if size as i64 % 2 == 1 { 0.5 } else { 0.0 };
            Some((
                (rnd(at.0) + half) as f32,
                (rnd(at.1) + half) as f32,
                (size / 2.0) as f32,
            ))
        }
    }

    fn area_indices(area: Area) -> impl Iterator<Item = usize> {
        let [x0, y0, x1, y1] = area;
        (y0..=y1).flat_map(move |y| (y * TILE + x0)..=(y * TILE + x1))
    }

    pub(in crate::stroke) fn reference_mask_into_tile(
        tile: &mut Tile,
        base: Option<&Tile>,
        mask: &[u16],
        brush: &BrushParams,
        keep_alpha: bool,
        sel: Option<&[f32]>,
        area: Area,
    ) {
        let erase = brush.erases();
        let effect = (brush.tool == ToolKind::EffectPen).then_some(brush.blend);
        let [r, g, b] = brush.color.to_f32();
        // For the Pixel Art pen, round RGB down to the 14-bit grid,
        // then multiply all four channels by source opacity before rasterization.
        let pixel_source = (brush.tool == ToolKind::PixelPen
            && brush.details.pixel_opacity < 255
            && !keep_alpha)
            .then(|| {
                let [r, g, b] = brush.color.0;
                [r, g, b, 255].map(|v| {
                    let word = u32::from(v) * 16384 / 255;
                    ((word * u32::from(brush.details.pixel_opacity) + 127) / 255) as f32 / 16384.0
                })
            });
        let raw = tile.raw_mut();
        for i in area_indices(area) {
            let m = mask[i];
            if m == 0 {
                continue;
            }
            let mut a = m as f32 / ONE as f32;
            if let Some(s) = sel {
                a = limit(a, s[i]);
                if a <= 0.0 {
                    continue;
                }
            }
            let inv = 1.0 - a;
            let px = base.map_or([0.0; 4], |t| t.at(i));
            let new = if erase {
                px.map(|c| c * inv)
            } else if let Some(src) = pixel_source {
                // Sumi's binary coverage replaces the covered part of the old pixel.
                std::array::from_fn(|k| src[k] * a + px[k] * inv)
            } else if let Some(mode) = effect {
                // the stroke as a layer of its own over the paint, in its mode
                crate::blend::composite(mode, px, [r * a, g * a, b * a, a], 1.0)
            } else {
                [
                    r * a + px[0] * inv,
                    g * a + px[1] * inv,
                    b * a + px[2] * inv,
                    a + px[3] * inv,
                ]
            };
            raw[i] = crate::tile::quantize(if keep_alpha {
                crate::tile::keep_alpha(px, new)
            } else {
                new
            });
        }
    }

    thread_local! {
        pub(in crate::stroke) static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn binary_composite_matches_reference_at_every_source_opacity() {
        let mut base = Tile::transparent();
        let area = [243, 6, 255, 13];
        let mut mask = new_mask_tile();
        for i in area_indices(area) {
            let alpha = (i % 137) as f32 / 136.0;
            base.put(i, [0.25 * alpha, alpha, 0.5 * alpha, alpha]);
            mask[i] = if i % 4 == 0 { 0 } else { ONE as u16 };
        }
        for opacity in 0..=255 {
            let mut brush = ToolKind::PixelPen.preset();
            brush.details.pixel_opacity = opacity;
            brush.color = crate::Color([255 - opacity, 137, opacity]);
            for last in [1, ONE as u16] {
                // A single partially covered pixel at the far corner must
                // still select the original interpolation for the rectangle.
                mask[13 * TILE + 255] = last;
                let (mut actual, mut expected) = (base.clone(), base.clone());
                mask_into_tile(&mut actual, Some(&base), &mask, &brush, false, None, area);
                reference_mask_into_tile(
                    &mut expected,
                    Some(&base),
                    &mask,
                    &brush,
                    false,
                    None,
                    area,
                );
                assert!(
                    actual == expected,
                    "opacity {opacity}, last coverage {last}"
                );
            }
        }
    }

    #[test]
    fn binary_scanlines_match_every_diameter() {
        for size in 1..=500 {
            let radius = size as f32 / 2.0;
            let rows = insets(size);
            for (y, &inset) in rows.iter().enumerate() {
                let cy = y as f32 + 0.5 - radius;
                let span = usize::from(inset)..size - usize::from(inset);
                for x in 0..size {
                    let cx = x as f32 + 0.5 - radius;
                    let d2 = cx * cx + cy * cy;
                    assert_eq!(
                        span.contains(&x),
                        d2 < radius * radius || d2.sqrt() <= radius,
                        "size {size} at ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn binary_push_matches_reference() {
        let mut seed = 0x8ab5_39d1u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let (width, height) = (273, 87);
        let mut layer = Layer::new(1, "reference");
        let mut selection = Mask::new();
        let mut layer_mask = crate::layer::LayerMask::new();
        for y in 0..height as i32 {
            for x in 0..256 {
                let alpha = (next() % 257) as f32 / 256.0;
                layer.set_pixel(x, y, [0.75 * alpha, 0.35 * alpha, 0.13 * alpha, alpha]);
                selection.set(x, y, [0.0, 0.375, 1.0][(x + y) as usize % 3]);
                layer_mask.hide_mut().set(x, y, alpha);
            }
        }
        layer.mask = Some(layer_mask);
        let selection = Arc::new(selection);
        for case in 0..540 {
            let tool = [ToolKind::Binary, ToolKind::BinaryEraser, ToolKind::PixelPen][case % 3];
            let size = match (case / 3) % 12 {
                0 => 1.0,
                1 => 2.0,
                2 => 5.5,
                3 => 6.5,
                4 => 150.0,
                5 => 500.0,
                _ => 1.0 + (next() % 3993) as f32 / 8.0,
            };
            let mut brush = BrushParams {
                size,
                spacing: [0.0, 0.01, 0.35, 1.0, 2.0][case % 5],
                density: [0.0, 0.00001, 0.3, 0.75, 1.0][(case / 7) % 5],
                color: crate::Color([next() as u8, next() as u8, next() as u8]),
                size_by_pressure: next() & 4 != 0,
                density_by_pressure: next() & 8 != 0,
                ..tool.preset()
            };
            brush.details.pixel_opacity = [0, 1, next() as u8, 254, 255][case % 5];
            layer.props.locks.alpha = case % 2 == 0;
            let symmetry = match (case / 5) % 3 {
                0 => None,
                1 => Some(Symmetry::Line {
                    center: [136.5, 43.25],
                    angle: 0.47,
                }),
                _ => Some(Symmetry::Point {
                    center: [143.25, 55.5],
                    angle: -0.36,
                    divisions: 3,
                    mirror: case % 2 == 1,
                }),
            };
            let builder = || {
                let mut b = StrokeBuilder::new(brush.clone(), width, height)
                    .unwrap()
                    .with_symmetry(symmetry);
                if case % 4 < 2 {
                    b = b.with_selection(Arc::clone(&selection));
                }
                match (case / 7) % 4 {
                    0 => b.on_selection(Arc::clone(&selection)),
                    1 => b.on_mask(),
                    _ => b,
                }
            };
            let (mut actual, mut reference) = (builder(), builder());
            let x = [-2.5, 0.5, 136.0, 254.5, 256.0, 274.0][(next() >> 16) as usize % 6];
            let y = [-3.0, 0.5, 43.0, 87.5][(next() >> 16) as usize % 4];
            let dx = (next() % 67) as f32 / 4.0 - 8.0;
            let dy = (next() % 43) as f32 / 4.0 - 5.0;
            for (i, (px, py)) in [(x, y), (x + dx, y), (x + dx, y + dy), (x, y), (x, y)]
                .into_iter()
                .enumerate()
            {
                let mut p = pt(px, py);
                p.pressure = [0.0, (next() % 257) as f32 / 256.0, 1.0][(case + i) % 3];
                if i == 2 && case % 4 == 0 {
                    actual.set_density(Some(0.625));
                    reference.set_density(Some(0.625));
                }
                actual.push(&layer, p).unwrap();
                REFERENCE.set(true);
                reference.push(&layer, p).unwrap();
                REFERENCE.set(false);
                assert_eq!(
                    actual.take_dirty(),
                    reference.take_dirty(),
                    "case {case}/{i}"
                );
                assert!(
                    actual.mask.tiles == reference.mask.tiles,
                    "coverage {case}/{i}"
                );
                assert!(actual.tiles == reference.tiles, "pixels {case}/{i}");
                assert_eq!(actual.mask_tiles.len(), reference.mask_tiles.len());
                for (key, tile) in &actual.mask_tiles {
                    assert!(
                        tile.iter()
                            .zip(&reference.mask_tiles[key][..])
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "mask {case}/{i}"
                    );
                }
            }
        }
    }

    #[test]
    fn binary_pen_has_no_antialiasing_and_does_not_build_up() {
        let brush = BrushParams {
            size: 5.0,
            density: 0.5,
            ..ToolKind::Binary.preset()
        };
        let mut layer = Layer::new(1, "t");
        // a slanted line, then back over it
        paint(
            &mut layer,
            &brush,
            &[pt(10.0, 10.0), pt(80.0, 40.0), pt(10.0, 10.0)],
            100,
            100,
        );
        let mut painted = 0;
        for y in 0..60 {
            for x in 0..100 {
                let a = layer.pixel(x, y)[3];
                assert!(
                    a == 0.0 || (a - 0.5).abs() < 1e-3,
                    "pixel ({x}, {y}) alpha {a}: binary pixels are all or nothing"
                );
                painted += usize::from(a > 0.0);
            }
        }
        assert!(painted > 200, "{painted} pixels painted");
    }

    #[test]
    fn pixel_pen_of_size_one_paints_single_pixels() {
        let brush = ToolKind::PixelPen.preset();
        let mut layer = Layer::new(1, "t");
        paint(
            &mut layer,
            &brush,
            &[pt(10.5, 20.5), pt(30.5, 20.5)],
            64,
            64,
        );
        // a 1 px line along row 20; the pixel where the pen lifts is not
        // painted, as in SAI
        assert_eq!(layer.pixel(15, 20)[3], 1.0);
        assert_eq!(layer.pixel(15, 19)[3], 0.0);
        assert_eq!(layer.pixel(15, 21)[3], 0.0);
        assert_eq!(layer.pixel(30, 20)[3], 0.0);
    }
}
