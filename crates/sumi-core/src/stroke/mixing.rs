//! Mixing batches, canvas sampling, and watercolor blur.

use super::*;
use crate::tile::Px16;

#[derive(Default)]
pub(super) struct Buffers {
    rows: Vec<Rows>,
    #[cfg(test)]
    seen: Vec<bool>,
    spans: Vec<(i32, i32, i32)>,
    keep: KeepOpacity,
    #[cfg(test)]
    reference: bool,
}

/// SAI 2's 保持不透明度 (`keepaf`) keeps a premultiplied RGBA sample and an
/// opacity threshold per dab chain, both in units of 1/16384. Brush, water
/// and marker start with a zero sample and a threshold of 128 in those units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct KeepOpacity {
    rgba: [f32; 4],
    threshold: f32,
}

impl Default for KeepOpacity {
    fn default() -> Self {
        KeepOpacity {
            rgba: [0.0; 4],
            threshold: 128.0 / 16384.0,
        }
    }
}

impl KeepOpacity {
    /// When sampling a color layer at any mip level, count the stored sample
    /// in place of a pixel whose 14-bit opacity is at or below the threshold.
    fn sample(&self, px: Px) -> Px {
        if px[3] <= self.threshold {
            self.rgba
        } else {
            px
        }
    }

    /// Store the average premultiplied sample rounded to 1/16384. Three
    /// quarters of its rounded opacity A14, rounded down to a whole 1/16384,
    /// become the next threshold. Nothing changes when no pixel was sampled.
    fn update(&mut self, s: &Sample) {
        if s.count == 0 {
            return;
        }
        let n = f64::from(s.count);
        let q14 = |v: f64| (v / n * 16384.0 + 0.5).floor().max(0.0) as u32;
        let c = s.sum.map(q14);
        self.rgba = c.map(|v| v as f32 / 16384.0);
        // Samples are averages of stored pixels (at most 0xffff / 0x8000, just
        // under 2) and of earlier stored samples, so A14 stays at or below
        // 32768 and three times it cannot overflow.
        self.threshold = (c[3] * 3 / 4) as f32 / 16384.0;
    }
}

impl StrokeBuilder {
    /// Paint the pending dabs of a mixing tool onto the working tiles, in
    /// batches ([`crate::mix`]). While the pen is down (`finish == false`)
    /// an incomplete batch waits.
    pub(super) fn paint_mixed(&mut self, layer: &Layer, finish: bool) {
        #[cfg(test)]
        if self.chains[0].mix_buffers.reference {
            return self.reference_paint_mixed(layer, finish);
        }
        let Some(mix) = self.mix else {
            return;
        };
        let softness = 1.0 - self.brush.hardness.clamp(0.0, 1.0);
        let rgb = self.brush.color.0;
        let clip = self.clip;
        let sel = self.selection.as_deref();
        // Keep the `keepaf` sample only when the layer's transparency is unlocked.
        let keep_opacity =
            self.brush.details.keep_opacity && self.brush.tool.mixes() && !layer.props.locks.alpha;
        let mut canvas = Canvas {
            base: layer,
            tiles: &mut self.tiles,
        };
        for chain in &mut self.chains {
            let Buffers {
                rows, spans, keep, ..
            } = &mut chain.mix_buffers;
            let mixer = chain.mixer.get_or_insert_with(|| Mixer::new(mix, rgb));
            let mut consumed = 0;
            loop {
                let want = batch_dabs(softness).min(mixer.batch + 2);
                let remaining = chain.pending.len() - consumed;
                if remaining == 0 || (!finish && remaining < want) {
                    break;
                }
                let n = mixer.next_batch(softness).min(remaining);
                let batch = &chain.pending[consumed..consumed + n];
                consumed += n;
                let mask = &self.hard_mask;
                // every dab's coverage once, for sampling and for laying
                if rows.len() < batch.len() {
                    rows.resize_with(batch.len(), Rows::default);
                }
                for (r, d) in rows.iter_mut().zip(batch) {
                    r.fill(d, mask, clip);
                }
                let rows = &rows[..batch.len()];
                // Average canvas color under the batch, over every pixel it
                // touches (each pixel once).
                let sample = sample_rows(&canvas, rows, spans, keep_opacity.then_some(&*keep));
                if keep_opacity {
                    if rows.iter().all(|r| !r.has_rows) {
                        // A dab outside the layer resets the stored sample.
                        *keep = KeepOpacity::default();
                    } else {
                        keep.update(&sample);
                    }
                }
                let paint = mixer.paint(sample, n, batch[0].pressure);
                if mix.blur {
                    let size = self.brush.diameter_at(batch[0].pressure);
                    water_blur(
                        &mut canvas,
                        batch,
                        rows,
                        size,
                        sel,
                        &mut self.dirty,
                        self.water.get_or_insert_default(),
                    );
                }
                let marker = mix.marker.then(|| rgb.map(|c| c as f64 / 255.0));
                // Watercolor at or below its blur pressure only blurs — it lays
                // no paint (checked against the live SAI: strokes at 0.5 and 0.3
                // went from 12.9 and 8.9 to 2.1 and 1.4 levels off).
                let only_blur = mix.blur
                    && mix.blend_by_pressure
                    && crate::brush::pressure_curve(batch[0].pressure, mix.blend_sensitivity)
                        <= mix.blur_pressure + 1e-6;
                if !only_blur {
                    lay_rows(
                        &mut canvas,
                        batch,
                        rows,
                        paint,
                        marker,
                        sel,
                        &mut self.dirty,
                    );
                }
            }
            // Keep an incomplete batch, moving it only once per push. Draining
            // each tiny bristle batch repeatedly shifted all following dabs.
            chain.pending.drain(..consumed);
        }
    }
}

/// Sample the union of positive runs. All stored samples and the keep-opacity
/// substitute are exact multiples of 2^-15. Even u32::MAX samples of 65535
/// fit in 48 bits, so every intermediate sum is exactly representable in f64.
fn sample_rows(
    canvas: &Canvas<'_>,
    rows: &[Rows],
    spans: &mut Vec<(i32, i32, i32)>,
    keep: Option<&KeepOpacity>,
) -> Sample {
    spans.clear();
    let append = |spans: &mut Vec<_>, tail: &[(i32, i32, i32, usize)]| {
        spans.extend(tail.iter().map(|&(y, a, b, _)| (y, a, b)));
    };
    match rows {
        [one, two] => {
            // Each dab already produced ordered scanlines. Merge the usual
            // two streams without sorting all tuft rows for every batch.
            let (mut a, mut b) = (one.rows.as_slice(), two.rows.as_slice());
            while let (Some(first), Some(second)) = (a.first(), b.first()) {
                if first > second {
                    std::mem::swap(&mut a, &mut b);
                }
                let (y, x, end, _) = a[0];
                spans.push((y, x, end));
                a = &a[1..];
            }
            append(spans, a);
            append(spans, b);
        }
        [one] => append(spans, &one.rows),
        _ => {
            for r in rows {
                append(spans, &r.rows);
            }
            spans.sort_unstable();
        }
    }
    let mut result = Sample::default();
    let mut cache = [(None, None); 4];
    let mut pending = spans.iter().copied().peekable();
    while let Some((y, mut x, mut end)) = pending.next() {
        while let Some(&(ny, nx, ne)) = pending.peek() {
            if ny != y || nx > end + 1 {
                break;
            }
            end = end.max(ne);
            pending.next();
        }
        result.count += (end - x + 1) as u32;
        while x <= end {
            let key = tile_key(x, y);
            let n = (end - x + 1).min(TILE_I32 - x.rem_euclid(TILE_I32)) as usize;
            let slot = ((key.0 & 1) | ((key.1 & 1) << 1)) as usize;
            let entry = &mut cache[slot];
            if entry.0 != Some(key) {
                *entry = (Some(key), canvas.tile(key));
            }
            if let Some(tile) = entry.1 {
                let line = &tile.raw()[index_of(x, y)..][..n];
                if let Some(k) = keep {
                    for &px in line {
                        for (acc, v) in result.sum.iter_mut().zip(k.sample(expand(px))) {
                            *acc += f64::from(v);
                        }
                    }
                } else {
                    let mut sum = [0u32; 4];
                    for px in line {
                        for c in 0..4 {
                            sum[c] += u32::from(px[c]);
                        }
                    }
                    for (acc, v) in result.sum.iter_mut().zip(sum) {
                        *acc += f64::from(v) / f64::from(ONE);
                    }
                }
            } else if let Some(k) = keep {
                for (acc, v) in result.sum.iter_mut().zip(k.sample([0.0; 4])) {
                    *acc += f64::from(v) * n as f64;
                }
            }
            x += n as i32;
        }
    }
    result
}

/// The layer as a mixing stroke sees it: its own working tiles over the
/// untouched layer.
pub(super) struct Canvas<'a> {
    pub(super) base: &'a Layer,
    pub(super) tiles: &'a mut HashMap<TileKey, Tile>,
}

impl Canvas<'_> {
    fn tile(&self, key: TileKey) -> Option<&Tile> {
        self.tiles.get(&key).or_else(|| self.base.tiles.get(&key))
    }

    pub(super) fn pixel(&self, x: i32, y: i32) -> Px {
        self.tile(tile_key(x, y))
            .map_or([0.0; 4], |t| t.at(index_of(x, y)))
    }

    /// The working copy of a tile, made on first write.
    pub(super) fn tile_mut(&mut self, key: TileKey) -> &mut Tile {
        let base = self.base;
        self.tiles.entry(key).or_insert_with(|| {
            base.tiles
                .get(&key)
                .cloned()
                .unwrap_or_else(Tile::transparent)
        })
    }
}

/// A batch of dabs lays paint `paint`, dab after dab, each limited by the
/// selection `sel`.
#[allow(clippy::too_many_arguments, reason = "internal helper of paint_mixed")]
pub(super) fn lay_batch(
    canvas: &mut Canvas<'_>,
    batch: &[Pending],
    mask: &MaskMap,
    paint: [f64; 4],
    marker: Option<[f64; 3]>,
    clip: (i32, i32),
    sel: Option<&Mask>,
    changed: &mut HashSet<TileKey>,
) {
    let rows: Vec<Rows> = batch
        .iter()
        .map(|d| {
            let mut r = Rows::default();
            r.fill(d, mask, clip);
            r
        })
        .collect();
    lay_rows(canvas, batch, &rows, paint, marker, sel, changed);
}

/// [`lay_batch`] with every dab's rows already worked out.
fn lay_rows(
    canvas: &mut Canvas<'_>,
    batch: &[Pending],
    rows: &[Rows],
    paint: [f64; 4],
    marker: Option<[f64; 3]>,
    sel: Option<&Mask>,
    changed: &mut HashSet<TileKey>,
) {
    let keep = canvas.base.props.locks.alpha;
    for (d, r) in batch.iter().zip(rows) {
        let opacity = d.shape.opacity
            * if marker.is_some() {
                MARKER_DAB_SCALE
            } else {
                1.0
            };
        let [x0, y0, x1, y1] = r.bounds;
        // Pixels of one dab are independent. Visit them tile by tile so each
        // tile/selection lookup and copy-on-write check is shared by its rows.
        // Dab order (including overlapping tufts) is unchanged.
        for ty in y0.div_euclid(TILE_I32)..=y1.div_euclid(TILE_I32) {
            for tx in x0.div_euclid(TILE_I32)..=x1.div_euclid(TILE_I32) {
                let key = (tx, ty);
                let st = sel.and_then(|s| s.limit_tile(key));
                let selected = |i: usize| st.map_or(1.0, |t| t[i]);
                let parts = r.parts(key);
                let hit = match st {
                    None => parts.clone().next().is_some(),
                    Some(s) => parts
                        .clone()
                        .any(|(row, part)| s[row..row + part.len()].iter().any(|&v| v > 0.0)),
                };
                if !hit {
                    continue;
                }
                changed.insert(key);
                let raw = canvas.tile_mut(key).raw_mut();
                #[cfg(target_arch = "x86_64")]
                if st.is_none() && !keep && std::is_x86_feature_detected!("avx2") {
                    // SAFETY: this processor supports AVX2.
                    unsafe {
                        match marker {
                            Some(brush) => wide::marker_tile(raw, parts, paint, opacity, brush),
                            None => wide::paint_tile(raw, parts, paint, opacity),
                        }
                    }
                    continue;
                }
                for (row, part) in parts {
                    for (k, &cov) in part.iter().enumerate() {
                        let cov = limit(cov, selected(row + k));
                        if cov <= 0.0 {
                            continue;
                        }
                        let i = row + k;
                        let a = (cov * opacity) as f64;
                        let px = expand(raw[i]);
                        let new = match marker {
                            Some(brush) => lay_marker(px, paint, brush, a),
                            None => lay(px, paint, a),
                        };
                        raw[i] = if keep {
                            quantize(keep_alpha(px, expand(new)))
                        } else {
                            new
                        };
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct WaterBuffers {
    blur: crate::mix::BlurScratch,
    weight: Vec<f64>,
    level: Vec<[f64; 4]>,
    horizontal: Vec<[f64; 4]>,
    columns: Vec<(usize, f64)>,
}

fn reduce_cells<const K: usize>(src: &[Px16], dst: &mut [[f64; 4]], scale: f64) {
    for (i, out) in dst.iter_mut().enumerate() {
        // At most 8 × 8 unsigned 16-bit values per channel, exact in u32.
        let mut sum = [0u32; 4];
        for dy in 0..K {
            for px in &src[dy * TILE + i * K..][..K] {
                for c in 0..4 {
                    sum[c] += u32::from(px[c]);
                }
            }
        }
        *out = sum.map(|v| f64::from(v) * scale);
    }
}

/// Watercolor: pixels under the batch move towards the blurred layer by the
/// share the dabs add up to.
fn water_blur(
    canvas: &mut Canvas<'_>,
    batch: &[Pending],
    rows: &[Rows],
    size: f32,
    sel: Option<&Mask>,
    changed: &mut HashSet<TileKey>,
    scratch: &mut WaterBuffers,
) {
    let keep = canvas.base.props.locks.alpha;
    let (level, r1, r2) = water_blur_level(size);
    let k = 1i32 << level;
    // Blur share of each pixel: the batch's dabs composite "over".
    // Zero share produces no blur write. Compute the exact bounds once per row.
    // Missing/outside runs have zero weight. Bound the scratch area by
    // actual covered pixels, especially for a wide tip at the canvas edge.
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(y, a, b, _) in rows.iter().flat_map(|r| &r.rows) {
        (x0, y0, x1, y1) = (x0.min(a), y0.min(y), x1.max(b), y1.max(y));
    }
    if x0 > x1 {
        return;
    }
    let grid = Grid {
        x0,
        y0,
        w: (x1 - x0 + 1) as usize,
        h: (y1 - y0 + 1) as usize,
    };
    let weight = &mut scratch.weight;
    weight.clear();
    weight.resize(grid.w * grid.h, 0.0);
    for (d, rows) in batch.iter().zip(rows) {
        let o = d.shape.opacity;
        rows.each(|y, a, b, covs| {
            debug_assert!(b <= x1);
            let first = grid.index(a, y);
            for (w, &cov) in weight[first..].iter_mut().zip(covs) {
                *w = w.max(0.0);
                *w += (1.0 - *w) * (cov * o) as f64;
            }
        });
    }
    // A copy in level pixels (one level pixel = a k×k square of the layer,
    // grid from the canvas origin), with room for the blur radius and the
    // bilinear lookup back.
    let m = (r1 + r2) as i32 + 2;
    let (lx0, ly0) = (x0.div_euclid(k) - m, y0.div_euclid(k) - m);
    let (lx1, ly1) = (x1.div_euclid(k) + m, y1.div_euclid(k) + m);
    let (w, h) = ((lx1 - lx0 + 1) as usize, (ly1 - ly0 + 1) as usize);
    // from summed stored channels to 0..=1 averages
    let scale = 1.0 / ((k * k) as f64 * f64::from(crate::tile::ONE));
    // The copy, just over the region the batch needs: each level pixel is
    // the average of its k×k square, which lies inside one tile (k divides
    // the tile size). Sums of integers are exact, so this equals reducing
    // whole tiles; it only reads the pixels it needs.
    let buf = &mut scratch.level;
    buf.resize(w * h, [0.0; 4]);
    // Fetch a tile once per run of adjacent level cells, including empty runs.
    for (j, line) in buf.chunks_exact_mut(w).enumerate() {
        let fy = (ly0 + j as i32) * k;
        let mut i = 0;
        while i < w {
            let fx = (lx0 + i as i32) * k;
            let ox = fx.rem_euclid(TILE_I32) as usize;
            let n = (w - i).min((TILE - ox) / k as usize);
            let out = &mut line[i..i + n];
            if let Some(tile) = canvas.tile(tile_key(fx, fy)) {
                let row = &tile.raw()[index_of(fx, fy)..];
                match k {
                    1 => {
                        for (dst, px) in out.iter_mut().zip(row) {
                            *dst = px.map(|v| f64::from(v) * scale);
                        }
                    }
                    2 => reduce_cells::<2>(row, out, scale),
                    4 => reduce_cells::<4>(row, out, scale),
                    8 => reduce_cells::<8>(row, out, scale),
                    _ => unreachable!(),
                }
            } else {
                out.fill([0.0; 4]);
            }
            i += n;
        }
    }
    scratch.blur.apply(buf, w, &[r1, r2]);
    // The blurred value at a layer pixel: at level 0 the copy pixel itself,
    // above that bilinear between level-pixel centers.
    // Adjacent output rows interpolate the same horizontal pair. Store that
    // first lerp once per level row, with the original subtract/multiply/add.
    let width = (x1 - x0 + 1) as usize;
    let horizontal = &mut scratch.horizontal;
    let columns = &mut scratch.columns;
    let mut previous = None;
    if k != 1 {
        horizontal.resize(2 * width, [0.0; 4]);
        columns.clear();
        columns.extend((x0..=x1).map(|x| {
            let u = (x as f64 + 0.5) / k as f64 - 0.5 - lx0 as f64;
            (u.floor() as usize, u - u.floor())
        }));
    }
    for y in y0..=y1 {
        let v = (y as f64 + 0.5) / k as f64 - 0.5 - ly0 as f64;
        let j = v.floor() as usize;
        let fv = v - v.floor();
        let (top, bottom) = if k == 1 {
            let offset = j * w + (x0 - lx0) as usize;
            (&buf[offset..][..width], &buf[offset..][..width])
        } else {
            // Two level rows suffice. When y crosses a level boundary the old
            // bottom is already the new top, including its exact f64 rounding.
            if previous != Some(j) {
                let first = if previous.is_some() { j + 1 } else { j };
                for row in first..=j + 1 {
                    let input = &buf[row * w..][..w];
                    let output = &mut horizontal[(row % 2) * width..][..width];
                    for (dst, &(i, fu)) in output.iter_mut().zip(columns.iter()) {
                        let (a, b) = (input[i], input[i + 1]);
                        *dst = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * fu);
                    }
                }
                previous = Some(j);
            }
            (
                &horizontal[(j % 2) * width..][..width],
                &horizontal[((j + 1) % 2) * width..][..width],
            )
        };
        let mut x = x0;
        while x <= x1 {
            let end = x1.min((x.div_euclid(TILE_I32) + 1) * TILE_I32 - 1);
            let key = tile_key(x, y);
            let st = sel.and_then(|s| s.limit_tile(key));
            let share = |xx: i32| {
                let a = weight[grid.index(xx, y)];
                st.map_or(a, |t| a * f64::from(t[index_of(xx, y)]))
            };
            let any = (x..=end).any(|xx| share(xx) > 0.0);
            if any {
                changed.insert(key);
                let raw = canvas.tile_mut(key).raw_mut();
                let i = index_of(x, y);
                let len = (end - x + 1) as usize;
                let col = (x - x0) as usize;
                let weights = &weight[grid.index(x, y)..][..len];
                #[cfg(target_arch = "x86_64")]
                if st.is_none() && !keep && std::is_x86_feature_detected!("avx2") {
                    // SAFETY: runtime feature check; all spans cover these same pixels.
                    unsafe {
                        wide::water(
                            &mut raw[i..i + len],
                            weights,
                            &top[col..],
                            &bottom[col..],
                            fv,
                            k != 1,
                        );
                    }
                    x = end + 1;
                    continue;
                }
                for n in 0..len {
                    let a = st.map_or(weights[n], |t| weights[n] * f64::from(t[i + n]));
                    if a <= 0.0 {
                        continue;
                    }
                    let px = expand(raw[i + n]);
                    let t = top[col + n];
                    let paint = if k == 1 {
                        t
                    } else {
                        std::array::from_fn(|c| t[c] + (bottom[col + n][c] - t[c]) * fv)
                    };
                    let new = lay(px, paint, a);
                    raw[i + n] = if keep {
                        quantize(keep_alpha(px, expand(new)))
                    } else {
                        new
                    };
                }
            }
            x = end + 1;
        }
    }
}

/// The rows of one mixing dab, shared by sampling, blur and laying paint.
#[derive(Default)]
struct Rows {
    // Keep-opacity distinguishes an empty geometric footprint from one whose mask is zero.
    has_rows: bool,
    /// (y, x_from, x_to, start of the row's coverages in `covs`)
    rows: Vec<(i32, i32, i32, usize)>,
    covs: Vec<f32>,
    bounds: [i32; 4],
}

impl Rows {
    /// Work out dab `d`'s rows directly in reusable storage. The hard mask
    /// limits coverage from 20 px, with one lookup per tile span.
    fn fill(&mut self, d: &Pending, mask: &MaskMap, clip: (i32, i32)) {
        self.has_rows = false;
        self.rows.clear();
        self.covs.clear();
        let masked = d.shape.mask().is_some();
        let reach = d.shape.outer() + 1.0;
        let (x0, x1) = (
            ((d.x - reach).floor() as i32).max(0),
            ((d.x + reach).ceil() as i32).min(clip.0 - 1),
        );
        let (y0, y1) = (
            ((d.y - reach).floor() as i32).max(0),
            ((d.y + reach).ceil() as i32).min(clip.1 - 1),
        );
        self.bounds = [x0, y0, x1, y1];
        let round = d.shape.coverage(reach - 1.0) <= 0.0;
        let flat_cov = d.shape.coverage(0.0);
        // inside this circle coverage is constant — no square root
        let flat_r2 = d.shape.flat_r2();
        // The ordinary radial dab has no directional transform or texture.
        // Work out its constant interior as a span; evaluate only the edges.
        let radial = d.grain.is_none()
            && d.shape.binary.is_none()
            && d.shape.stamp.is_none()
            && d.shape.circle.is_none()
            && d.shape.image_axes.is_none();
        let outer = d.shape.dab.outer();
        let finite_support = radial && d.shape.dab.coverage(outer) == 0.0;
        let outside_r2 = (outer.next_up() * outer.next_up()).next_up();
        let mut last_mask = (None, None);
        for y in y0..=y1 {
            let cy = y as f32 + 0.5 - d.y;
            let (mut ra, mut rb) = (x0, x1);
            if round {
                let w2 = reach * reach - cy * cy;
                if w2 < 0.0 {
                    continue;
                }
                let w = w2.sqrt() + 1.0;
                ra = ra.max((d.x - 0.5 - w).floor() as i32);
                rb = rb.min((d.x - 0.5 + w).ceil() as i32);
            }
            if ra > rb {
                continue;
            }
            self.has_rows = true;
            let row_start = self.covs.len();
            if radial {
                let r2 = |x: i32| {
                    let cx = x as f32 + 0.5 - d.x;
                    cx * cx + cy * cy
                };
                if finite_support {
                    // Omit only provably zero pixels in the conservative row box.
                    // Round the squared cutoff outwards to cover sqrt rounding.
                    while ra <= rb && r2(ra) > outside_r2 {
                        ra += 1;
                    }
                    while rb >= ra && r2(rb) > outside_r2 {
                        rb -= 1;
                    }
                    if ra > rb {
                        continue;
                    }
                }
                let begin = self.covs.len();
                self.covs.resize(begin + (rb - ra + 1) as usize, flat_cov);
                let line = &mut self.covs[begin..];
                let edges = |line: &mut [f32], x0: i32| {
                    for (i, v) in line.iter_mut().enumerate() {
                        let dist2 = r2(x0 + i as i32);
                        if dist2 >= flat_r2 {
                            *v = d.shape.dab.coverage(dist2.sqrt());
                        }
                    }
                };
                let half2 = flat_r2 - cy * cy;
                if half2 > 9.0 {
                    let half = half2.sqrt();
                    let left = ((d.x - 0.5 - half).ceil() as i32).clamp(ra, rb);
                    let right = ((d.x - 0.5 + half).floor() as i32).clamp(ra, rb);
                    if left <= right && r2(left) < flat_r2 && r2(right) < flat_r2 {
                        edges(&mut line[..(left - ra) as usize], ra);
                        edges(&mut line[(right - ra + 1) as usize..], right + 1);
                    } else {
                        edges(line, ra);
                    }
                } else {
                    edges(line, ra);
                }
                if masked {
                    let mut x = ra;
                    while x <= rb {
                        let key = tile_key(x, y);
                        if last_mask.0 != Some(key) {
                            last_mask = (Some(key), mask.tiles.get(&key));
                        }
                        let n = (rb - x + 1).min(TILE_I32 - x.rem_euclid(TILE_I32)) as usize;
                        let part = &mut self.covs[begin + (x - ra) as usize..][..n];
                        if let Some(tile) = last_mask.1 {
                            for (v, &m) in part.iter_mut().zip(&tile[index_of(x, y)..]) {
                                *v = v.min(f32::from(m) / 16384.0);
                            }
                        } else {
                            part.fill(0.0);
                        }
                        x += n as i32;
                    }
                }
                if masked {
                    self.record_runs(y, ra, row_start);
                } else {
                    // The untextured radial profile falls monotonically to zero.
                    // Its positive support on this scanline is one interval.
                    let line = &self.covs[row_start..];
                    if let Some(a) = line.iter().position(|&v| v > 0.0) {
                        let b = line.iter().rposition(|&v| v > 0.0).unwrap();
                        self.rows
                            .push((y, ra + a as i32, ra + b as i32, row_start + a));
                    }
                }
                continue;
            }
            let mut x = ra;
            while x <= rb {
                let end = if masked {
                    rb.min((x.div_euclid(TILE_I32) + 1) * TILE_I32 - 1)
                } else {
                    rb
                };
                let mt = if masked {
                    mask.tiles.get(&tile_key(x, y))
                } else {
                    None
                };
                self.covs.extend((x..=end).map(|x| {
                    if let Some(g) = d.grain.as_ref().filter(|g| g.soft_blot()) {
                        return super::shape::soft_blot(g, (d.x, d.y), x, y, |i, j, ex, ey| {
                            let e2 = ex * ex + ey * ey;
                            let c = if e2 < flat_r2 {
                                flat_cov
                            } else {
                                d.shape.coverage_at(ex, ey, e2)
                            };
                            if masked {
                                let m = mask.tiles.get(&tile_key(i, j));
                                c.min(m.map_or(0, |t| t[index_of(i, j)]) as f32 / 16384.0)
                            } else {
                                c
                            }
                        });
                    }
                    let cx = x as f32 + 0.5 - d.x;
                    let d2 = cx * cx + cy * cy;
                    let cov = if d2 < flat_r2 {
                        flat_cov
                    } else {
                        d.shape.coverage_at(cx, cy, d2)
                    };
                    let cov = if masked {
                        cov.min(mt.map_or(0, |t| t[index_of(x, y)]) as f32 / 16384.0)
                    } else {
                        cov
                    };
                    match &d.grain {
                        Some(g) => g.apply(cov, x, y),
                        None => cov,
                    }
                }));
                x = end + 1;
            }
            self.record_runs(y, ra, row_start);
        }
    }

    // Only keep positive runs in the row index. Samples, water weights and
    // tile writes can reuse their endpoints, including holes in textured dabs.
    fn record_runs(&mut self, y: i32, ra: i32, start: usize) {
        let line = &self.covs[start..];
        let mut i = 0;
        while i < line.len() {
            let Some(skip) = line[i..].iter().position(|&v| v > 0.0) else {
                break;
            };
            i += skip;
            let a = i;
            while i < line.len() && line[i] > 0.0 {
                i += 1;
            }
            if i > a {
                self.rows
                    .push((y, ra + a as i32, ra + (i - 1) as i32, start + a));
            }
        }
    }

    fn each(&self, mut f: impl FnMut(i32, i32, i32, &[f32])) {
        for &(y, ra, rb, start) in &self.rows {
            f(y, ra, rb, &self.covs[start..start + (rb - ra + 1) as usize]);
        }
    }

    /// Each row's part in one tile, as (tile pixel index, coverages).
    fn parts(&self, (tx, ty): TileKey) -> impl Iterator<Item = (usize, &[f32])> + Clone {
        let (bx, by) = (tx * TILE_I32, ty * TILE_I32);
        self.rows.iter().filter_map(move |&(y, ra, rb, start)| {
            let a = ra.max(bx);
            let b = rb.min(bx + TILE_I32 - 1);
            if y < by || y >= by + TILE_I32 || a > b {
                return None;
            }
            Some((
                index_of(a, y),
                &self.covs[start + (a - ra) as usize..=start + (b - ra) as usize],
            ))
        })
    }
}

/// A grid over a batch's bounding box: (x0, y0, width, height).
struct Grid {
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
}

impl Grid {
    #[cfg(test)]
    fn new(batch: &[Pending]) -> Self {
        let mut b = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for d in batch {
            let reach = d.shape.outer() + 1.0;
            b.0 = b.0.min((d.x - reach).floor() as i32);
            b.1 = b.1.min((d.y - reach).floor() as i32);
            b.2 = b.2.max((d.x + reach).ceil() as i32);
            b.3 = b.3.max((d.y + reach).ceil() as i32);
        }
        Grid {
            x0: b.0,
            y0: b.1,
            w: (b.2 - b.0 + 1).max(0) as usize,
            h: (b.3 - b.1 + 1).max(0) as usize,
        }
    }

    fn index(&self, x: i32, y: i32) -> usize {
        (y - self.y0) as usize * self.w + (x - self.x0) as usize
    }
}

/// The Marker lays its dabs weaker than other "Ver1" brushes: a factor
/// fitted to the live SAI 2017 (recoloring opaque paint at pressure 0.3 /
/// 0.5 / 0.75 gives 0.66 / 0.84 / 0.954; GrazySAI `docs/16-mixing.md`).
const MARKER_DAB_SCALE: f32 = 0.41;

/// Rounds a channel 0..=1 to SAI's 15-bit storage grid. Previously this
/// integer was divided by ONE into f32, only to be quantized back to the
/// same integer on write. All grid values are exactly representable in f32.
#[inline]
fn q15(v: f64) -> u16 {
    ((v.clamp(0.0, 1.0) * ONE as f64 + 0.5) as u32) as u16
}

/// The Marker, as in SAI: of two results — "recolor with the brush color
/// keeping the pixel's opacity" and the usual "move towards the batch
/// paint" — the more opaque one wins; on a tie, recoloring. So on opaque
/// paint the Marker lays its pure color and does not drag what it picked up,
/// while mixed paint only lands where the canvas was more transparent.
fn lay_marker(px: Px, paint: [f64; 4], brush: [f64; 3], a: f64) -> Px16 {
    let v = px.map(f64::from);
    let mut normal = [0.0f64; 4];
    let mut recolour = [0.0f64; 4];
    for i in 0..4 {
        normal[i] = v[i] + (paint[i] - v[i]) * a;
        let target = if i < 3 { brush[i] * v[3] } else { v[3] };
        recolour[i] = v[i] + (target - v[i]) * a;
    }
    // compared on SAI's scale (0x4000 = 1): differences below its step do
    // not count
    let q14 = |v: f64| (v * 16384.0).round() as i32;
    let out = if q14(recolour[3]) < q14(normal[3]) {
        normal
    } else {
        recolour
    };
    let al = q15(out[3]);
    [
        q15(out[0]).min(al),
        q15(out[1]).min(al),
        q15(out[2]).min(al),
        al,
    ]
}

/// A pixel moves towards paint `paint` (premultiplied, 0..=1) by `a`.
fn lay(px: Px, paint: [f64; 4], a: f64) -> Px16 {
    let mut out = [0.0f64; 4];
    for i in 0..4 {
        let v = px[i] as f64;
        out[i] = v + (paint[i] - v) * a;
    }
    let al = q15(out[3]);
    [
        q15(out[0]).min(al),
        q15(out[1]).min(al),
        q15(out[2]).min(al),
        al,
    ]
}

#[cfg(target_arch = "x86_64")]
mod wide {
    use super::*;
    use std::arch::x86_64::*;

    // One lane per channel. Expansion by 2^-15 is exact in both f32 and f64.
    // Keep the separate f64 operations and quantize after every individual dab.
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn blend(dst: &mut Px16, paint: __m256d, a: f64) {
        // SAFETY: dst is four u16s. Both unaligned accesses are exactly 8 bytes.
        unsafe {
            let packed = _mm_loadl_epi64(dst.as_ptr().cast());
            let v = _mm256_mul_pd(
                _mm256_cvtepi32_pd(_mm_cvtepu16_epi32(packed)),
                _mm256_set1_pd(1.0 / f64::from(ONE)),
            );
            let out = _mm256_add_pd(v, _mm256_mul_pd(_mm256_sub_pd(paint, v), _mm256_set1_pd(a)));
            let bounded =
                _mm256_min_pd(_mm256_max_pd(out, _mm256_setzero_pd()), _mm256_set1_pd(1.0));
            let rounded = _mm256_add_pd(
                _mm256_mul_pd(bounded, _mm256_set1_pd(f64::from(ONE))),
                _mm256_set1_pd(0.5),
            );
            let ints = _mm256_cvttpd_epi32(rounded);
            let q = _mm_packus_epi32(ints, ints);
            _mm_storel_epi64(
                dst.as_mut_ptr().cast(),
                _mm_min_epu16(q, _mm_shufflelo_epi16::<255>(q)),
            );
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn paint_tile<'a>(
        raw: &mut [Px16],
        parts: impl Iterator<Item = (usize, &'a [f32])>,
        paint: [f64; 4],
        opacity: f32,
    ) {
        // SAFETY: paint contains four f64s and the caller checked AVX2.
        let paint = unsafe { _mm256_loadu_pd(paint.as_ptr()) };
        for (row, part) in parts {
            for (px, &cov) in raw[row..].iter_mut().zip(part) {
                // SAFETY: same target feature as this function.
                unsafe { blend(px, paint, f64::from(cov * opacity)) };
            }
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn marker_tile<'a>(
        raw: &mut [Px16],
        parts: impl Iterator<Item = (usize, &'a [f32])>,
        paint: [f64; 4],
        opacity: f32,
        brush: [f64; 3],
    ) {
        // Recolouring preserves alpha. Choose the winning target before
        // blending RGB, and use the same Q15 rounding as an ordinary dab.
        let rgb = _mm256_set_pd(1.0, brush[2], brush[1], brush[0]);
        // SAFETY: paint contains four f64s.
        let normal = unsafe { _mm256_loadu_pd(paint.as_ptr()) };
        for (row, part) in parts {
            for (px, &cov) in raw[row..].iter_mut().zip(part) {
                let a = f64::from(cov * opacity);
                let alpha = f64::from(px[3]) / f64::from(ONE);
                // The first alpha that rounds to a strictly larger Q14
                // value is half a Q14 step above the rounded old alpha.
                let cutoff = (f64::from(px[3].div_ceil(2)) + 0.5) / 16384.0;
                let target = if alpha + (paint[3] - alpha) * a >= cutoff {
                    normal
                } else {
                    _mm256_mul_pd(rgb, _mm256_set1_pd(alpha))
                };
                // SAFETY: blend requires the same target feature.
                unsafe { blend(px, target, a) };
            }
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn water(
        raw: &mut [Px16],
        weights: &[f64],
        top: &[[f64; 4]],
        bottom: &[[f64; 4]],
        fv: f64,
        interpolate: bool,
    ) {
        for (((px, &a), t), b) in raw.iter_mut().zip(weights).zip(top).zip(bottom) {
            if a > 0.0 {
                // SAFETY: both pixels hold four f64s; blend uses the same target feature.
                unsafe {
                    let t = _mm256_loadu_pd(t.as_ptr());
                    let p = if interpolate {
                        _mm256_add_pd(
                            t,
                            _mm256_mul_pd(
                                _mm256_sub_pd(_mm256_loadu_pd(b.as_ptr()), t),
                                _mm256_set1_pd(fv),
                            ),
                        )
                    } else {
                        t
                    };
                    blend(px, p, a);
                }
            }
        }
    }
}
// Frozen scalar paths for the per-push differential test.
#[cfg(test)]
mod reference {
    use super::*;
    use crate::stroke::shape;

    impl StrokeBuilder {
        pub(super) fn reference_paint_mixed(&mut self, layer: &Layer, finish: bool) {
            let Some(mix) = self.mix else {
                return;
            };
            let softness = 1.0 - self.brush.hardness.clamp(0.0, 1.0);
            let rgb = self.brush.color.0;
            let clip = self.clip;
            let sel = self.selection.as_deref();
            // Keep the `keepaf` sample only when the layer's transparency is unlocked.
            let keep_opacity = self.brush.details.keep_opacity
                && self.brush.tool.mixes()
                && !layer.props.locks.alpha;
            let mut canvas = Canvas {
                base: layer,
                tiles: &mut self.tiles,
            };
            for chain in &mut self.chains {
                let Buffers {
                    rows, seen, keep, ..
                } = &mut chain.mix_buffers;
                let mixer = chain.mixer.get_or_insert_with(|| Mixer::new(mix, rgb));
                let mut consumed = 0;
                loop {
                    let want = batch_dabs(softness).min(mixer.batch + 2);
                    let remaining = chain.pending.len() - consumed;
                    if remaining == 0 || (!finish && remaining < want) {
                        break;
                    }
                    let n = mixer.next_batch(softness).min(remaining);
                    let batch = &chain.pending[consumed..consumed + n];
                    consumed += n;
                    let mask = &self.hard_mask;
                    // every dab's coverage once, for sampling and for laying
                    if rows.len() < batch.len() {
                        rows.resize_with(batch.len(), Rows::default);
                    }
                    for (r, d) in rows.iter_mut().zip(batch) {
                        r.reference_fill(d, mask, clip);
                    }
                    let rows = &rows[..batch.len()];
                    // Average canvas color under the batch, over every pixel it
                    // touches (each pixel once).
                    let grid = Grid::new(batch);
                    seen.resize(grid.w * grid.h, false);
                    seen.fill(false);
                    let mut sample = Sample::default();
                    // Sampling cannot reorder the floating-point sums. Cache tile
                    // references instead; four slots cover a small dab even when
                    // it straddles both tile boundaries. Collisions just reload.
                    let mut tile_cache = [(None, None); 4];
                    for r in rows {
                        r.each(|y, ra, rb, covs| {
                            // the row in tile-sized pieces: one tile lookup each
                            let mut x = ra;
                            while x <= rb {
                                let end = rb.min((x.div_euclid(TILE_I32) + 1) * TILE_I32 - 1);
                                let key = tile_key(x, y);
                                let slot = ((key.0 & 1) | ((key.1 & 1) << 1)) as usize;
                                let entry = &mut tile_cache[slot];
                                if entry.0 != Some(key) {
                                    *entry = (Some(key), canvas.tile(key));
                                }
                                let tile = entry.1;
                                let row = index_of(x, y);
                                for k in 0..=(end - x) as usize {
                                    let xk = x + k as i32;
                                    if covs[(xk - ra) as usize] <= 0.0 {
                                        continue;
                                    }
                                    let first = &mut seen[grid.index(xk, y)];
                                    if *first {
                                        continue;
                                    }
                                    *first = true;
                                    let mut px = tile.map_or([0.0; 4], |t| t.at(row + k));
                                    if keep_opacity {
                                        px = keep.sample(px);
                                    }
                                    for (acc, v) in sample.sum.iter_mut().zip(px) {
                                        *acc += v as f64;
                                    }
                                    sample.count += 1;
                                }
                                x = end + 1;
                            }
                        });
                    }
                    if keep_opacity {
                        if rows.iter().all(|r| r.rows.is_empty()) {
                            // A dab outside the layer resets the stored sample.
                            *keep = KeepOpacity::default();
                        } else {
                            keep.update(&sample);
                        }
                    }
                    let paint = mixer.paint(sample, n, batch[0].pressure);
                    if mix.blur {
                        let size = self.brush.diameter_at(batch[0].pressure);
                        reference_water_blur(&mut canvas, batch, rows, size, sel, &mut self.dirty);
                    }
                    let marker = mix.marker.then(|| rgb.map(|c| c as f64 / 255.0));
                    // Watercolor at or below its blur pressure only blurs — it lays
                    // no paint (checked against the live SAI: strokes at 0.5 and 0.3
                    // went from 12.9 and 8.9 to 2.1 and 1.4 levels off).
                    let only_blur = mix.blur
                        && mix.blend_by_pressure
                        && crate::brush::pressure_curve(batch[0].pressure, mix.blend_sensitivity)
                            <= mix.blur_pressure + 1e-6;
                    if !only_blur {
                        reference_lay_rows(
                            &mut canvas,
                            batch,
                            rows,
                            paint,
                            marker,
                            sel,
                            &mut self.dirty,
                        );
                    }
                }
                // Keep an incomplete batch, moving it only once per push. Draining
                // each tiny bristle batch repeatedly shifted all following dabs.
                chain.pending.drain(..consumed);
            }
        }
    }
    impl Rows {
        fn reference_fill(&mut self, d: &Pending, mask: &MaskMap, clip: (i32, i32)) {
            self.rows.clear();
            self.covs.clear();
            let masked = d.shape.mask().is_some();
            let reach = d.shape.outer() + 1.0;
            let (x0, x1) = (
                ((d.x - reach).floor() as i32).max(0),
                ((d.x + reach).ceil() as i32).min(clip.0 - 1),
            );
            let (y0, y1) = (
                ((d.y - reach).floor() as i32).max(0),
                ((d.y + reach).ceil() as i32).min(clip.1 - 1),
            );
            self.bounds = [x0, y0, x1, y1];
            let round = d.shape.coverage(reach - 1.0) <= 0.0;
            let flat_cov = d.shape.coverage(0.0);
            // inside this circle coverage is constant — no square root
            let flat_r2 = d.shape.flat_r2();
            for y in y0..=y1 {
                let cy = y as f32 + 0.5 - d.y;
                let (mut ra, mut rb) = (x0, x1);
                if round {
                    let w2 = reach * reach - cy * cy;
                    if w2 < 0.0 {
                        continue;
                    }
                    let w = w2.sqrt() + 1.0;
                    ra = ra.max((d.x - 0.5 - w).floor() as i32);
                    rb = rb.min((d.x - 0.5 + w).ceil() as i32);
                }
                if ra > rb {
                    continue;
                }
                self.rows.push((y, ra, rb, self.covs.len()));
                let mut x = ra;
                while x <= rb {
                    let end = if masked {
                        rb.min((x.div_euclid(TILE_I32) + 1) * TILE_I32 - 1)
                    } else {
                        rb
                    };
                    let mt = if masked {
                        mask.tiles.get(&tile_key(x, y))
                    } else {
                        None
                    };
                    self.covs.extend((x..=end).map(|x| {
                        if let Some(g) = d.grain.as_ref().filter(|g| g.soft_blot()) {
                            return shape::soft_blot(g, (d.x, d.y), x, y, |i, j, ex, ey| {
                                let e2 = ex * ex + ey * ey;
                                let c = if e2 < flat_r2 {
                                    flat_cov
                                } else {
                                    d.shape.coverage_at(ex, ey, e2)
                                };
                                if masked {
                                    let m = mask.tiles.get(&tile_key(i, j));
                                    c.min(m.map_or(0, |t| t[index_of(i, j)]) as f32 / 16384.0)
                                } else {
                                    c
                                }
                            });
                        }
                        let cx = x as f32 + 0.5 - d.x;
                        let d2 = cx * cx + cy * cy;
                        let cov = if d2 < flat_r2 {
                            flat_cov
                        } else {
                            d.shape.coverage_at(cx, cy, d2)
                        };
                        let cov = if masked {
                            cov.min(mt.map_or(0, |t| t[index_of(x, y)]) as f32 / 16384.0)
                        } else {
                            cov
                        };
                        match &d.grain {
                            Some(g) => g.apply(cov, x, y),
                            None => cov,
                        }
                    }));
                    x = end + 1;
                }
            }
        }
    }

    fn reference_lay_rows(
        canvas: &mut Canvas<'_>,
        batch: &[Pending],
        rows: &[Rows],
        paint: [f64; 4],
        marker: Option<[f64; 3]>,
        sel: Option<&Mask>,
        changed: &mut HashSet<TileKey>,
    ) {
        let keep = canvas.base.props.locks.alpha;
        for (d, r) in batch.iter().zip(rows) {
            let opacity = d.shape.opacity
                * if marker.is_some() {
                    MARKER_DAB_SCALE
                } else {
                    1.0
                };
            let [x0, y0, x1, y1] = r.bounds;
            // Pixels of one dab are independent. Visit them tile by tile so each
            // tile/selection lookup and copy-on-write check is shared by its rows.
            // Dab order (including overlapping tufts) is unchanged.
            for ty in y0.div_euclid(TILE_I32)..=y1.div_euclid(TILE_I32) {
                for tx in x0.div_euclid(TILE_I32)..=x1.div_euclid(TILE_I32) {
                    let key = (tx, ty);
                    let st = sel.and_then(|s| s.limit_tile(key));
                    let selected = |i: usize| st.map_or(1.0, |t| t[i]);
                    let parts = r.parts(key);
                    if !parts.clone().any(|(row, part)| {
                        part.iter()
                            .enumerate()
                            .any(|(k, &c)| c > 0.0 && selected(row + k) > 0.0)
                    }) {
                        continue;
                    }
                    changed.insert(key);
                    let raw = canvas.tile_mut(key).raw_mut();
                    for (row, part) in parts {
                        for (k, &cov) in part.iter().enumerate() {
                            let cov = limit(cov, selected(row + k));
                            if cov <= 0.0 {
                                continue;
                            }
                            let i = row + k;
                            let a = (cov * opacity) as f64;
                            let px = expand(raw[i]);
                            let new = match marker {
                                Some(brush) => lay_marker(px, paint, brush, a),
                                None => reference_lay(px, paint, a),
                            };
                            raw[i] = if keep {
                                quantize(keep_alpha(px, expand(new)))
                            } else {
                                new
                            };
                        }
                    }
                }
            }
        }
    }
    fn reference_water_blur(
        canvas: &mut Canvas<'_>,
        batch: &[Pending],
        rows: &[Rows],
        size: f32,
        sel: Option<&Mask>,
        changed: &mut HashSet<TileKey>,
    ) {
        let keep = canvas.base.props.locks.alpha;
        let (level, r1, r2) = water_blur_level(size);
        let k = 1i32 << level;
        // Blur share of each pixel: the batch's dabs composite "over".
        // A weight < 0 means no dab touched the pixel.
        let grid = Grid::new(batch);
        let mut weight = vec![-1.0f64; grid.w * grid.h];
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (d, rows) in batch.iter().zip(rows) {
            let o = d.shape.opacity;
            rows.each(|y, ra, rb, covs| {
                for x in ra..=rb {
                    let cov = covs[(x - ra) as usize];
                    if cov <= 0.0 {
                        continue;
                    }
                    let w = &mut weight[grid.index(x, y)];
                    if *w < 0.0 {
                        *w = 0.0;
                    }
                    *w += (1.0 - *w) * (cov * o) as f64;
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            });
        }
        if x0 > x1 {
            return;
        }
        // A copy in level pixels (one level pixel = a k×k square of the layer,
        // grid from the canvas origin), with room for the blur radius and the
        // bilinear lookup back.
        let m = (r1 + r2) as i32 + 2;
        let (lx0, ly0) = (x0.div_euclid(k) - m, y0.div_euclid(k) - m);
        let (lx1, ly1) = (x1.div_euclid(k) + m, y1.div_euclid(k) + m);
        let (w, h) = ((lx1 - lx0 + 1) as usize, (ly1 - ly0 + 1) as usize);
        // from summed stored channels to 0..=1 averages
        let scale = 1.0 / ((k * k) as f64 * f64::from(crate::tile::ONE));
        // The copy, just over the region the batch needs: each level pixel is
        // the average of its k×k square, which lies inside one tile (k divides
        // the tile size). Sums of integers are exact, so this equals reducing
        // whole tiles; it only reads the pixels it needs.
        let ku = k as usize;
        let mut buf = vec![[0.0f64; 4]; w * h];
        for (j, line) in buf.chunks_mut(w).enumerate() {
            let fy = (ly0 + j as i32) * k;
            let oy = fy.rem_euclid(TILE_I32) as usize;
            for (i, v) in line.iter_mut().enumerate() {
                let fx = (lx0 + i as i32) * k;
                let Some(t) = canvas.tile(tile_key(fx, fy)) else {
                    continue;
                };
                let raw = t.raw();
                let ox = fx.rem_euclid(TILE_I32) as usize;
                let mut sum = [0u64; 4];
                for dy in 0..ku {
                    for px in &raw[(oy + dy) * TILE + ox..][..ku] {
                        for c in 0..4 {
                            sum[c] += u64::from(px[c]);
                        }
                    }
                }
                *v = sum.map(|c| c as f64 * scale);
            }
        }
        for r in [r1, r2] {
            box_blur(&mut buf, w, h, r, false);
            box_blur(&mut buf, w, h, r, true);
        }
        // The blurred value at a layer pixel: at level 0 the copy pixel itself,
        // above that bilinear between level-pixel centers.
        let at = |x: i32, y: i32| -> [f64; 4] {
            if k == 1 {
                return buf[(y - ly0) as usize * w + (x - lx0) as usize];
            }
            let u = (x as f64 + 0.5) / k as f64 - 0.5 - lx0 as f64;
            let v = (y as f64 + 0.5) / k as f64 - 0.5 - ly0 as f64;
            let (i, j) = (u.floor() as usize, v.floor() as usize);
            let (fu, fv) = (u - u.floor(), v - v.floor());
            let p = |i: usize, j: usize| buf[j * w + i];
            let (a, b, c, d) = (p(i, j), p(i + 1, j), p(i, j + 1), p(i + 1, j + 1));
            std::array::from_fn(|n| {
                let top = a[n] + (b[n] - a[n]) * fu;
                let bot = c[n] + (d[n] - c[n]) * fu;
                top + (bot - top) * fv
            })
        };
        // Pixels move towards the blurred layer by their share.
        for y in y0..=y1 {
            let mut x = x0;
            while x <= x1 {
                let end = x1.min((x.div_euclid(TILE_I32) + 1) * TILE_I32 - 1);
                let key = tile_key(x, y);
                let st = sel.and_then(|s| s.limit_tile(key));
                let share = |xx: i32| {
                    let a = weight[grid.index(xx, y)];
                    st.map_or(a, |t| a * f64::from(t[index_of(xx, y)]))
                };
                let any = (x..=end).any(|xx| share(xx) > 0.0);
                if any {
                    changed.insert(key);
                    let raw = canvas.tile_mut(key).raw_mut();
                    for xx in x..=end {
                        let a = share(xx);
                        if a <= 0.0 {
                            continue;
                        }
                        let i = index_of(xx, y);
                        let px = expand(raw[i]);
                        let new = reference_lay(px, at(xx, y), a);
                        raw[i] = if keep {
                            quantize(keep_alpha(px, expand(new)))
                        } else {
                            new
                        };
                    }
                }
                x = end + 1;
            }
        }
    }
    pub(super) fn reference_lay(px: Px, paint: [f64; 4], a: f64) -> Px16 {
        let mut out = [0.0f64; 4];
        for i in 0..4 {
            let v = px[i] as f64;
            out[i] = v + (paint[i] - v) * a;
        }
        let al = q15(out[3]);
        [
            q15(out[0]).min(al),
            q15(out[1]).min(al),
            q15(out[2]).min(al),
            al,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn packed_pixels_match_scalar_lay() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut seed = 0xc42a_7b91u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 16
        };
        for case in 0..2048 {
            let base: Px16 = std::array::from_fn(|_| next() as u16);
            let paint = std::array::from_fn(|_| (f64::from(next()) - 0.5) / f64::from(ONE));
            let bottom = std::array::from_fn(|_| f64::from(next()) / f64::from(ONE));
            let cov = (next() + 1) as f32 / 65536.0;
            let opacity = if case % 3 == 0 {
                1.0
            } else {
                next() as f32 / 65536.0
            };
            let mut got = [base];
            // SAFETY: the runtime check above guarantees AVX2.
            unsafe {
                wide::paint_tile(
                    &mut got,
                    std::iter::once((0, std::slice::from_ref(&cov))),
                    paint,
                    opacity,
                );
            }
            assert_eq!(
                got[0],
                reference::reference_lay(expand(base), paint, f64::from(cov * opacity))
            );
            let fv = f64::from(case % 16) / 16.0;
            let share = f64::from(cov);
            let want = std::array::from_fn(|i| paint[i] + (bottom[i] - paint[i]) * fv);
            got[0] = base;
            // SAFETY: the runtime check above guarantees AVX2.
            unsafe {
                wide::water(&mut got, &[share], &[paint], &[bottom], fv, true);
            }
            assert_eq!(got[0], reference::reference_lay(expand(base), want, share));
            let brush = [0.13, 0.63, 0.97];
            got[0] = base;
            // SAFETY: the runtime check above guarantees AVX2.
            unsafe {
                wide::marker_tile(
                    &mut got,
                    std::iter::once((0, std::slice::from_ref(&cov))),
                    paint,
                    opacity,
                    brush,
                );
            }
            assert_eq!(
                got[0],
                lay_marker(expand(base), paint, brush, f64::from(cov * opacity))
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn marker_alpha_at_rounding_boundary() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let brush = [0.75, 0.5, 0.25];
        let one = ONE as u16;
        for alpha in [0, 1, 2, 3, 13, one / 2, one - 1, one, u16::MAX] {
            let base = [0, 0, 0, alpha];
            let boundary = (f64::from(alpha.div_ceil(2)) + 0.5) / 16384.0;
            for a in [boundary.next_down(), boundary, boundary.next_up()] {
                let paint = [0.0, a, a, a];
                let mut got = [base];
                // SAFETY: AVX2 was detected above.
                unsafe {
                    wide::marker_tile(
                        &mut got,
                        std::iter::once((0, &[1.0][..])),
                        paint,
                        1.0,
                        brush,
                    );
                }
                assert_eq!(got[0], lay_marker(expand(base), paint, brush, 1.0));
            }
        }
    }

    #[test]
    fn mixing_matches_reference_after_each_push() {
        use crate::{Color, brush::BrushShape};

        let mut seed = 0xd71c_4af3_u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 16_777_216.0
        };
        let unit = |v: f32| {
            if v < 0.15 {
                0.0
            } else if v > 0.85 {
                1.0
            } else {
                v
            }
        };
        let solid = Tile::filled([0.13, 0.25, 0.07, 0.5]);
        let mut noise = Tile::transparent();
        let mut selection = Mask::new();
        for (i, p) in noise.raw_mut().iter_mut().enumerate() {
            let a = (unit(random()) * 65535.0) as u16;
            *p = [(random() * f32::from(a)) as u16, a / 3, a / 2, a];
            selection.tile_mut((0, 0))[i] = match (i % TILE / 11 + i / TILE / 9) % 3 {
                0 => 0.0,
                1 => random(),
                _ => 1.0,
            };
        }
        let selection = Arc::new(selection);
        for case in 0..360 {
            let tool = [ToolKind::Watercolor, ToolKind::Brush, ToolKind::Marker][case % 3];
            let bristle = case % 6 >= 3;
            let size = match case % 13 {
                0 => 1.0,
                1 => 500.0,
                2 => 20.0,
                _ => 1.0 + 499.0 * random().powi(2),
            };
            let mut brush = BrushParams {
                size,
                color: Color([101, 37, 203]),
                density: unit(random()),
                blending: unit(random()),
                dilution: unit(random()),
                persistence: unit(random()),
                hardness: unit(random()),
                min_size: unit(random()),
                min_density: unit(random()),
                blend_by_pressure: random() < 0.5,
                blur_pressure: unit(random()),
                spacing: if random() < 0.35 {
                    0.0
                } else {
                    0.05 + random()
                },
                shape: bristle.then(|| BrushShape {
                    kind: ShapeKind::Bristle,
                    name: "test tufts".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Bristle {
                        hair_size: unit(random()),
                        hair_min: unit(random()),
                        randomize: unit(random()),
                        direction: (random() * 3.0) as u8,
                    },
                }),
                ..tool.preset()
            };
            brush.details.keep_opacity = random() < 0.5;
            brush.details.dilution_by_pressure = Some(random() < 0.5);
            let mut layer = Layer::new(1, "base");
            layer.props.locks.alpha = random() < 0.5;
            match (random() * 3.0) as usize {
                1 => layer.tiles.insert((0, 0), solid.clone()),
                2 => layer.tiles.insert((0, 0), noise.clone()),
                _ => None,
            };
            let count = [1, 2, 7, 17, 40][(random() * 5.0) as usize];
            let tufts = bristle.then(|| {
                Arc::new(
                    (0..count)
                        .map(|i| {
                            let t = i as f32 / count as f32;
                            match (case / 6) % 4 {
                                0 => (t * 1.8 - 0.9, 0.0),
                                1 => {
                                    let (s, c) = (t * std::f32::consts::TAU).sin_cos();
                                    (s * 0.8, c * 0.8)
                                }
                                2 => (0.0, 0.0),
                                _ => (random() * 2.0 - 1.0, random() * 2.0 - 1.0),
                            }
                        })
                        .collect(),
                )
            });
            let mut actual = StrokeBuilder::new(brush.clone(), 269, 263).unwrap();
            let mut expected = StrokeBuilder::new(brush, 269, 263).unwrap();
            let selected = random() < 0.5;
            for b in [&mut actual, &mut expected] {
                b.bristle = tufts.clone();
                b.grain_ready = true;
                b.selection = selected.then(|| selection.clone());
            }
            expected.chains[0].mix_buffers.reference = true;
            let (x, y) = match case % 5 {
                0 => (-8.0, 0.0),
                1 => (253.0, 252.0),
                2 => (269.0, -4.0),
                3 => (-size - 24.0, 130.0),
                _ => (100.0, 130.0),
            };
            for step in 0..6 {
                if step < 5 {
                    let p = StrokePoint {
                        x: x + 4.0 * step as f32 + random() * 3.0,
                        y: y + random() * 12.0,
                        pressure: unit(random()),
                        tip_angle: Some(random() * 360.0),
                    };
                    actual.push(&layer, p).unwrap();
                    expected.push(&layer, p).unwrap();
                } else {
                    actual.finish(&layer);
                    expected.finish(&layer);
                }
                assert_eq!(
                    actual.take_dirty(),
                    expected.take_dirty(),
                    "dirty case {case} step {step}"
                );
                assert!(
                    actual.tiles() == expected.tiles(),
                    "tile bytes case {case} step {step}"
                );
            }
        }
    }

    #[test]
    fn keep_opacity_replaces_thin_pixels_with_the_last_sample() {
        // The initial sample has zero RGBA and a threshold of 128/16384.
        let k = KeepOpacity::default();
        assert_eq!(k.sample([0.5, 0.2, 0.1, 128.0 / 16384.0]), [0.0; 4]);
        let thick = [0.5, 0.2, 0.1, 129.0 / 16384.0];
        assert_eq!(k.sample(thick), thick);
    }

    #[test]
    fn keep_opacity_stores_the_average_and_three_quarters_of_its_opacity() {
        let mut k = KeepOpacity::default();
        // two pixels averaging (0.5, 0.25, 0.1, 0.6)
        k.update(&Sample {
            sum: [1.0, 0.5, 0.2, 1.2],
            count: 2,
        });
        // Round each channel with floor(v * 16384 + 0.5), then set the threshold to
        // three quarters of A14, rounded down.
        let a14 = 9830; // floor(0.6 * 16384 + 0.5)
        assert_eq!(
            k.rgba,
            [
                8192.0 / 16384.0,
                4096.0 / 16384.0,
                1638.0 / 16384.0,
                a14 as f32 / 16384.0
            ]
        );
        assert_eq!(k.threshold, 7372.0 / 16384.0); // 9830 * 3 / 4 = 7372.5
        // a pixel at or below 3/4 of that opacity counts as the stored sample
        assert_eq!(k.sample([0.0, 0.0, 0.0, 0.4]), k.rgba);
        assert_eq!(k.sample([0.1, 0.1, 0.1, 0.46]), [0.1, 0.1, 0.1, 0.46]);
        // nothing sampled: unchanged
        let before = k;
        k.update(&Sample::default());
        assert_eq!(k, before);
    }

    #[test]
    fn keep_opacity_threshold_rounds_three_quarters_down() {
        // stored opacity in 1/16384 → threshold in 1/16384
        let cases = [
            (0, 0),
            (1, 0),
            (2, 1),
            (3, 2),
            (4, 3),
            (16383, 12287),
            (16384, 12288),
            (32768, 24576),
        ];
        for (a14, threshold) in cases {
            let mut k = KeepOpacity::default();
            k.update(&Sample {
                sum: [0.0, 0.0, 0.0, f64::from(a14) / 16384.0],
                count: 1,
            });
            assert_eq!(k.threshold, threshold as f32 / 16384.0, "{a14}");
        }
    }

    #[test]
    fn direct_storage_matches_original_round_trip_at_every_threshold() {
        // Check both sides of every rounding boundary, including clamping.
        for i in 0..=ONE {
            for delta in [-1e-9, 0.0, 1e-9] {
                let v = (f64::from(i) - 0.5 + delta) / f64::from(ONE);
                let original = ((v.clamp(0.0, 1.0) * ONE as f64 + 0.5) as u32) as f32 / ONE as f32;
                assert_eq!(q15(v), quantize([original; 4])[0]);
            }
        }
    }
}
