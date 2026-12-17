//! Stroke coverage maps and layer-mask compositing.

use super::*;

/// Sparse per-stroke `u16` values (coverage in 1/32768, or the hard mask in
/// 1/16384).
#[derive(Default)]
pub(super) struct MaskMap {
    pub(super) tiles: HashMap<TileKey, Box<[u16]>>,
}

pub(super) fn new_mask_tile() -> Box<[u16]> {
    vec![0u16; TILE * TILE].into_boxed_slice()
}

pub(super) fn refuse_mask_effect(brush: &BrushParams) -> Result<()> {
    if matches!(brush.tool, ToolKind::Blur | ToolKind::Smudge) {
        return Err(Error::Invalid(
            "blur and smudge do not support target mask".into(),
        ));
    }
    Ok(())
}

/// The mask value a stroke on a layer mask moves towards, as GrazySAI's
/// mask brush: the eraser reveals (0); any other tool takes the brush
/// color's luminance `(77 R + 150 G + 29 B) >> 8` and hides by
/// `(255 − lum) / 255` — black hides fully, white reveals, gray hides
/// partly. Rounded to SAI's mask grid (1/16384) as GrazySAI's integer
/// formula does.
pub fn mask_target(brush: &BrushParams) -> f32 {
    if brush.erases() {
        return 0.0;
    }
    let [r, g, b] = brush.color.0.map(u32::from);
    if brush.tool == ToolKind::PixelPen && brush.details.pixel_opacity < 255 {
        // For a mask target, scale luminance by source opacity before inverting it.
        let [r, g, b] = [r, g, b].map(|v| f64::from(v * 16384 / 255));
        let luminance = (0.299 * r + 0.587 * g + 0.114 * b).round_ties_even();
        let alpha = f64::from(brush.details.pixel_opacity) / 255.0;
        return 1.0 - (luminance * alpha).round_ties_even() as f32 / 16384.0;
    }
    color_mask_value([r, g, b])
}

/// How much a color hides on a mask (see [`mask_target`]).
pub(crate) fn color_mask_value([r, g, b]: [u32; 3]) -> f32 {
    let lum = (r * 77 + g * 150 + b * 29) >> 8;
    ((255 - lum.min(255)) * 0x4000 / 255) as f32 / 16384.0
}

/// A rectangle of tile pixels: x0, y0, x1, y1 (inclusive).
pub(super) type Area = [usize; 4];

/// Row-major indices of the pixels in `area`.
fn area_indices(area: Area) -> impl Iterator<Item = usize> {
    let [x0, y0, x1, y1] = area;
    (y0..=y1).flat_map(move |y| (y * TILE + x0)..=(y * TILE + x1))
}

/// Stroke coverage into a mask tile over `area`: each value is the
/// untouched value (`base`, `None` = 0) moved towards `target` by the
/// coverage (limited by the selection `sel`).
pub(super) fn coverage_into_mask(
    tile: &mut [f32],
    base: Option<&[f32]>,
    cover: &[u16],
    target: f32,
    sel: Option<&[f32]>,
    area: Area,
) {
    for i in area_indices(area) {
        let m = cover[i];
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
        let v = base.map_or(0.0, |b| b[i]);
        tile[i] = (v + (target - v) * a).clamp(0.0, 1.0);
    }
}

/// Stroke coverage `mask` into a layer tile over `area`: the untouched
/// pixel (`base`, `None` = transparent) painted in the brush color, or
/// erased. `sel` is the selected amount per pixel (`None` = everything).
/// `keep_alpha`: the layer's opacity is locked ([`crate::tile::keep_alpha`]).
#[allow(clippy::too_many_arguments, reason = "internal helper of paint")]
pub(super) fn mask_into_tile(
    tile: &mut Tile,
    base: Option<&Tile>,
    mask: &[u16],
    brush: &BrushParams,
    keep_alpha: bool,
    sel: Option<&[f32]>,
    area: Area,
) {
    #[cfg(test)]
    if binary::tests::REFERENCE.get() {
        return binary::tests::reference_mask_into_tile(
            tile, base, mask, brush, keep_alpha, sel, area,
        );
    }
    let erase = brush.erases();
    let effect = (brush.tool == ToolKind::EffectPen).then_some(brush.blend);
    let [r, g, b] = brush.color.to_f32();
    #[cfg(target_arch = "x86_64")]
    if !keep_alpha
        && sel.is_none()
        && !brush.tool.binary()
        && effect.is_none_or(|mode| mode == crate::BlendMode::Normal)
        && area[2] > area[0]
        && std::is_x86_feature_detected!("avx2")
    {
        let raw = tile.raw_mut();
        let base = base.map(Tile::raw);
        let color = [r, g, b, 1.0];
        // SAFETY: AVX2 was detected above. Each row has at least two pixels.
        unsafe {
            if erase {
                composite_rows::<true, false>(raw, base, mask, color, area)
            } else if effect.is_some() {
                composite_rows::<false, true>(raw, base, mask, color, area)
            } else {
                composite_rows::<false, false>(raw, base, mask, color, area)
            }
        }
        return;
    }
    // For the Pixel Art pen, round RGB down to the 14-bit grid,
    // then multiply all four channels by source opacity before rasterization.
    let pixel_source =
        (brush.tool == ToolKind::PixelPen && brush.details.pixel_opacity < 255 && !keep_alpha)
            .then(|| {
                let [r, g, b] = brush.color.0;
                [r, g, b, 255].map(|v| {
                    let word = u32::from(v) * 16384 / 255;
                    ((word * u32::from(brush.details.pixel_opacity) + 127) / 255) as f32 / 16384.0
                })
            });
    if brush.tool.binary() && !keep_alpha && sel.is_none() {
        let source = if erase {
            [0.0; 4]
        } else {
            pixel_source.unwrap_or([r, g, b, 1.0])
        };
        if binary::paint_full_coverage(tile, mask, source, area) {
            return;
        }
    }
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

/// Two RGBA pixels per vector. Each lane uses the original blend and
/// quantize operations, including the normal effect mode's distinct alpha
/// expression. Select the blend once per rectangle and keep the row contiguous.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_rows<const ERASE: bool, const EFFECT: bool>(
    dst: &mut [crate::tile::Px16],
    base: Option<&[crate::tile::Px16]>,
    mask: &[u16],
    color: [f32; 4],
    area: Area,
) {
    // SAFETY: a wide row always contains eight full pixels and a short
    // row contains at least two. Neither path reads across a row boundary.
    unsafe {
        if area[2] - area[0] >= 7 {
            composite_batch::<ERASE, EFFECT, 8>(dst, base, mask, color, area);
        } else {
            composite_batch::<ERASE, EFFECT, 2>(dst, base, mask, color, area);
        }
    }
}

// Read the whole group's coverage once. The last group can overlap the
// preceding one because every blend reads from the untouched base tile.
// Keep pixel and coverage values in Q15 units. The scale is a power of
// two, so moving it through the original f32 arithmetic changes only the
// exponent, with the same rounding at each step. Background attenuation
// still uses alpha in [0, 1].
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn composite_batch<const ERASE: bool, const EFFECT: bool, const N: usize>(
    dst: &mut [crate::tile::Px16],
    base: Option<&[crate::tile::Px16]>,
    mask: &[u16],
    color: [f32; 4],
    [x0, y0, x1, y1]: Area,
) {
    use std::arch::x86_64::*;
    const { assert!(N == 2 || N == 8) };
    let [r, g, b, a] = color;
    let rgb = _mm256_setr_ps(r, g, b, a, r, g, b, a);
    let scale = _mm256_set1_ps(ONE as f32);
    let inv_scale = _mm256_set1_ps(1.0 / ONE as f32);
    let one = _mm256_set1_ps(1.0);
    for y in y0..=y1 {
        let start = y * TILE + x0;
        let end = y * TILE + x1 + 1;
        let tail = (!(end - start).is_multiple_of(N)).then_some(end - N);
        for k in (start..=end - N).step_by(N).chain(tail) {
            // Duplicate the short pair so the all-zero test is the same.
            let group = if N == 8 {
                // SAFETY: [k, k+8) is inside this scanline.
                unsafe { _mm_loadu_si128(mask[k..k + 8].as_ptr().cast()) }
            } else {
                _mm_set1_epi32((u32::from(mask[k]) | (u32::from(mask[k + 1]) << 16)) as i32)
            };
            let empty = _mm_movemask_epi8(_mm_cmpeq_epi16(group, _mm_setzero_si128()));
            if empty == 0xffff {
                continue;
            }
            let values = _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(group));
            for j in 0..N / 2 {
                let i = k + j * 2;
                let x = (j * 2) as i32;
                let coverage = _mm256_permutevar8x32_ps(
                    values,
                    _mm256_setr_epi32(x, x, x, x, x + 1, x + 1, x + 1, x + 1),
                );
                let alpha = _mm256_mul_ps(coverage, inv_scale);
                // SAFETY: i and i+1 are in this group in both tile buffers.
                unsafe {
                    let words = base.map_or(_mm_setzero_si128(), |p| {
                        _mm_loadu_si128(p.as_ptr().add(i).cast())
                    });
                    let px = _mm256_cvtepi32_ps(_mm256_cvtepu16_epi32(words));
                    let bg = _mm256_mul_ps(px, _mm256_sub_ps(one, alpha));
                    let mut out = if ERASE {
                        bg
                    } else {
                        _mm256_add_ps(_mm256_mul_ps(rgb, coverage), bg)
                    };
                    if EFFECT {
                        let oa =
                            _mm256_sub_ps(_mm256_add_ps(coverage, px), _mm256_mul_ps(alpha, px));
                        out = _mm256_blend_ps::<0x88>(out, oa);
                    }
                    let clamped = _mm256_min_ps(scale, _mm256_max_ps(_mm256_setzero_ps(), out));
                    let q = _mm256_cvttps_epi32(_mm256_add_ps(clamped, _mm256_set1_ps(0.5)));
                    let q = _mm256_min_epi32(q, _mm256_shuffle_epi32::<0xff>(q));
                    let packed = _mm_packus_epi32(
                        _mm256_castsi256_si128(q),
                        _mm256_extracti128_si256::<1>(q),
                    );
                    let ptr = dst.as_mut_ptr().add(i).cast();

                    // Two bits per u16. Preserve the destination of each zero mask.
                    let skip = (empty >> (j * 4)) & 15;
                    if skip == 0 {
                        _mm_storeu_si128(ptr, packed);
                    } else {
                        let previous = _mm_loadu_si128(ptr);
                        let keep = _mm_set_epi64x(
                            -i64::from(skip & 0b1100 != 0),
                            -i64::from(skip & 0b0011 != 0),
                        );
                        _mm_storeu_si128(ptr, _mm_blendv_epi8(packed, previous, keep));
                    }
                }
            }
        }
    }
}

/// Hardest step from 20 px: a dab's shape goes into the stroke mask as a
/// maximum.
pub(super) fn add_to_hard_mask(
    mask: &mut MaskMap,
    px: f32,
    py: f32,
    shape: &Shape,
    clip: (i32, i32),
) {
    #[cfg(test)]
    if binary::tests::REFERENCE.get() {
        return tests::reference_add_to_hard_mask(mask, px, py, shape, clip);
    }
    let Some((inner, edge, a)) = shape.mask() else {
        return;
    };
    let reach = inner + edge + 1.0;
    let (x0, x1) = (
        ((px - reach).floor() as i32).max(0),
        ((px + reach).ceil() as i32).min(clip.0 - 1),
    );
    let (y0, y1) = (
        ((py - reach).floor() as i32).max(0),
        ((py + reach).ceil() as i32).min(clip.1 - 1),
    );
    if x0 > x1 || y0 > y1 {
        return;
    }
    for ty in y0.div_euclid(TILE_I32)..=y1.div_euclid(TILE_I32) {
        for tx in x0.div_euclid(TILE_I32)..=x1.div_euclid(TILE_I32) {
            let (bx, by) = (tx * TILE_I32, ty * TILE_I32);
            let existing = mask.tiles.remove(&(tx, ty));
            let had = existing.is_some();
            let mut t = existing.unwrap_or_else(new_mask_tile);
            let mut hit = false;
            for y in y0.max(by)..=y1.min(by + TILE_I32 - 1) {
                let cy = y as f32 + 0.5 - py;
                let w2 = (reach + 1.0) * (reach + 1.0) - cy * cy;
                if w2 < 0.0 {
                    continue;
                }
                let w = w2.sqrt() + 1.0;
                let ra = x0.max(bx).max((px - w).floor() as i32);
                let rb = x1.min(bx + TILE_I32 - 1).min((px + w).ceil() as i32);
                let row = ((y - by) * TILE_I32) as usize;
                if ra > rb {
                    continue;
                }
                let eval_edge = |x: i32, dst: &mut u16| {
                    let cx = x as f32 + 0.5 - px;
                    let e = ((cx * cx + cy * cy).sqrt() - inner).max(0.0);
                    let f = (1.0 - e / edge).max(0.0);
                    let v = (((f * f * f - f) * a + f) * 16384.0) as i32;
                    if v > 0 {
                        *dst = (*dst).max(v as u16);
                    }
                    v > 0
                };
                // The entire chord has e=0, f=1. Check its two furthest pixel
                // centres with the original distance computation before filling:
                // the estimate may round differently at a tangent.
                let half = (inner * inner - cy * cy).max(0.0).sqrt();
                let left = ((px - 0.5 - half).ceil() as i32).max(ra);
                let right = ((px - 0.5 + half).floor() as i32).min(rb);
                let inside = |x: i32| {
                    let cx = x as f32 + 0.5 - px;
                    (cx * cx + cy * cy).sqrt() <= inner
                };
                let offset = |x: i32| row + (x - bx) as usize;
                if left <= right && inside(left) && inside(right) {
                    for x in ra..left {
                        eval_edge(x, &mut t[offset(x)]);
                    }
                    t[offset(left)..=offset(right)].fill(16384);
                    hit = true;
                    for x in right + 1..=rb {
                        hit |= eval_edge(x, &mut t[offset(x)]);
                    }
                } else {
                    for x in ra..=rb {
                        hit |= eval_edge(x, &mut t[offset(x)]);
                    }
                }
            }
            if had || hit {
                mask.tiles.insert((tx, ty), t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{paint, pt};
    use super::*;

    pub(super) fn reference_add_to_hard_mask(
        mask: &mut MaskMap,
        px: f32,
        py: f32,
        shape: &Shape,
        clip: (i32, i32),
    ) {
        let Some((inner, edge, a)) = shape.mask() else {
            return;
        };
        let reach = inner + edge + 1.0;
        let (x0, x1) = (
            ((px - reach).floor() as i32).max(0),
            ((px + reach).ceil() as i32).min(clip.0 - 1),
        );
        let (y0, y1) = (
            ((py - reach).floor() as i32).max(0),
            ((py + reach).ceil() as i32).min(clip.1 - 1),
        );
        if x0 > x1 || y0 > y1 {
            return;
        }
        for ty in y0.div_euclid(TILE_I32)..=y1.div_euclid(TILE_I32) {
            for tx in x0.div_euclid(TILE_I32)..=x1.div_euclid(TILE_I32) {
                let (bx, by) = (tx * TILE_I32, ty * TILE_I32);
                let existing = mask.tiles.remove(&(tx, ty));
                let had = existing.is_some();
                let mut t = existing.unwrap_or_else(new_mask_tile);
                let mut hit = false;
                for y in y0.max(by)..=y1.min(by + TILE_I32 - 1) {
                    let cy = y as f32 + 0.5 - py;
                    let w2 = (reach + 1.0) * (reach + 1.0) - cy * cy;
                    if w2 < 0.0 {
                        continue;
                    }
                    let w = w2.sqrt() + 1.0;
                    let ra = x0.max(bx).max((px - w).floor() as i32);
                    let rb = x1.min(bx + TILE_I32 - 1).min((px + w).ceil() as i32);
                    let row = ((y - by) * TILE_I32) as usize;
                    for x in ra..=rb {
                        let cx = x as f32 + 0.5 - px;
                        let e = ((cx * cx + cy * cy).sqrt() - inner).max(0.0);
                        let f = (1.0 - e / edge).max(0.0);
                        let v = (((f * f * f - f) * a + f) * 16384.0) as i32;
                        if v > 0 {
                            let i = row + (x - bx) as usize;
                            t[i] = t[i].max(v as u16);
                            hit = true;
                        }
                    }
                }
                if had || hit {
                    mask.tiles.insert((tx, ty), t);
                }
            }
        }
    }

    #[test]
    fn soft_composite_matches_reference_at_every_coverage() {
        let mut seed = 0x753a_d246u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as u16
        };
        let mut base = Tile::transparent();
        let mut mask = new_mask_tile();
        for (i, (px, m)) in base.raw_mut().iter_mut().zip(&mut *mask).enumerate() {
            let a = next() % 32769;
            *px = [next().min(a), next().min(a), next().min(a), a];
            *m = if i <= ONE as usize {
                i as u16
            } else if i % 4 == 0 {
                0
            } else {
                next() % 32769
            };
        }
        for tool in [ToolKind::Pencil, ToolKind::Eraser, ToolKind::EffectPen] {
            for source in [Some(&base), None] {
                for area in [
                    [0, 0, 255, 255],
                    [7, 18, 239, 241],
                    [254, 0, 255, 255],
                    [249, 0, 255, 255],
                    [248, 0, 255, 255],
                    [247, 0, 255, 255],
                    [3, 0, 17, 255],
                ] {
                    let mut brush = tool.preset();
                    brush.color = crate::Color([next() as u8, 255, 71]);
                    // Make skipped and out-of-area writes observable, even on
                    // a missing base tile.
                    let mut actual = Tile::filled([0.5, 0.125, 0.0, 0.75]);
                    let mut reference = actual.clone();
                    mask_into_tile(&mut actual, source, &mask, &brush, false, None, area);
                    binary::tests::reference_mask_into_tile(
                        &mut reference,
                        source,
                        &mask,
                        &brush,
                        false,
                        None,
                        area,
                    );
                    assert!(actual == reference, "{tool:?} {area:?}");
                }
            }
        }
    }

    #[test]
    fn effect_pen_blends_its_stroke_with_the_paint_below() {
        let run = |color: crate::Color| {
            let mut layer = Layer::new(1, "t");
            for y in 0..40 {
                for x in 0..100 {
                    layer.set_pixel(x, y, [0.2, 0.4, 0.8, 1.0]);
                }
            }
            let brush = BrushParams {
                size: 10.0,
                color,
                blend: crate::BlendMode::Multiply,
                ..ToolKind::EffectPen.preset()
            };
            paint(
                &mut layer,
                &brush,
                &[pt(10.0, 20.5), pt(90.0, 20.5)],
                100,
                40,
            );
            layer.pixel(50, 20)
        };
        // multiply by white changes nothing, by black gives black
        let white = run(crate::Color::WHITE);
        assert!(
            (white[0] - 0.2).abs() < 2e-3 && (white[2] - 0.8).abs() < 2e-3,
            "{white:?}"
        );
        let black = run(crate::Color::BLACK);
        assert!(
            black[0] < 2e-3 && black[2] < 2e-3 && black[3] > 0.99,
            "{black:?}"
        );
    }
}

#[cfg(test)]
mod pixel_pen_tests {
    use super::*;

    #[test]
    fn sampled_argb_changes_only_pixel_pen_source() {
        use crate::brush::pixel_pen_sample;
        assert_eq!(pixel_pen_sample([0., 0., 0., 63. / 16384.]), (None, 0));
        let (rgb, opacity) = pixel_pen_sample([0.5, 0.25, 0., 0.5]);
        assert_eq!(rgb, Some(crate::Color([255, 127, 0])));
        assert_eq!(opacity, 127);
        let doc = crate::Document::new(16, 16, None).unwrap();
        let mut layer = doc.layers[0].clone();
        layer.set_pixel(4, 4, [0., 0., 1., 1.]);
        let mut brush = ToolKind::PixelPen.preset();
        brush.size = 3.;
        brush.color = rgb.unwrap();
        let points = [StrokePoint {
            x: 4.5,
            y: 4.5,
            pressure: 1.,
            tip_angle: None,
        }];
        let paint =
            |brush: &BrushParams| render(&layer, brush, &points, 16, 16).unwrap()[&(0, 0)].clone();
        let before = paint(&brush);
        brush.details.layer_argb = true;
        assert_eq!(before.raw(), paint(&brush).raw());
        brush.details.pixel_opacity = opacity;
        let target = f32::from(opacity) / 255.;
        let pixel = paint(&brush).get(4, 4);
        assert!((pixel[3] - target).abs() < 1. / 32768.);
        assert_eq!((pixel[0], pixel[2]), (pixel[3], 0.));
        brush.details.pixel_opacity = 0;
        assert_eq!(paint(&brush).get(4, 4), [0.; 4]);
        layer.props.locks.alpha = true;
        let locked = render(&layer, &brush, &points, 16, 16).unwrap();
        assert_eq!(locked[&(0, 0)].get(4, 4)[3], 1.);
    }
}
