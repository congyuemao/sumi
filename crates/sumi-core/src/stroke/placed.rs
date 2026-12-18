//! Placed dabs and queued coverage painting.

use super::*;

/// A dab of a plain tool waiting to be laid into the stroke coverage.
pub(super) struct Placed {
    p: StrokePoint,
    shape: Shape,
    opacity: f32,
    reach: f32,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    round: bool,
    flat_cov: f32,
    flat_r2: f32,
    flat_a: u32,
    /// The brush shape / texture at this dab.
    grain: Option<DabGrain>,
    /// Coverage never goes above this: the density for binary tools (SAI's
    /// binary pen overwrites, it does not build up), full otherwise.
    cap: u32,
}

impl Placed {
    pub(super) fn is_binary_circle(&self, (x, y, radius): (f32, f32, f32)) -> bool {
        self.p.x == x && self.p.y == y && self.shape.binary == Some(radius)
    }

    /// `None` when the dab lies entirely outside the `clip` canvas.
    pub(super) fn new(
        p: StrokePoint,
        shape: Shape,
        clip: (i32, i32),
        grain: Option<DabGrain>,
        density: f32,
    ) -> Option<Self> {
        let cap = if shape.binary.is_some() {
            (density.clamp(0.0, 1.0) * ONE as f32 + 0.5) as u32
        } else {
            ONE
        };
        let opacity = shape.opacity;
        let reach = shape.outer() + 1.0;
        // Outside the `reach` circle coverage is zero — rows are walked only
        // inside the circle.
        let round = shape.coverage(reach - 1.0) <= 0.0;
        let flat_cov = shape.coverage(0.0);
        let flat_r2 = match shape.mask() {
            // inside the hard shape the mask is full — coverage is constant
            Some((inner, _, _)) => {
                let r = (inner - 1e-3).max(0.0).min(shape.flat_r2().sqrt());
                r * r
            }
            None => shape.flat_r2(),
        };
        let x0 = ((p.x - reach).floor() as i32).max(0);
        let x1 = ((p.x + reach).ceil() as i32).min(clip.0 - 1);
        let y0 = ((p.y - reach).floor() as i32).max(0);
        let y1 = ((p.y + reach).ceil() as i32).min(clip.1 - 1);
        if x0 > x1 || y0 > y1 {
            return None;
        }
        Some(Self {
            p,
            opacity,
            reach,
            x0,
            x1,
            y0,
            y1,
            round,
            flat_cov,
            flat_r2,
            flat_a: (flat_cov * opacity * ONE as f32 + 0.5) as u32,
            shape,
            grain,
            cap,
        })
    }

    /// Lay the dab onto one coverage tile (created on the first hit).
    /// Returns whether anything was hit.
    fn paint_tile(&self, key: TileKey, tile: &mut Option<Box<[u16]>>, hard_mask: &MaskMap) -> bool {
        #[cfg(test)]
        if binary::tests::REFERENCE.get() {
            return self.reference_paint_tile(key, tile, hard_mask);
        }
        if let Some(radius) = self.shape.binary
            && let Some(hit) = binary::paint_grid_circle(
                (self.p.x, self.p.y),
                radius,
                self.cap as u16,
                key,
                [self.x0, self.y0, self.x1, self.y1],
                tile,
            )
        {
            return hit;
        }
        let masked = self.shape.mask().is_some();
        let mask = hard_mask.tiles.get(&key);
        let p = self.p;
        let (tx, ty) = key;
        let (ya, yb) = (
            (ty * TILE_I32).max(self.y0),
            (ty * TILE_I32 + TILE_I32 - 1).min(self.y1),
        );
        let (xa, xb) = (
            (tx * TILE_I32).max(self.x0),
            (tx * TILE_I32 + TILE_I32 - 1).min(self.x1),
        );
        let mut hit = false;
        #[cfg(target_arch = "x86_64")]
        let profile = if self.reach >= 8.0
            && self.grain.is_none()
            && self.shape.binary.is_none()
            && self.shape.circle.is_none()
            && self.shape.stamp.is_none()
            && (0.0..=1.0).contains(&self.opacity)
            && std::is_x86_feature_detected!("avx2")
        {
            self.shape.dab.table_profile()
        } else {
            None
        };
        #[cfg(target_arch = "x86_64")]
        let had_tile = tile.is_some();
        for y in ya..=yb {
            let cy = y as f32 + 0.5 - p.y;
            let (mut ra, mut rb) = (xa, xb);
            if self.round {
                let w2 = self.reach * self.reach - cy * cy;
                if w2 < 0.0 {
                    continue;
                }
                let w = w2.sqrt() + 1.0;
                ra = ra.max((p.x - 0.5 - w).floor() as i32);
                rb = rb.min((p.x - 0.5 + w).ceil() as i32);
            }
            let row = ((y - ty * TILE_I32) * TILE_I32 - tx * TILE_I32) as isize;
            #[cfg(target_arch = "x86_64")]
            if let Some(table) = profile
                && rb - ra >= 7
            {
                let count = (rb - ra + 1) as usize / 8 * 8;
                let i = (row + ra as isize) as usize;
                let values = &mut tile.get_or_insert_with(new_mask_tile)[i..i + count];
                let limits =
                    masked.then(|| mask.map_or(&[0u16; TILE][..count], |m| &m[i..i + count]));
                // SAFETY: profile is enabled only on AVX2 hosts. Both row
                // slices span the same complete groups of eight tile pixels.
                hit |= unsafe { self.paint_profile_row(table, values, limits, ra, cy) };
                ra += count as i32;
            }
            for x in ra..=rb {
                let i = (row + x as isize) as usize;
                let old = tile.as_ref().map_or(0, |t| t[i] as u32);
                if old >= self.cap {
                    continue; // already fully covered — nothing changes
                }
                // Pixel centers are at (x + 0.5, y + 0.5).
                let cx = x as f32 + 0.5 - p.x;
                let d2 = cx * cx + cy * cy;
                let a = if d2 < self.flat_r2 && self.grain.is_none() {
                    if self.flat_cov <= 0.0 {
                        continue;
                    }
                    self.flat_a
                } else if let Some(g) = self.grain.as_ref().filter(|g| g.soft_blot()) {
                    // Neighbours in this tile index its mask directly; only
                    // those across a seam look up the neighbouring tile.
                    let mask_at = |mx: i32, my: i32| {
                        let (lx, ly) = (mx - tx * TILE_I32, my - ty * TILE_I32);
                        let v = if (0..TILE_I32).contains(&lx) && (0..TILE_I32).contains(&ly) {
                            mask.map_or(0, |t| t[(ly * TILE_I32 + lx) as usize])
                        } else {
                            hard_mask
                                .tiles
                                .get(&tile_key(mx, my))
                                .map_or(0, |t| t[index_of(mx, my)])
                        };
                        v as f32 / 16384.0
                    };
                    let cov = super::shape::soft_blot(g, (p.x, p.y), x, y, |gx, gy, ex, ey| {
                        let e2 = ex * ex + ey * ey;
                        let c = if e2 < self.flat_r2 {
                            self.flat_cov
                        } else {
                            self.shape.coverage_at(ex, ey, e2)
                        };
                        if masked { c.min(mask_at(gx, gy)) } else { c }
                    });
                    if cov <= 0.0 {
                        continue;
                    }
                    (cov * self.opacity * ONE as f32 + 0.5) as u32
                } else {
                    let mut cov = if d2 < self.flat_r2 {
                        self.flat_cov
                    } else {
                        let mut cov = self.shape.coverage_at(cx, cy, d2);
                        if masked {
                            // never above the stroke mask (in 1/16384)
                            let m = mask.map_or(0, |t| t[i]) as f32 / 16384.0;
                            cov = cov.min(m);
                        }
                        cov
                    };
                    if let Some(g) = &self.grain {
                        cov = g.apply(cov, x, y);
                    }
                    if cov <= 0.0 {
                        continue;
                    }
                    (cov * self.opacity * ONE as f32 + 0.5) as u32
                };
                hit = true;
                let t = tile.get_or_insert_with(new_mask_tile);
                // Uncapped dabs accumulate coverage with plain "over" compositing.
                let sum = if self.cap < ONE || self.shape.binary.is_some() {
                    // binary: the density, never more (and never less)
                    self.cap.max(old)
                } else {
                    old + ((ONE - old) * a + ONE / 2) / ONE
                };
                t[i] = sum.min(ONE) as u16;
            }
        }
        #[cfg(target_arch = "x86_64")]
        if !hit && !had_tile {
            *tile = None;
        }
        hit
    }

    /// Evaluate eight independent samples of the same round profile. Positions,
    /// table indices, mask limiting and opacity rounding follow the scalar order.
    /// Only the integer over operation is needed for a group in the flat centre.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn paint_profile_row(
        &self,
        profile: &[f32],
        row: &mut [u16],
        limits: Option<&[u16]>,
        start: i32,
        cy: f32,
    ) -> bool {
        use std::arch::x86_64::*;
        let dab = &self.shape.dab;
        let one = _mm256_set1_epi32(ONE as i32);
        let last = (profile.len() - 1) as i32;
        let offsets = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
        let mut hits = _mm256_setzero_si256();
        for (block, pixels) in row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let offset = block * 8;
            let x = _mm256_add_epi32(_mm256_set1_epi32(start + offset as i32), offsets);
            let cx = _mm256_sub_ps(
                _mm256_add_ps(_mm256_cvtepi32_ps(x), _mm256_set1_ps(0.5)),
                _mm256_set1_ps(self.p.x),
            );
            let d2 = _mm256_add_ps(_mm256_mul_ps(cx, cx), _mm256_set1_ps(cy * cy));
            let flat = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, _mm256_set1_ps(self.flat_r2));
            // SAFETY: a block contains exactly 8 u16s, including the
            // optional hard mask block at the same offset. Gather indices
            // are clamped to the last profile entry and u is nonnegative.
            unsafe {
                let old = _mm256_cvtepu16_epi32(_mm_loadu_si128(pixels.as_ptr().cast()));
                let uncovered = _mm256_cmpgt_epi32(one, old);
                let alpha = if _mm256_movemask_ps(flat) == 255 {
                    if self.flat_cov > 0.0 {
                        hits = _mm256_or_si256(hits, uncovered);
                    }
                    _mm256_set1_epi32(self.flat_a as i32)
                } else {
                    let dist = _mm256_min_ps(_mm256_sqrt_ps(d2), _mm256_set1_ps(dab.outer()));
                    let u = _mm256_max_ps(
                        _mm256_sub_ps(dist, _mm256_set1_ps(dab.inner)),
                        _mm256_setzero_ps(),
                    );
                    let idx = _mm256_div_ps(
                        _mm256_mul_ps(u, _mm256_set1_ps(last as f32 + 0.001)),
                        _mm256_set1_ps(dab.edge),
                    );
                    let idx = _mm256_min_epi32(_mm256_cvttps_epi32(idx), _mm256_set1_epi32(last));
                    let mut cov = _mm256_i32gather_ps::<4>(profile.as_ptr(), idx);
                    if let Some(m) = limits {
                        let v =
                            _mm256_cvtepu16_epi32(_mm_loadu_si128(m.as_ptr().add(offset).cast()));
                        cov = _mm256_min_ps(
                            cov,
                            _mm256_div_ps(_mm256_cvtepi32_ps(v), _mm256_set1_ps(16384.0)),
                        );
                    }
                    cov = _mm256_blendv_ps(cov, _mm256_set1_ps(self.flat_cov), flat);
                    let positive =
                        _mm256_castps_si256(_mm256_cmp_ps::<_CMP_GT_OQ>(cov, _mm256_setzero_ps()));
                    hits = _mm256_or_si256(hits, _mm256_and_si256(positive, uncovered));
                    let a = _mm256_mul_ps(
                        _mm256_mul_ps(cov, _mm256_set1_ps(self.opacity)),
                        _mm256_set1_ps(ONE as f32),
                    );
                    _mm256_cvttps_epi32(_mm256_add_ps(a, _mm256_set1_ps(0.5)))
                };
                let delta = _mm256_mullo_epi32(_mm256_sub_epi32(one, old), alpha);
                let sum = _mm256_add_epi32(
                    old,
                    _mm256_srli_epi32::<15>(_mm256_add_epi32(
                        delta,
                        _mm256_set1_epi32(ONE as i32 / 2),
                    )),
                );
                let packed = _mm_packus_epi32(
                    _mm256_castsi256_si128(sum),
                    _mm256_extracti128_si256::<1>(sum),
                );
                _mm_storeu_si128(pixels.as_mut_ptr().cast(), packed);
            }
        }
        _mm256_movemask_epi8(hits) != 0
    }
}

impl StrokeBuilder {
    /// Lay the queued dabs into the stroke coverage, in order. Returns the
    /// coverage tiles that were hit, each with the area the dabs reached
    /// (tile pixels, inclusive: x0, y0, x1, y1).
    pub(super) fn flush_dabs(&mut self) -> impl Iterator<Item = (TileKey, Area)> + use<> {
        // Most input events only touch one tile. Track the first rectangle
        // inline and only allocate a map when another tile is actually hit.
        let mut first = None;
        let mut others = HashMap::new();
        // Fine strokes often put several consecutive dabs in the same
        // tile. Keep its coverage here until we cross a tile boundary.
        // The hard mask is separate and remains readable throughout.
        let mut active = None;
        let mut tile = None;
        for d in self.queued.drain(..) {
            for ty in d.y0.div_euclid(TILE_I32)..=d.y1.div_euclid(TILE_I32) {
                for tx in d.x0.div_euclid(TILE_I32)..=d.x1.div_euclid(TILE_I32) {
                    let key = (tx, ty);
                    if active != Some(key) {
                        if let (Some(previous), Some(values)) = (active, tile.take()) {
                            self.mask.tiles.insert(previous, values);
                        }
                        tile = self.mask.tiles.remove(&key);
                        active = Some(key);
                    }
                    if d.paint_tile(key, &mut tile, &self.hard_mask) {
                        let (bx, by) = (tx * TILE_I32, ty * TILE_I32);
                        let a = [
                            (d.x0 - bx).max(0) as usize,
                            (d.y0 - by).max(0) as usize,
                            (d.x1 - bx).min(TILE_I32 - 1) as usize,
                            (d.y1 - by).min(TILE_I32 - 1) as usize,
                        ];
                        let (first_key, first_area) = first.get_or_insert((key, a));
                        let area = if *first_key == key {
                            first_area
                        } else {
                            others.entry(key).or_insert(a)
                        };
                        area[0] = area[0].min(a[0]);
                        area[1] = area[1].min(a[1]);
                        area[2] = area[2].max(a[2]);
                        area[3] = area[3].max(a[3]);
                    }
                }
            }
        }
        if let (Some(key), Some(values)) = (active, tile) {
            self.mask.tiles.insert(key, values);
        }
        // Reuse the small queue between input events, but release the
        // allocation after a long jump or a large symmetry fan-out.
        if self.queued.capacity() * size_of::<Placed>() > 64 * 1024 {
            self.queued = Vec::new();
        }
        first.into_iter().chain(others)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{paint, pt};
    use super::*;

    impl Placed {
        pub(in crate::stroke) fn reference_paint_tile(
            &self,
            key: TileKey,
            tile: &mut Option<Box<[u16]>>,
            hard_mask: &MaskMap,
        ) -> bool {
            let masked = self.shape.mask().is_some();
            let mask = hard_mask.tiles.get(&key);
            let p = self.p;
            let (tx, ty) = key;
            let (ya, yb) = (
                (ty * TILE_I32).max(self.y0),
                (ty * TILE_I32 + TILE_I32 - 1).min(self.y1),
            );
            let (xa, xb) = (
                (tx * TILE_I32).max(self.x0),
                (tx * TILE_I32 + TILE_I32 - 1).min(self.x1),
            );
            let mut hit = false;
            for y in ya..=yb {
                let cy = y as f32 + 0.5 - p.y;
                let (mut ra, mut rb) = (xa, xb);
                if self.round {
                    let w2 = self.reach * self.reach - cy * cy;
                    if w2 < 0.0 {
                        continue;
                    }
                    let w = w2.sqrt() + 1.0;
                    ra = ra.max((p.x - 0.5 - w).floor() as i32);
                    rb = rb.min((p.x - 0.5 + w).ceil() as i32);
                }
                let row = ((y - ty * TILE_I32) * TILE_I32 - tx * TILE_I32) as isize;
                for x in ra..=rb {
                    let i = (row + x as isize) as usize;
                    let old = tile.as_ref().map_or(0, |t| t[i] as u32);
                    if old >= self.cap {
                        continue; // already fully covered — nothing changes
                    }
                    // Pixel centers are at (x + 0.5, y + 0.5).
                    let cx = x as f32 + 0.5 - p.x;
                    let d2 = cx * cx + cy * cy;
                    let a = if d2 < self.flat_r2 && self.grain.is_none() {
                        if self.flat_cov <= 0.0 {
                            continue;
                        }
                        self.flat_a
                    } else if let Some(g) = self.grain.as_ref().filter(|g| g.soft_blot()) {
                        // Neighbours in this tile index its mask directly; only
                        // those across a seam look up the neighbouring tile.
                        let mask_at = |mx: i32, my: i32| {
                            let (lx, ly) = (mx - tx * TILE_I32, my - ty * TILE_I32);
                            let v = if (0..TILE_I32).contains(&lx) && (0..TILE_I32).contains(&ly) {
                                mask.map_or(0, |t| t[(ly * TILE_I32 + lx) as usize])
                            } else {
                                hard_mask
                                    .tiles
                                    .get(&tile_key(mx, my))
                                    .map_or(0, |t| t[index_of(mx, my)])
                            };
                            v as f32 / 16384.0
                        };
                        let cov = super::shape::soft_blot(g, (p.x, p.y), x, y, |gx, gy, ex, ey| {
                            let e2 = ex * ex + ey * ey;
                            let c = if e2 < self.flat_r2 {
                                self.flat_cov
                            } else {
                                self.shape.coverage_at(ex, ey, e2)
                            };
                            if masked { c.min(mask_at(gx, gy)) } else { c }
                        });
                        if cov <= 0.0 {
                            continue;
                        }
                        (cov * self.opacity * ONE as f32 + 0.5) as u32
                    } else {
                        let mut cov = if d2 < self.flat_r2 {
                            self.flat_cov
                        } else {
                            let mut cov = self.shape.coverage_at(cx, cy, d2);
                            if masked {
                                // never above the stroke mask (in 1/16384)
                                let m = mask.map_or(0, |t| t[i]) as f32 / 16384.0;
                                cov = cov.min(m);
                            }
                            cov
                        };
                        if let Some(g) = &self.grain {
                            cov = g.apply(cov, x, y);
                        }
                        if cov <= 0.0 {
                            continue;
                        }
                        (cov * self.opacity * ONE as f32 + 0.5) as u32
                    };
                    hit = true;
                    let t = tile.get_or_insert_with(new_mask_tile);
                    // Uncapped dabs accumulate coverage with plain "over" compositing.
                    let sum = if self.cap < ONE || self.shape.binary.is_some() {
                        // binary: the density, never more (and never less)
                        self.cap.max(old)
                    } else {
                        old + ((ONE - old) * a + ONE / 2) / ONE
                    };
                    t[i] = sum.min(ONE) as u16;
                }
            }
            hit
        }
    }

    #[test]
    fn queued_dabs_revisit_tiles_without_losing_coverage_or_bounds() {
        let make = || {
            StrokeBuilder::new(
                BrushParams {
                    size: 5.0,
                    ..ToolKind::Pencil.preset()
                },
                520,
                260,
            )
            .unwrap()
        };
        let (mut batch, mut single) = (make(), make());
        for xs in [&[24., 25., 26.][..], &[25., 257., 512., 268., 255., 24.]] {
            let mut expected = HashMap::<TileKey, Area>::new();
            for &x in xs {
                let p = pt(x, if x == 268. { 256. } else { 100. });
                batch.dab(p);
                single.dab(p);
                for (key, a) in single.flush_dabs() {
                    let prev = expected.entry(key).or_insert(a);
                    for i in 0..2 {
                        prev[i] = prev[i].min(a[i]);
                        prev[i + 2] = prev[i + 2].max(a[i + 2]);
                    }
                }
            }
            let hits: Vec<_> = batch.flush_dabs().collect();
            assert_eq!(hits.len(), expected.len());
            assert_eq!(hits.into_iter().collect::<HashMap<_, _>>(), expected);
            assert!(batch.mask.tiles == single.mask.tiles);
            assert!(batch.flush_dabs().next().is_none());
        }
        batch.queued.reserve(4096);
        batch.dab(pt(19., 100.));
        let _ = batch.flush_dabs();
        assert_eq!(batch.queued.capacity(), 0);
    }

    #[test]
    fn round_tile_matches_reference_at_saturation_and_tangents() {
        for size in [16.0, 20.0, 150.0, 500.0, 1000.0] {
            for hardness in [0.0, 0.85, 1.0] {
                let builder = StrokeBuilder::new(
                    BrushParams {
                        size,
                        hardness,
                        ..ToolKind::Pencil.preset()
                    },
                    513,
                    513,
                )
                .unwrap();
                for opacity in [0.0, 0.00001, 0.7, 1.0] {
                    let shape = Shape::new(builder.sai_dab(1.0, size), opacity);
                    // The origin of the second tile lies on or near the circle.
                    for offset in [-0.5, 0.0, 0.5] {
                        let p = pt(256.5 - shape.outer() + offset, 256.5);
                        let d = Placed::new(p, shape.clone(), builder.clip, None, 1.0).unwrap();
                        let mut hard = MaskMap::default();
                        add_to_hard_mask(&mut hard, p.x, p.y, &shape, builder.clip);
                        for (key, fill) in [
                            ((1, 1), None),
                            ((0, 0), Some(ONE as u16)),
                            ((0, 1), Some(ONE as u16 - 1)),
                        ] {
                            let mut actual = fill.map(|v| vec![v; TILE * TILE].into_boxed_slice());
                            let mut expected = actual.clone();
                            let hit = d.paint_tile(key, &mut actual, &hard);
                            let expected_hit = d.reference_paint_tile(key, &mut expected, &hard);
                            assert_eq!(hit, expected_hit);
                            assert!(
                                actual == expected,
                                "size {size} opacity {opacity} at {key:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn soft_blot_preserves_coverage_across_tile_seam() {
        let render = |cx| {
            let brush = BrushParams {
                size: 24.0,
                hardness: 1.0,
                ..ToolKind::Pencil.preset()
            };
            let mut builder = StrokeBuilder::new(brush, 320, 64).unwrap();
            let p = pt(cx, 32.5);
            let shape = Shape::new(builder.sai_dab(1.0, 24.0), 1.0);
            assert!(shape.mask().is_some());
            add_to_hard_mask(&mut builder.hard_mask, p.x, p.y, &shape, builder.clip);
            let grain = DabGrain::flat_blot(0, [0.0, 1.0, 0.0], true);
            builder
                .queued
                .push(Placed::new(p, shape, builder.clip, Some(grain), 1.0).unwrap());
            let _ = builder.flush_dabs();
            builder.mask
        };
        let local = render(116.25);
        let crossing = render(244.25);
        for y in 18..47 {
            let coverage = |m: &MaskMap, x| m.tiles[&tile_key(x, y)][index_of(x, y)];
            assert_eq!(
                coverage(&crossing, 255),
                coverage(&local, 127),
                "seam x=255 y={y}"
            );
        }
    }

    #[test]
    fn independent_pressure_settings_change_stroke_width_and_opacity() {
        let stroke = |size, density| {
            let mut b = BrushParams {
                size: 30.0,
                density: 0.75,
                size_by_pressure: true,
                density_by_pressure: true,
                min_size: 0.0,
                min_density: 0.0,
                ..ToolKind::Pencil.preset()
            };
            b.details.size_sensitivity = size;
            b.details.density_sensitivity = density;
            let mut layer = Layer::new(1, "pressure");
            let point = |x| StrokePoint {
                x,
                y: 32.5,
                pressure: 0.5,
                tip_angle: None,
            };
            paint(&mut layer, &b, &[point(8.0), point(64.0)], 72, 64);
            let width = (0..64).filter(|&y| layer.pixel(36, y)[3] > 0.01).count();
            (width, layer.pixel(36, 32)[3])
        };
        let widths = [50, 100, 160].map(|s| stroke(s, 100).0);
        let alphas = [50, 100, 160].map(|s| stroke(100, s).1);
        assert!(widths[0] < widths[1] && widths[1] < widths[2], "{widths:?}");
        assert!(alphas[0] < alphas[1] && alphas[1] < alphas[2], "{alphas:?}");
    }

    #[test]
    fn single_dab_is_round_and_faint() {
        let brush = BrushParams {
            size: 20.0,
            ..Default::default()
        };
        let mut layer = Layer::new(1, "t");
        paint(&mut layer, &brush, &[pt(50.0, 50.0)], 100, 100);
        // SAI solves the dab opacity for dabs overlapping along a line, so
        // a lone dab is faint (about 0.37 here) — but flat and round.
        let a = layer.pixel(49, 49)[3];
        assert!(a > 0.3 && a < 0.45, "{a}");
        assert_eq!(layer.pixel(49, 42)[3], a); // inside radius 10
        assert_eq!(layer.pixel(42, 49)[3], a);
        assert_eq!(layer.pixel(49, 62)[3], 0.0); // outside
        assert_eq!(layer.pixel(62, 49)[3], 0.0);
        // along a line the dabs add up to the full density
        let mut line = Layer::new(2, "l");
        paint(
            &mut line,
            &brush,
            &[pt(10.0, 50.0), pt(90.0, 50.0)],
            100,
            100,
        );
        // (SAI's target density is 0.999 plus a little, not exactly 1)
        assert!(line.pixel(50, 49)[3] > 0.999);
        assert!(line.pixel(50, 42)[3] > 0.99);
        assert_eq!(line.pixel(50, 62)[3], 0.0);
    }

    #[test]
    fn going_back_and_forth_in_one_stroke_darkens() {
        // As in SAI 2 (2024): one pass reaches the density, and every
        // further pass within the same stroke composites over it again.
        let brush = BrushParams {
            size: 10.0,
            density: 0.5,
            ..Default::default()
        };
        let mut once = Layer::new(1, "t");
        paint(
            &mut once,
            &brush,
            &[pt(10.0, 10.5), pt(90.0, 10.5)],
            100,
            100,
        );
        let a1 = once.pixel(50, 10)[3];
        assert!(a1 <= 0.5 + 1e-4 && a1 > 0.45, "one pass: alpha {a1}");

        let mut thrice = Layer::new(1, "t");
        let pts = [
            pt(10.0, 10.5),
            pt(90.0, 10.5),
            pt(10.0, 10.5),
            pt(90.0, 10.5),
        ];
        paint(&mut thrice, &brush, &pts, 100, 100);
        let a3 = thrice.pixel(50, 10)[3];
        // three passes: about 1 - (1 - 0.5)^3 = 0.875
        let want = 1.0 - (1.0 - a1).powi(3);
        assert!(
            (a3 - want).abs() < 0.03,
            "three passes: alpha {a3}, want ~{want}"
        );
    }
}
