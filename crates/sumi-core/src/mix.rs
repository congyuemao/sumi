//! Paint mixing with the canvas — SAI's Brush, Watercolor and Marker tools.
//!
//! Ported from GrazySAI (`crates/paint-core/src/mix.rs`, commit 0dece6f,
//! MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//! The rules (GrazySAI `docs/16-mixing.md`):
//!
//! - dabs go in batches of N; once per batch the average canvas color under
//!   it is taken and mixed with the brush color into the paint the whole
//!   batch is drawn with;
//! - the panel percentages become weights `(1 − %)^1.5` (the same
//!   approximate power as in the dab): blending 0 = pure brush color,
//!   dilution 0 = the canvas transparency is not picked up, persistence 0 =
//!   the batch paint does not drag the previous one along;
//! - the weights grow with the number of dabs in the batch:
//!   `w + (1 − w)·w·(N/20)·0.8`;
//! - with "blending by pressure" on, the weight of the brush color grows
//!   from zero at pressures below the blur threshold to full at hard
//!   pressure — a light touch only smears.
//!
//! GrazySAI runs the box blur on several threads; this port is
//! single-threaded (the arithmetic of each line is unchanged, so the result
//! is the same).

use crate::dab::approx_pow;

/// Mixing settings from the tool panel, fractions 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixParams {
    /// Blending (混色): share of the canvas color in the paint.
    pub blending: f32,
    /// Dilution (水分量): how much of the canvas transparency the paint picks
    /// up.
    pub dilution: f32,
    /// Persistence (色延伸): how much a batch's paint repeats the previous
    /// one.
    pub persistence: f32,
    /// Blending by pressure: at light pressure the brush only smears.
    pub blend_by_pressure: bool,
    pub dilution_by_pressure: bool,
    pub blend_sensitivity: u16,
    /// Blur pressure: below this pressure no brush color is added (with
    /// `blend_by_pressure`).
    pub blur_pressure: f32,
    /// Watercolor: the layer under the stroke is blurred (`water_blur`).
    pub blur: bool,
    /// Marker: where a pixel is already at least as opaque as the paint
    /// would make it, it is recolored with the pure brush color keeping its
    /// opacity; picked-up color only lands on more transparent pixels.
    pub marker: bool,
}

impl MixParams {
    /// SAI's new-tool values: Brush and Marker 0/0/50, Watercolor 30/30/50;
    /// blur pressure 50, blending by pressure on.
    pub fn new(blending: f32, dilution: f32, persistence: f32) -> Self {
        Self {
            blending,
            dilution,
            persistence,
            blend_by_pressure: true,
            dilution_by_pressure: true,
            blend_sensitivity: 100,
            blur_pressure: 0.5,
            blur: false,
            marker: false,
        }
    }
}

/// Batch limit in SAI's stroke "nodes": 20 for the hardest brush, 4 for the
/// softest.
pub fn batch_limit(softness: f32) -> usize {
    let h = 1.0 - softness.clamp(0.0, 1.0) as f64;
    (h * h * 16.0 + 4.0) as usize
}

/// Convert the batch limit to dab counts. At the hardest setting a full
/// batch of 20 dabs leaves a trail that fades too slowly. Dividing by
/// eight gives the calibrated falloff across a stripe.
const NODES_PER_BATCH_DIV: usize = 8;

/// Batch limit in our dabs.
pub fn batch_dabs(softness: f32) -> usize {
    (batch_limit(softness) / NODES_PER_BATCH_DIV).max(1)
}

/// Radii of the two Watercolor blur passes, in level pixels, for a brush of
/// diameter `size`.
///
/// As in SAI: the blur runs on a reduced copy of the layer at level
/// `⌊log₂ D⌋ − 4` (0–3, the copy is `2^level` times smaller); the step count
/// is `n = (level + D) >> (level + 1)`, at least 1; two box-blur passes over
/// columns and rows with radii `n/2` and `n − n/2`, in copy pixels.
/// Returns the level and the radii.
pub fn water_blur_level(size: f32) -> (u32, usize, usize) {
    let d = size.max(1.0) as i64;
    let level = ((63 - (d.max(1) as u64).leading_zeros() as i64) - 4).clamp(0, 3);
    let n = ((level + d) >> (level + 1)).max(1) as usize;
    (level as u32, n / 2, n - n / 2)
}

/// Box blur of radius `r` along rows (`horizontal`) or columns; edges
/// repeat.
pub fn box_blur(buf: &mut [[f64; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    if horizontal {
        let mut src = vec![[0.0f64; 4]; w];
        for line in buf.chunks_mut(w) {
            src.copy_from_slice(line);
            blur_line(&src, line, r);
        }
    } else {
        let mut src = vec![[0.0f64; 4]; h];
        let mut out = vec![[0.0f64; 4]; h];
        for x in 0..w {
            for (y, v) in src.iter_mut().enumerate() {
                *v = buf[y * w + x];
            }
            blur_line(&src, &mut out, r);
            for (y, v) in out.iter().enumerate() {
                buf[y * w + x] = *v;
            }
        }
    }
}

/// Box blur of one line `src` into `out` (edges repeat).
#[inline(always)]
fn blur_line(src: &[[f64; 4]], out: &mut [[f64; 4]], r: usize) {
    let len = src.len();
    let n = (2 * r + 1) as f64;
    let get = |i: isize| src[i.clamp(0, len as isize - 1) as usize];
    let mut sum = [0.0f64; 4];
    for i in -(r as isize)..=(r as isize) {
        let v = get(i);
        for c in 0..4 {
            sum[c] += v[c];
        }
    }
    for (i, o) in out.iter_mut().enumerate() {
        *o = sum.map(|s| s / n);
        let (add, sub) = (
            get(i as isize + r as isize + 1),
            get(i as isize - r as isize),
        );
        for c in 0..4 {
            sum[c] += add[c] - sub[c];
        }
    }
}

/// Shared by the blur tool and the reduced watercolor snapshot. Each pass
/// keeps the exact column-then-row sums of `box_blur`. Only the last r+1
/// original rows are needed for subtractions, so we can write back in place.
#[derive(Default)]
pub(crate) struct BlurScratch {
    sums: Vec<[f64; 4]>,
    vertical: Vec<[f64; 4]>,
    history: Vec<[f64; 4]>,
}

impl BlurScratch {
    /// Only the interior, excluding `margin` pixels on each side, is read
    /// by the caller. Keep the padding needed for all subsequent passes.
    pub(crate) fn apply(&mut self, buf: &mut [[f64; 4]], w: usize, radii: &[usize], margin: usize) {
        debug_assert!(w > 0 && !buf.is_empty() && buf.len().is_multiple_of(w));
        debug_assert!(2 * margin < w.min(buf.len() / w));
        self.sums.resize(w, [0.; 4]);
        self.vertical.resize(w, [0.; 4]);
        let max = radii.iter().copied().max().unwrap_or_default();
        self.history.resize(w * (max + 1), [0.; 4]);
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the runtime feature check permits AVX2. The same loop
            // can process all four channels of a pixel in a single register.
            return unsafe { self.passes_avx2(buf, radii, margin) };
        }
        self.passes(buf, radii, margin);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn passes_avx2(&mut self, buf: &mut [[f64; 4]], radii: &[usize], margin: usize) {
        self.passes(buf, radii, margin);
    }

    #[inline(always)]
    fn passes(&mut self, buf: &mut [[f64; 4]], radii: &[usize], margin: usize) {
        let Self {
            sums,
            vertical,
            history,
        } = self;
        let w = sums.len();
        let h = buf.len() / w;
        let mut remaining: usize = radii.iter().sum();
        for &r in radii {
            if r == 0 {
                continue;
            }
            // Sliding sums depend on the exact sequence from the top
            // left, including rounding. The right and bottom tails can
            // shrink as each pass consumes its part of the halo.
            remaining -= r;
            let trim = margin.saturating_sub(remaining);
            let width = (w - trim + r).min(w);
            let sums = &mut sums[..width];
            let vertical = &mut vertical[..width];
            let n = (2 * r + 1) as f64;
            sums.fill([0.0; 4]);
            for k in 0..=2 * r {
                let row = k.saturating_sub(r).min(h - 1) * w;
                for (sum, px) in sums.iter_mut().zip(&buf[row..row + w]) {
                    for c in 0..4 {
                        sum[c] += px[c];
                    }
                }
            }
            for y in 0..h - trim {
                let row = y * w;
                let slot = y % (r + 1) * w;
                history[slot..slot + width].copy_from_slice(&buf[row..row + width]);
                let head = (y + r + 1).min(h - 1) * w;
                let tail = y.saturating_sub(r) % (r + 1) * w;
                let add = &buf[head..head + width];
                let sub = &history[tail..tail + width];
                // On the last pass the leading rows only advance the sum.
                if remaining == 0 && y < margin {
                    for ((sum, a), b) in sums.iter_mut().zip(add).zip(sub) {
                        for c in 0..4 {
                            sum[c] += a[c] - b[c];
                        }
                    }
                    continue;
                }
                for (((sum, dst), a), b) in
                    sums.iter_mut().zip(vertical.iter_mut()).zip(add).zip(sub)
                {
                    *dst = sum.map(|s| s / n);
                    for c in 0..4 {
                        sum[c] += a[c] - b[c];
                    }
                }
                blur_line(vertical, &mut buf[row..row + w - trim], r);
            }
        }
    }
}

/// Average canvas color under a batch: sum of premultiplied channels 0..=1
/// and the pixel count.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    pub sum: [f64; 4],
    pub count: u32,
}

/// The paint on the brush during a stroke.
pub struct Mixer {
    blend: f64,
    dilution: f64,
    persistence: f64,
    /// Dilution is off (0 %): the pressure weight does not act on it.
    no_dilution: bool,
    params: MixParams,
    /// Brush color, straight (not premultiplied), opaque.
    brush: [f64; 3],
    /// Paint of the previous batch, premultiplied.
    last: Option<[f64; 4]>,
    /// Size of the previous batch — the next is at most 2 dabs larger.
    pub batch: usize,
}

impl Mixer {
    pub fn new(params: MixParams, rgb: [u8; 3]) -> Self {
        let w = |v: f32| approx_pow(1.0 - v.clamp(0.0, 1.0) as f64, 1.5);
        Self {
            blend: w(params.blending),
            dilution: if params.dilution > 0.0 {
                w(params.dilution)
            } else {
                1.0
            },
            persistence: w(params.persistence),
            no_dilution: params.dilution <= 0.0,
            params,
            brush: rgb.map(|c| c as f64 / 255.0),
            last: None,
            batch: 1,
        }
    }

    /// Size of the next batch: grows from 1 by at most 2 per batch up to the
    /// limit for the hardness.
    pub fn next_batch(&mut self, softness: f32) -> usize {
        self.batch = batch_dabs(softness).min(self.batch + 2).max(1);
        self.batch
    }

    /// Paint for a batch of `n` dabs at `pressure`: premultiplied, 0..=1.
    pub fn paint(&mut self, canvas: Sample, n: usize, pressure: f32) -> [f64; 4] {
        let (mut blend, mut dilution) = (self.blend, self.dilution);
        if self.params.blend_by_pressure || self.params.dilution_by_pressure {
            let t = self.params.blur_pressure.clamp(0.0, 1.0) as f64;
            let p = f64::from(crate::brush::pressure_curve(
                pressure,
                self.params.blend_sensitivity,
            ));
            let mut f = if t < 1.0 && p >= t {
                (p - t) / (1.0 - t)
            } else {
                0.0
            };
            if self.persistence < 0.05 {
                f *= self.persistence * 20.0;
            }
            if self.params.blend_by_pressure {
                blend *= f;
            }
            // SAI 2 controls the blend and dilution weights independently.
            // Preserve the legacy coupled weight when mixing pressure is active.
            if self.params.dilution_by_pressure && !self.no_dilution {
                dilution *= f;
            }
        }
        let boost = |w: f64| w + (1.0 - w) * w * (n as f64 / 20.0) * 0.8;
        let (blend, dilution, keep) = (boost(blend), boost(dilution), boost(self.persistence));

        // Canvas: the premultiplied average color and the same color without
        // transparency.
        let count = canvas.count.max(1) as f64;
        let premul = canvas.sum.map(|s| s / count);
        let alpha = premul[3];
        let (straight, straight_alpha) = if canvas.count == 0 || alpha < 1.0 / 128.0 {
            ([self.brush[0], self.brush[1], self.brush[2]], 1.0)
        } else {
            (
                [premul[0] / alpha, premul[1] / alpha, premul[2] / alpha],
                1.0,
            )
        };
        // Dilution: from the canvas as it is (with transparency) towards the
        // canvas without transparency.
        let a = alpha + (straight_alpha - alpha) * dilution;
        let mut out = [0.0; 4];
        for i in 0..3 {
            let c = premul[i] + (straight[i] - premul[i]) * dilution;
            // Blending: towards the brush color at the same opacity.
            out[i] = c + (a * self.brush[i] - c) * blend;
        }
        out[3] = a;
        // The marker targets opacity p² over transparency. Its fitted response
        // on opaque paint is 1 − exp(−4.2·p^1.2), so divide the target by this
        // response to obtain the paint opacity.
        if self.params.marker {
            let p = pressure.clamp(0.0, 1.0) as f64;
            let q = 1.0 - (-4.2 * p.powf(1.2)).exp();
            let want = if q > 1e-9 { (p * p / q).min(1.0) } else { 0.0 };
            // The canvas opacity is not mixed in: where the canvas is more
            // opaque, recoloring wins.
            if out[3] > 1e-9 {
                let k = (want / out[3]).min(1.0);
                for v in out.iter_mut() {
                    *v *= k;
                }
            }
        }
        // Persistence: the paint drags along the previous batch's paint.
        if let Some(last) = self.last {
            for i in 0..4 {
                out[i] = last[i] + (out[i] - last[i]) * keep;
            }
        }
        self.last = Some(out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_blur_keeps_the_full_pass_rounding() {
        let mut scratch = BlurScratch::default();
        for radii in [&[1, 1, 1][..], &[16, 16, 16], &[0, 1], &[3, 4], &[7, 2, 0]] {
            let halo: usize = radii.iter().sum();
            for (width, height) in [(1, 1), (37, 2), (3, 53), (101, 65)] {
                let (w, h) = (width + 2 * halo, height + 2 * halo);
                let src: Vec<_> = (0..w * h)
                    .map(|i| std::array::from_fn(|k| ((i * 113 + k * 97) % 941) as f64 / 941.0))
                    .collect();
                let mut full = src.clone();
                scratch.apply(&mut full, w, radii, 0);
                for margin in [1, halo] {
                    let mut cropped = src.clone();
                    let mut portable = src.clone();
                    scratch.apply(&mut cropped, w, radii, margin);
                    scratch.passes(&mut portable, radii, margin);
                    for y in margin..h - margin {
                        for x in margin..w - margin {
                            let i = y * w + x;
                            let want = full[i].map(f64::to_bits);
                            assert_eq!(cropped[i].map(f64::to_bits), want);
                            assert_eq!(portable[i].map(f64::to_bits), want);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn reused_blur_passes_match_reference_bits() {
        let mut scratch = BlurScratch::default();
        let mut seed = 0xb685_9d13u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for case in 0..384 {
            let r = 1 + case % 16;
            let w = 1 + next() as usize % 67;
            let h = 1 + next() as usize % 65;
            let mut expected: Vec<_> = (0..w * h)
                .map(|_| std::array::from_fn(|_| f64::from(next()) / f64::from(u32::MAX)))
                .collect();
            let mut actual = expected.clone();
            let mut portable = expected.clone();
            let radii: &[usize] = if case % 3 == 0 { &[r - 1, r] } else { &[r; 3] };
            for &r in radii {
                box_blur(&mut expected, w, h, r, false);
                box_blur(&mut expected, w, h, r, true);
            }
            scratch.apply(&mut actual, w, radii, 0);
            scratch.passes(&mut portable, radii, 0);
            for (i, (got, want)) in actual.iter().zip(expected).enumerate() {
                assert_eq!(portable[i].map(f64::to_bits), want.map(f64::to_bits));
                assert_eq!(
                    got.map(f64::to_bits),
                    want.map(f64::to_bits),
                    "{w}x{h} r={r} at {i}"
                );
            }
        }
    }

    fn white() -> Sample {
        Sample {
            sum: [1.0; 4],
            count: 1,
        }
    }

    #[test]
    fn zero_settings_paint_the_brush_colour() {
        let mut m = Mixer::new(
            MixParams {
                blend_by_pressure: false,
                ..MixParams::new(0.0, 0.0, 0.0)
            },
            [255, 0, 0],
        );
        let p = m.paint(white(), 1, 1.0);
        assert!(
            (p[0] - 1.0).abs() < 1e-6 && p[1].abs() < 1e-6 && (p[3] - 1.0).abs() < 1e-6,
            "{p:?}"
        );
    }

    #[test]
    fn full_blending_takes_the_canvas_colour() {
        let mut m = Mixer::new(
            MixParams {
                blend_by_pressure: false,
                ..MixParams::new(1.0, 0.0, 0.0)
            },
            [255, 0, 0],
        );
        let p = m.paint(white(), 1, 1.0);
        assert!(p.iter().all(|&v| (v - 1.0).abs() < 1e-6), "{p:?}");
    }

    #[test]
    fn light_pressure_only_smudges() {
        let mut m = Mixer::new(MixParams::new(0.0, 0.0, 0.0), [255, 0, 0]);
        let p = m.paint(white(), 1, 0.3);
        assert!(p.iter().all(|&v| (v - 1.0).abs() < 1e-6), "{p:?}");
    }

    #[test]
    fn dilution_picks_up_transparency() {
        let mut m = Mixer::new(
            MixParams {
                blend_by_pressure: false,
                ..MixParams::new(0.0, 1.0, 0.0)
            },
            [0, 0, 255],
        );
        let p = m.paint(Sample::default(), 1, 1.0);
        assert!(
            p[3] < 1e-6,
            "on an empty layer full dilution makes the paint transparent: {p:?}"
        );
    }

    #[test]
    fn batches_grow_to_the_hardness_limit() {
        let mut m = Mixer::new(MixParams::new(0.0, 0.0, 0.0), [0, 0, 0]);
        let sizes: Vec<usize> = (0..4).map(|_| m.next_batch(0.0)).collect();
        assert_eq!(sizes, [2, 2, 2, 2]);
        assert_eq!((batch_limit(0.0), batch_limit(1.0)), (20, 4));
        assert_eq!(batch_dabs(1.0), 1);
    }

    #[test]
    fn box_blur_keeps_flat_areas_and_spreads_a_spike() {
        let (w, h) = (9usize, 7usize);
        let mut buf = vec![[0.5f64; 4]; w * h];
        box_blur(&mut buf, w, h, 2, true);
        box_blur(&mut buf, w, h, 2, false);
        assert!(buf.iter().all(|p| (p[0] - 0.5).abs() < 1e-12));
        let mut spike = vec![[0.0f64; 4]; w * h];
        spike[3 * w + 4] = [25.0; 4];
        box_blur(&mut spike, w, h, 2, true);
        box_blur(&mut spike, w, h, 2, false);
        assert!((spike[3 * w + 4][0] - 1.0).abs() < 1e-12);
        assert!((spike[w + 2][0] - 1.0).abs() < 1e-12);
        assert_eq!(spike[0][0], 0.0);
    }
}
