//! Blur and smudge effect painting.
//! Smudge coloring adapted from GrazySAI paint-core/src/stroke.rs, commit
//! 0dece6f, MIT, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.

use super::*;

use crate::tile::Px16;

/// Reused across dabs. Only the active tool's pixels are allocated.
#[derive(Default)]
pub(super) struct Buffers {
    blur: crate::mix::BlurScratch,
    blurred: Vec<[f64; 4]>,
    smudged: Vec<Px16>,
    xs: Axis,
    ys: Axis,
}

// A very large effect can cover most of the canvas. Don't pin its snapshot
// after a push or let geometric capacity growth double that allocation.
const RETAIN_BYTES: usize = 8 * 1024 * 1024;

/// Source runs stop at tile boundaries so both the uniformity check and
/// snapshot copy need just one lookup per tile in a scanline.
fn source_runs<'a>(
    canvas: &'a Canvas<'_>,
    x0: i32,
    x1: i32,
    y: i32,
) -> impl Iterator<Item = (std::ops::Range<usize>, Option<&'a [Px16]>)> {
    (x0 / TILE_I32..=x1 / TILE_I32).map(move |tx| {
        let start = x0.max(tx * TILE_I32);
        let end = x1.min(tx * TILE_I32 + (TILE_I32 - 1));
        let range = (start - x0) as usize..(end - x0) as usize + 1;
        let key = (tx, y / TILE_I32);
        let tile = canvas
            .tiles
            .get(&key)
            .or_else(|| canvas.base.tiles.get(&key));
        let src = index_of(start, y);
        let pixels = tile.map(|t| &t.raw()[src..src + range.len()]);
        (range, pixels)
    })
}

/// Copy the layer as it stands before this dab. A row crosses very few tiles,
/// so each lookup serves an entire run of stored pixels. Blur repeats edge
/// pixels and smudge leaves its off-canvas padding transparent.
fn snapshot<T: Copy + Default>(
    out: &mut Vec<T>,
    canvas: &Canvas<'_>,
    clip: (i32, i32),
    (x0, y0): (i32, i32),
    (w, h): (usize, usize),
    repeat: bool,
    copy_run: impl Fn(&mut [T], &[Px16]),
) {
    if w * h > out.capacity() && w * h * size_of::<T>() > RETAIN_BYTES {
        *out = Vec::new();
    }
    out.resize(w * h, T::default());
    let start = (-x0).clamp(0, w as i32) as usize;
    let end = clip.0.saturating_sub(x0).clamp(0, w as i32) as usize;
    if start >= end {
        out.fill(T::default());
        return;
    }
    for (j, row) in out.chunks_exact_mut(w).enumerate() {
        let y = y0.saturating_add(j as i32);
        if !repeat && !(0..clip.1).contains(&y) {
            row.fill(T::default());
            continue;
        }
        let y = y.clamp(0, clip.1 - 1);
        for (run, pixels) in source_runs(canvas, x0 + start as i32, x0 + (end - 1) as i32, y) {
            let dst = &mut row[start + run.start..start + run.end];
            if let Some(pixels) = pixels {
                copy_run(dst, pixels);
            } else {
                dst.fill(T::default());
            }
        }
        let (first, last) = if repeat {
            (row[start], row[end - 1])
        } else {
            (T::default(), T::default())
        };
        row[..start].fill(first);
        row[end..].fill(last);
    }
}

/// Keep the original f32 translation and floor at each coordinate: adding a
/// fractional offset need not round the same way on both sides of a power of two.
#[derive(Default)]
struct Axis {
    origin: i32,
    len: usize,
    taps: Vec<(usize, f64)>,
}

impl Axis {
    fn reset(&mut self, first: i32, last: i32, delta: f32, limit: i32) {
        let base = |floor: f32| (floor as i32).clamp(-2, limit);
        // Two transparent taps suffice however far the source is outside.
        let origin = base((first as f32 + delta).floor());
        self.taps.clear();
        self.taps.extend((first..=last).map(|x| {
            let value = x as f32 + delta;
            let floor = value.floor();
            ((base(floor) - origin) as usize, f64::from(value - floor))
        }));
        self.origin = origin;
        self.len = self.taps.last().unwrap().0 + 2;
    }
}

enum Samples<'a> {
    Blur {
        pixels: &'a [[f64; 4]],
        w: usize,
        offset: usize,
    },
    Smudge {
        pixels: &'a [Px16],
        xs: &'a Axis,
        ys: &'a Axis,
    },
}

impl<'a> Samples<'a> {
    /// A uniform footprint (including its halo) needs no pixel writes.
    fn blur(
        scratch: &'a mut Buffers,
        canvas: &Canvas<'_>,
        clip: (i32, i32),
        bounds: [i32; 4],
        radius: usize,
    ) -> Option<Self> {
        let [x0, y0, x1, y1] = bounds;
        let halo = 3 * radius;
        let w = (x1 - x0 + 1) as usize + 2 * halo;
        let h = (y1 - y0 + 1) as usize + 2 * halo;
        let bx = x0 - halo as i32;
        let by = y0 - halo as i32;
        let left = bx.max(0);
        let top = by.max(0);
        let right = x1.saturating_add(halo as i32).min(clip.0 - 1);
        let bottom = y1.saturating_add(halo as i32).min(clip.1 - 1);
        let first = canvas.pixel(left, top);
        let stored = quantize(first);
        // A stored channel is an integer times 2^-15. Even 33 identical
        // terms sum exactly in f64, every slide adds zero, and division yields
        // that channel exactly. Repeating the canvas edge cannot change it.
        if (top..=bottom).all(|y| {
            source_runs(canvas, left, right, y).all(|(_, pixels)| {
                pixels.map_or(stored == [0; 4], |run| run.iter().all(|&p| p == stored))
            })
        }) {
            return None;
        }
        let pixels = &mut scratch.blurred;
        snapshot(pixels, canvas, clip, (bx, by), (w, h), true, |out, run| {
            for (p, &raw) in out.iter_mut().zip(run) {
                *p = expand(raw).map(f64::from);
            }
        });
        scratch.blur.apply(pixels, w, &[radius; 3], halo);
        Some(Samples::Blur {
            pixels,
            w,
            offset: halo * w + halo,
        })
    }

    fn smudge(
        scratch: &'a mut Buffers,
        canvas: &Canvas<'_>,
        clip: (i32, i32),
        bounds: [i32; 4],
        dx: f32,
        dy: f32,
    ) -> Self {
        let [x0, y0, x1, y1] = bounds;
        let Buffers {
            xs,
            ys,
            smudged: pixels,
            ..
        } = scratch;
        xs.reset(x0, x1, dx, clip.0);
        ys.reset(y0, y1, dy, clip.1);
        snapshot(
            pixels,
            canvas,
            clip,
            (xs.origin, ys.origin),
            (xs.len, ys.len),
            false,
            <[Px16]>::copy_from_slice,
        );
        Samples::Smudge { pixels, xs, ys }
    }

    #[inline(always)]
    fn at(&self, x: usize, y: usize) -> [f64; 4] {
        match self {
            Self::Blur { pixels, w, offset } => pixels[offset + y * w + x],
            Self::Smudge { pixels, xs, ys } => {
                let (ix, fx) = xs.taps[x];
                let (iy, fy) = ys.taps[y];
                let i = iy * xs.len + ix;
                let (a, b) = (expand(pixels[i]), expand(pixels[i + 1]));
                let (c, e) = (expand(pixels[i + xs.len]), expand(pixels[i + xs.len + 1]));
                std::array::from_fn(|k| {
                    (f64::from(a[k]) * (1.0 - fx) + f64::from(b[k]) * fx) * (1.0 - fy)
                        + (f64::from(c[k]) * (1.0 - fx) + f64::from(e[k]) * fx) * fy
                })
            }
        }
    }
}

/// Unlocked, untinted effects. Sample in f64, then interpolate in f32 and
/// round back to the pixel grid after every dab, just like the scalar loop.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend_tile(
    dest: &mut [Px16],
    covered: impl Iterator<Item = (i32, i32, usize, f32)>,
    samples: &Samples<'_>,
    (x0, y0): (i32, i32),
) {
    use std::arch::x86_64::*;
    let scale = _mm_set1_ps(f32::from(crate::tile::ONE));
    let inv = _mm_set1_ps(1.0 / f32::from(crate::tile::ONE));
    for (x, y, i, amount) in covered {
        let dst = &mut dest[i];
        let sample = samples.at((x - x0) as usize, (y - y0) as usize);
        // SAFETY: the unaligned sample load reads four f64s. Each access
        // to the destination reads or writes exactly one four-u16 pixel.
        unsafe {
            let paint = _mm256_cvtpd_ps(_mm256_loadu_pd(sample.as_ptr()));
            let p = _mm_loadl_epi64(dst.as_ptr().cast());
            let old = _mm_mul_ps(_mm_cvtepi32_ps(_mm_cvtepu16_epi32(p)), inv);
            let a = _mm_set1_ps(amount.clamp(0.0, 1.0));
            let new = _mm_add_ps(old, _mm_mul_ps(_mm_sub_ps(paint, old), a));
            let bounded = _mm_min_ps(_mm_max_ps(new, _mm_setzero_ps()), _mm_set1_ps(1.0));
            let q = _mm_cvttps_epi32(_mm_add_ps(_mm_mul_ps(bounded, scale), _mm_set1_ps(0.5)));
            let px = _mm_packus_epi32(q, q);
            _mm_storel_epi64(
                dst.as_mut_ptr().cast(),
                _mm_min_epu16(px, _mm_shufflelo_epi16::<255>(px)),
            );
        }
    }
}

impl StrokeBuilder {
    pub(super) fn is_effect(&self) -> bool {
        self.mask_target.is_none() && matches!(self.brush.tool, ToolKind::Blur | ToolKind::Smudge)
    }

    /// Effects sample a snapshot before each dab writes. Blur uses three
    /// separable box passes, approximating sigma = clamp(diameter/8, 0.5, 16).
    /// Each box radius is round(sqrt(sigma^2 + 0.25) - 0.5), at least 1.
    /// Smudge translates the previous dab's pixels to this dab (bilinear
    /// sampling), picking up the already modified layer for the next dab.
    /// Both interpolate premultiplied RGBA by footprint * density_at(pressure)
    /// * selection; alpha lock restores the destination's original alpha.
    pub(super) fn paint_effect(&mut self, layer: &Layer) {
        let scratch = self.effect.get_or_insert_default();
        let mut canvas = Canvas {
            base: layer,
            tiles: &mut self.tiles,
        };
        for chain in &mut self.chains {
            for d in chain.pending.drain(..) {
                let previous = chain.effect_previous.replace((d.x, d.y));
                let blur = self.brush.tool == ToolKind::Blur;
                let width = self.brush.details.blur_width
                    * if self.brush.details.blur_width_by_pressure {
                        crate::brush::pressure_curve(
                            d.pressure,
                            self.brush.details.blur_sensitivity,
                        )
                    } else {
                        1.0
                    };
                if (blur && width == 0.0) || (!blur && previous.is_none()) {
                    continue;
                }
                let reach = d.shape.outer() + 1.0;
                let x0 = ((d.x - reach).floor() as i32).max(0);
                let y0 = ((d.y - reach).floor() as i32).max(0);
                let x1 = ((d.x + reach).ceil() as i32).min(self.clip.0 - 1);
                let y1 = ((d.y + reach).ceil() as i32).min(self.clip.1 - 1);
                if x0 > x1 || y0 > y1 {
                    continue;
                }
                let strength = self.brush.density_at(d.pressure)
                    * if self.brush.details.image_shape {
                        self.brush.details.image_density
                    } else {
                        1.0
                    };
                if strength == 0.0 {
                    continue;
                }
                let bounds = [x0, y0, x1, y1];
                let samples = if blur {
                    let sigma =
                        (self.brush.diameter_at(d.pressure) / 8.0 * (2.0 * width)).clamp(0.5, 16.0);
                    let radius = ((sigma * sigma + 0.25).sqrt() - 0.5).round().max(1.0) as usize;
                    Samples::blur(scratch, &canvas, self.clip, bounds, radius)
                } else {
                    let (x, y) = previous.unwrap();
                    Some(Samples::smudge(
                        scratch,
                        &canvas,
                        self.clip,
                        bounds,
                        x - d.x,
                        y - d.y,
                    ))
                };
                let color = (!blur
                    && self.brush.details.smudge_coloring
                    && d.pressure > self.brush.details.smudge_uncolor)
                    .then(|| {
                        (
                            f64::from(self.brush.details.smudge_color),
                            self.brush.color.to_f32(),
                        )
                    });
                // One copy-on-write and dirty entry per touched tile. Delay both
                // until the first covered, selected pixel, even on empty layers.
                for ty in y0 / TILE_I32..=y1 / TILE_I32 {
                    for tx in x0 / TILE_I32..=x1 / TILE_I32 {
                        let key = (tx, ty);
                        let selection = self.selection.as_ref().and_then(|s| s.limit_tile(key));
                        let left = x0.max(tx * TILE_I32);
                        let right = x1.min(tx * TILE_I32 + (TILE_I32 - 1));
                        let top = y0.max(ty * TILE_I32);
                        let bottom = y1.min(ty * TILE_I32 + (TILE_I32 - 1));
                        let shape = &d.shape;
                        let mut covered = (top..=bottom)
                            .flat_map(|y| {
                                let cy = y as f32 + 0.5 - d.y;
                                (left..=right).filter_map(move |x| {
                                    let i = index_of(x, y);
                                    let cx = x as f32 + 0.5 - d.x;
                                    let amount = shape.coverage_at(cx, cy, cx * cx + cy * cy)
                                        * strength
                                        * selection.map_or(1.0, |s| s[i]);
                                    if amount <= 0.0 {
                                        None
                                    } else {
                                        Some((x, y, i, amount))
                                    }
                                })
                            })
                            .peekable();
                        if covered.peek().is_none() {
                            continue;
                        }
                        self.dirty.insert(key);
                        let tile = canvas.tile_mut(key);
                        // The snapshot includes the entire footprint. Every
                        // destination already equals this sample, even under
                        // alpha lock. Preserve the touched tile for replay
                        // and undo, but don't detach its shared pixel buffer.
                        let Some(samples) = &samples else {
                            continue;
                        };
                        let dest = tile.raw_mut();
                        #[cfg(target_arch = "x86_64")]
                        if color.is_none()
                            && !layer.props.locks.alpha
                            && std::is_x86_feature_detected!("avx2")
                        {
                            // SAFETY: checked AVX2 above.
                            unsafe { blend_tile(dest, covered, samples, (x0, y0)) };
                            continue;
                        }
                        for (x, y, i, amount) in covered {
                            let old = expand(dest[i]);
                            let mut sample = samples.at((x - x0) as usize, (y - y0) as usize);
                            if let Some((color, fg)) = color {
                                for (channel, value) in sample.iter_mut().take(3).zip(fg) {
                                    *channel += (f64::from(value) - *channel) * color;
                                }
                                sample[3] += (1.0 - sample[3]) * color;
                            }
                            let new = std::array::from_fn(|k| {
                                old[k] + (sample[k] as f32 - old[k]) * amount.clamp(0.0, 1.0)
                            });
                            dest[i] = quantize(if layer.props.locks.alpha {
                                keep_alpha(old, new)
                            } else {
                                new
                            });
                        }
                    }
                }
            }
        }
        if scratch.blurred.capacity() * size_of::<[f64; 4]>() > RETAIN_BYTES
            || scratch.smudged.capacity() * size_of::<Px16>() > RETAIN_BYTES
        {
            self.effect = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Random(u32);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }

        fn unit(&mut self) -> f32 {
            (self.next() % 32769) as f32 / 32768.0
        }
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn packed_effects_match_scalar_rounding() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut rng = Random(0xf6e2_2173);
        let mut pixels = Vec::new();
        let mut dest = Vec::new();
        let mut covered = Vec::new();
        let mut expected = Vec::new();
        for i in 0..=32768 {
            let old = quantize(std::array::from_fn(|_| rng.unit()));
            let half = (i as f64 + 0.5) / 32768.0;
            let sample = [
                half,
                1.0 - half,
                f64::from(rng.unit()),
                f64::from(rng.unit()),
            ];
            let amount = if i % 2 == 0 { 1.0 } else { rng.unit() };
            let px = expand(old);
            expected.push(quantize(std::array::from_fn(|k| {
                px[k] + (sample[k] as f32 - px[k]) * amount
            })));
            pixels.push(sample);
            dest.push(old);
            covered.push((i as i32 + 2, 7, i, amount));
        }
        let samples = Samples::Blur {
            pixels: &pixels,
            w: pixels.len(),
            offset: 0,
        };
        // SAFETY: checked AVX2 above.
        unsafe { blend_tile(&mut dest, covered.into_iter(), &samples, (2, 7)) };
        assert_eq!(dest, expected);
    }

    #[test]
    fn flat_blur_tracks_both_tiles_without_copying_pixels() {
        let mut layer = Layer::new(1, "flat");
        let solid = Tile::filled([0.125, 0.25, 0.375, 0.5]);
        for key in [(0, 0), (1, 0)] {
            layer.tiles.insert(key, solid.clone());
        }
        let mut brush = ToolKind::Blur.preset();
        brush.size = 60.0;
        for locked in [false, true] {
            layer.props.locks.alpha = locked;
            let mut stroke = StrokeBuilder::new(brush.clone(), 512, 256).unwrap();
            stroke.dab(StrokePoint {
                x: 256.0,
                y: 120.0,
                pressure: 1.0,
                tip_angle: None,
            });
            stroke.paint_effect(&layer);
            assert_eq!(stroke.take_dirty(), [(0, 0), (1, 0)].into());
            for key in [(0, 0), (1, 0)] {
                assert!(stroke.tiles()[&key].shares_pixels(&solid));
            }
        }
    }

    #[test]
    fn effect_dabs_match_reference() {
        let mut rng = Random(0xdab5_0731);
        let mut textured = Layer::new(1, "effect");
        let mut flat = Layer::new(2, "flat");
        let mut mask = Mask::new();
        for key in [(0, 0), (1, 0), (0, 1)] {
            let mut tile = Tile::transparent();
            let selection = mask.tile_mut(key);
            for (i, px) in tile.raw_mut().iter_mut().enumerate() {
                let a = match i % 7 {
                    0 => 0,
                    1 => 32768,
                    _ => (rng.next() % 32769) as u16,
                };
                *px = [0, 0, 0, a];
                for c in &mut px[..3] {
                    *c = (rng.next() % (u32::from(a) + 1)) as u16;
                }
                selection[i] = match i % 3 {
                    0 => 0.0,
                    1 => 1.0,
                    _ => rng.unit(),
                };
            }
            textured.tiles.insert(key, tile);
            flat.tiles.insert(key, Tile::filled([0.09, 0.25, 0.5, 0.7]));
        }
        let mask = Arc::new(mask);
        for size in 1..=500 {
            for tool in [ToolKind::Blur, ToolKind::Smudge] {
                let mut brush = tool.preset();
                brush.size = size as f32;
                brush.spacing = [0.0, 0.01, 0.25, 1.0, 2.0][size % 5];
                brush.hardness = rng.unit();
                brush.density = match size % 17 {
                    0 => 0.0,
                    1 => 1.0,
                    _ => rng.unit(),
                };
                brush.size_by_pressure = size % 3 != 0;
                brush.density_by_pressure = size % 4 != 0;
                brush.details.blur_width_by_pressure = size % 2 == 0;
                brush.details.blur_width = match size % 11 {
                    0 => 0.0,
                    1 => 0.5,
                    _ => 0.5 * rng.unit(),
                };
                brush.details.smudge_coloring = size % 3 != 0;
                brush.details.smudge_color = rng.unit();
                brush.details.smudge_uncolor = rng.unit();
                brush.details.image_shape = size % 5 == 0;
                brush.details.image_density = rng.unit();
                brush.color = crate::Color([rng.next() as u8, 187, 81]);
                let layer = if size % 8 == 0 {
                    &mut flat
                } else {
                    &mut textured
                };
                layer.props.locks.alpha = size % 3 == 1;
                let (w, h, x, y) = match size % 13 {
                    _ if size == 500 => (541, 529, 255.75, 256.125),
                    0 => (273, 261, 255.75, 256.125),
                    1 => (1, 1, 0.5, 0.5),
                    2 => (19, 29, -5.25, 2.0),
                    3 => (32, 17, 31.75, 16.625),
                    _ => (47, 39, rng.unit() * 52.0, rng.unit() * 43.0),
                };
                let make = || {
                    let b = StrokeBuilder::new(brush.clone(), w, h).unwrap();
                    if size % 4 < 2 {
                        b.with_selection(mask.clone())
                    } else {
                        b
                    }
                };
                let (mut new, mut old) = (make(), make());
                let p = rng.unit();
                let step = new.step_at(p);
                // Three overlapping snapshots. The last can move backwards and
                // sample beyond the opposite edge or into a missing tile.
                for (x, y, pressure) in [
                    (x, y, p),
                    (x + step, y - 0.5, 1.0),
                    (x - 0.5, y + rng.unit(), if size % 7 == 0 { 0.0 } else { p }),
                ] {
                    let point = StrokePoint {
                        x,
                        y,
                        pressure,
                        tip_angle: None,
                    };
                    new.dab(point);
                    old.dab(point);
                    new.paint_effect(layer);
                    old.reference_paint_effect(layer);
                    assert_eq!(new.take_dirty(), old.take_dirty(), "{tool:?} {size}");
                    assert_eq!(new.tiles(), old.tiles(), "{tool:?} {size}");
                    assert_eq!(new.chains[0].effect_previous, old.chains[0].effect_previous);
                }
            }
        }
    }

    impl StrokeBuilder {
        fn reference_paint_effect(&mut self, layer: &Layer) {
            let mut canvas = Canvas {
                base: layer,
                tiles: &mut self.tiles,
            };
            for chain in &mut self.chains {
                for d in std::mem::take(&mut chain.pending) {
                    let previous = chain.effect_previous.replace((d.x, d.y));
                    let blur = self.brush.tool == ToolKind::Blur;
                    let width = self.brush.details.blur_width
                        * if self.brush.details.blur_width_by_pressure {
                            crate::brush::pressure_curve(
                                d.pressure,
                                self.brush.details.blur_sensitivity,
                            )
                        } else {
                            1.0
                        };
                    if (blur && width == 0.0) || (!blur && previous.is_none()) {
                        continue;
                    }
                    let reach = d.shape.outer() + 1.0;
                    let x0 = ((d.x - reach).floor() as i32).max(0);
                    let y0 = ((d.y - reach).floor() as i32).max(0);
                    let x1 = ((d.x + reach).ceil() as i32).min(self.clip.0 - 1);
                    let y1 = ((d.y + reach).ceil() as i32).min(self.clip.1 - 1);
                    if x0 > x1 || y0 > y1 {
                        continue;
                    }
                    let sigma =
                        (self.brush.diameter_at(d.pressure) / 8.0 * (2.0 * width)).clamp(0.5, 16.0);
                    let radius = ((sigma * sigma + 0.25).sqrt() - 0.5).round().max(1.0) as usize;
                    let halo = if blur { 3 * radius as i32 } else { 0 };
                    let (bx, by) = (x0 - halo, y0 - halo);
                    let (w, h) = (
                        (x1 - x0 + 1 + 2 * halo) as usize,
                        (y1 - y0 + 1 + 2 * halo) as usize,
                    );
                    let (dx, dy) = previous.map_or((0.0, 0.0), |(x, y)| (x - d.x, y - d.y));
                    let mut buf = vec![[0.0f64; 4]; w * h];
                    for (j, row) in buf.chunks_mut(w).enumerate() {
                        for (i, px) in row.iter_mut().enumerate() {
                            let (x, y) = (bx + i as i32, by + j as i32);
                            *px = if blur {
                                canvas
                                    .pixel(x.clamp(0, self.clip.0 - 1), y.clamp(0, self.clip.1 - 1))
                                    .map(f64::from)
                            } else {
                                let (sx, sy) = (x as f32 + dx, y as f32 + dy);
                                let (ix, iy) = (sx.floor() as i32, sy.floor() as i32);
                                let (fx, fy) =
                                    (f64::from(sx - sx.floor()), f64::from(sy - sy.floor()));
                                let sample = |xx, yy| {
                                    if xx < 0 || yy < 0 || xx >= self.clip.0 || yy >= self.clip.1 {
                                        [0.0; 4]
                                    } else {
                                        canvas.pixel(xx, yy)
                                    }
                                };
                                let (a, b, c, e) = (
                                    sample(ix, iy),
                                    sample(ix + 1, iy),
                                    sample(ix, iy + 1),
                                    sample(ix + 1, iy + 1),
                                );
                                std::array::from_fn(|k| {
                                    (f64::from(a[k]) * (1.0 - fx) + f64::from(b[k]) * fx)
                                        * (1.0 - fy)
                                        + (f64::from(c[k]) * (1.0 - fx) + f64::from(e[k]) * fx) * fy
                                })
                            };
                        }
                    }
                    if blur {
                        for _ in 0..3 {
                            box_blur(&mut buf, w, h, radius, false);
                            box_blur(&mut buf, w, h, radius, true);
                        }
                    }
                    let strength = self.brush.density_at(d.pressure)
                        * if self.brush.details.image_shape {
                            self.brush.details.image_density
                        } else {
                            1.0
                        };
                    for y in y0..=y1 {
                        for x in x0..=x1 {
                            let (cx, cy) = (x as f32 + 0.5 - d.x, y as f32 + 0.5 - d.y);
                            let amount = d.shape.coverage_at(cx, cy, cx * cx + cy * cy)
                                * strength
                                * self.selection.as_ref().map_or(1.0, |s| s.get(x, y));
                            if amount <= 0.0 {
                                continue;
                            }
                            let old = canvas.pixel(x, y);
                            let mut sample = buf[(y - by) as usize * w + (x - bx) as usize];
                            if !blur
                                && self.brush.details.smudge_coloring
                                && d.pressure > self.brush.details.smudge_uncolor
                            {
                                let color = f64::from(self.brush.details.smudge_color);
                                let fg = self.brush.color.to_f32();
                                for (channel, value) in sample.iter_mut().take(3).zip(fg) {
                                    *channel += (f64::from(value) - *channel) * color;
                                }
                                sample[3] += (1.0 - sample[3]) * color;
                            }
                            let new = std::array::from_fn(|k| {
                                old[k] + (sample[k] as f32 - old[k]) * amount.clamp(0.0, 1.0)
                            });
                            let key = tile_key(x, y);
                            canvas.tile_mut(key).raw_mut()[index_of(x, y)] =
                                quantize(if layer.props.locks.alpha {
                                    keep_alpha(old, new)
                                } else {
                                    new
                                });
                            self.dirty.insert(key);
                        }
                    }
                }
            }
        }
    }
}
