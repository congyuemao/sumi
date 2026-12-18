//! Final pixel conversion for screen textures and straight-alpha previews.

use super::{Px, TILE, premultiplied_u8, unpremultiply_u8};

#[inline]
fn pixel<const PREMUL: bool>(p: Px) -> [u8; 4] {
    if PREMUL {
        premultiplied_u8(p)
    } else {
        unpremultiply_u8(p)
    }
}

pub(super) fn rgba8<const PREMUL: bool>(buf: &[Px], w: usize, h: usize) -> Vec<u8> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut out = vec![0; w * h * 4];
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: checked the CPU feature. The kernel bounds both slices.
        unsafe { convert_avx2::<PREMUL>(buf, w, &mut out) };
        return out;
    }
    for (dst, src) in out.chunks_exact_mut(w * 4).zip(buf.as_chunks::<TILE>().0) {
        for (o, p) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
            *o = pixel::<PREMUL>(*p);
        }
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convert_avx2<const PREMUL: bool>(buf: &[Px], w: usize, out: &mut [u8]) {
    use std::arch::x86_64::*;
    let zero = _mm256_setzero_ps();
    let one = _mm256_set1_ps(1.0);
    let scale = _mm256_set1_ps(255.0);
    let half = _mm256_set1_ps(0.5);
    for (dst, src) in out.chunks_exact_mut(w * 4).zip(buf.as_chunks::<TILE>().0) {
        let (pairs, tail) = src[..w].as_chunks::<2>();
        let (bytes, last) = dst.as_chunks_mut::<8>();
        for (o, pair) in bytes.iter_mut().zip(pairs) {
            // SAFETY: a pair is eight contiguous f32 values. The output
            // contains exactly eight bytes. Neither address needs alignment.
            let p = unsafe { _mm256_loadu_ps(pair.as_ptr().cast()) };
            let a = _mm256_permute_ps::<0xff>(p);
            // MAX with zero as second operand also maps NaN to zero, as
            // the scalar float-to-u8 cast does.
            let alpha = _mm256_min_ps(_mm256_max_ps(a, zero), one);
            let values = if PREMUL {
                // Rounding is monotone, so clipping to alpha before rounding
                // gives the same color as taking the min of the rounded bytes.
                _mm256_min_ps(_mm256_max_ps(p, zero), alpha)
            } else {
                let valid = _mm256_cmp_ps::<_CMP_GT_OQ>(alpha, zero);
                let denom = _mm256_blendv_ps(one, alpha, valid);
                let rgb = _mm256_div_ps(_mm256_and_ps(p, valid), denom);
                let clamped = _mm256_min_ps(_mm256_max_ps(rgb, zero), one);
                _mm256_blend_ps::<0x88>(clamped, alpha)
            };
            let q = _mm256_cvttps_epi32(_mm256_add_ps(_mm256_mul_ps(values, scale), half));
            let words =
                _mm_packs_epi32(_mm256_castsi256_si128(q), _mm256_extracti128_si256::<1>(q));
            let packed = _mm_packus_epi16(words, words);
            // SAFETY: o holds eight writable bytes, with no alignment required.
            unsafe { _mm_storel_epi64(o.as_mut_ptr().cast(), packed) };
        }
        if let [p] = tail {
            last.copy_from_slice(&pixel::<PREMUL>(*p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_crops_and_alpha_boundaries_match_scalar_pixels() {
        let mut state = 97_u32;
        let mut buf: Vec<Px> = (0..TILE * TILE)
            .map(|_| {
                std::array::from_fn(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 13) as f32 / 262144.0 - 0.5
                })
            })
            .collect();
        for (i, p) in buf.iter_mut().enumerate().take(TILE) {
            *p = [(i as f32 + 0.5) / 255.0, f32::NAN, f32::INFINITY, 1.0];
        }
        for (p, a) in buf[TILE..]
            .iter_mut()
            .zip([0.0, -0.0, f32::NAN, f32::INFINITY, 1e-38])
        {
            p[3] = a;
        }
        for (w, h) in [(0, 0), (1, 31), (137, 213), (255, 256), (256, 256)] {
            let cropped = buf
                .as_chunks::<TILE>()
                .0
                .iter()
                .take(h)
                .flat_map(|row| row[..w].iter().copied());
            assert_eq!(
                rgba8::<true>(&buf, w, h),
                cropped
                    .clone()
                    .flat_map(premultiplied_u8)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                rgba8::<false>(&buf, w, h),
                cropped.flat_map(unpremultiply_u8).collect::<Vec<_>>()
            );
        }
    }
}
