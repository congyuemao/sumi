//! Ported from GrazySAI (`crates/paint-core/src/effects.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//!
//! Pure layer effects, applied before layer paper by the compositor.

use crate::texture::{dense_q14_fx, mult_q14, toward_q14, ver1_q14};

/// Values in 1/16384 (SAI's unit), row-major `w * h`, for the canvas rectangle
/// starting at `(x0, y0)`. `alpha` returns opacity in 0..=16384 and must clamp
/// coordinates to the canvas: SAI repeats edge pixels outside the canvas.
/// `r` must be in 1..=15.
///
/// Samples each padded pixel once, then uses running column and row sums.
/// Each pass truncates independently, preserving SAI's edge band rounding.
/// Work is linear in the padded area, with constant work per output pixel.
pub fn fringe_map(
    alpha: impl Fn(i32, i32) -> i32,
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    r: i32,
) -> Vec<i32> {
    assert!((1..=15).contains(&r), "fringe width must be in 1..=15");
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let (gw, gh) = (w + 2 * r as usize, h + 2 * r as usize);
    // Add one eighth to nonempty opacity before measuring local contrast.
    let mut a = vec![0i32; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let v = alpha(x0 - r + x as i32, y0 - r + y as i32);
            a[y * gw + x] = if v > 0 { v + 0x800 } else { 0 };
        }
    }
    let n = (2 * r + 1) as f32;
    let k = 1.0 / n;
    let mut v = vec![0i32; gw * h];
    for x in 0..gw {
        let mut sum: i32 = (0..2 * r as usize).map(|j| a[j * gw + x]).sum();
        for y in 0..h {
            sum += a[(y + 2 * r as usize) * gw + x];
            v[y * gw + x] = (sum as f32 * k) as i32;
            sum -= a[y * gw + x];
        }
    }
    let mut out = vec![0i32; w * h];
    for y in 0..h {
        let row = &v[y * gw..(y + 1) * gw];
        let mut sum: i32 = row[..2 * r as usize].iter().sum();
        for x in 0..w {
            sum += row[x + 2 * r as usize];
            let blur = (sum as f32 * k) as i32;
            sum -= row[x];
            let center = a[(y + r as usize) * gw + x + r as usize];
            out[y * w + x] = (8 * (center - blur - 32)).clamp(0, 0x7fff);
        }
    }
    out
}
/// Preserve mode-specific integer shifts because their truncation affects color.
fn fringe_px(p: [i32; 4], e: i32, w: i32, s: i32, fx: u8) -> [i32; 4] {
    let one = 0x4000;
    // Deep and multiply use 1 - (1 - w/2)^2 in Q14.
    let soft = || {
        let x = 2 * (one - (w >> 1));
        one - ((x * x) >> 16)
    };
    match fx {
        2 => {
            // Move away from the brightest channel, increasing alpha and removing excess.
            let kk = (2 * soft()).min(0x7fff);
            let mx = p[0].max(p[1]).max(p[2]);
            let m3 = kk.min(p[3]);
            let alpha = p[3] + m3;
            let ex = (alpha - one).max(0);
            let col = |c: i32| (c - (((mx - c) * kk) >> 14) + (m3 - (m3 >> 1)) - ex).clamp(0, one);
            [col(p[0]), col(p[1]), col(p[2]), alpha.clamp(0, one)]
        }
        3 => {
            // Square color on white with four times the soft weight.
            let k = (4 * soft()).min(0x7fff);
            let t = mult_q14(p);
            let mut out = p;
            for c in 0..4 {
                out[c] = (p[c] + (((t[c].clamp(0, one) - p[c]) * k) >> 14)).clamp(0, one);
            }
            out
        }
        4 => {
            // SAI 1 uses undoubled strength and discards the low step bits.
            let w1 = (e * s) >> 16;
            let t = ver1_q14(p);
            let mut out = p;
            for c in 0..4 {
                let d = t[c].clamp(0, one) - p[c];
                out[c] = (p[c] + (((d * w1) >> 16) << 2)).max(0);
            }
            out
        }
        _ => toward_q14(p, dense_q14_fx(p, fx == 0), w),
    }
}
/// Apply water fringe to premultiplied RGBA floats in 0..=1 and a matching map.
/// `r` (1..=15) is already accounted for in the map, so it does not change the
/// pixel formula. Strength is clamped to 100; `fx` comes from [`crate::texture::fx_of`].
/// Zero strength, zero map values and transparent pixels are retained exactly.
pub fn apply_fringe(buf: &mut [[f32; 4]], map: &[i32], r: i32, strength: u16, fx: u8) {
    assert!((1..=15).contains(&r), "fringe width must be in 1..=15");
    assert_eq!(
        buf.len(),
        map.len(),
        "fringe map must match the pixel buffer"
    );
    let s2 = 2 * (i32::from(strength.min(100)) * 0x4000 / 100);
    if s2 == 0 {
        return;
    }
    for (px, &e) in buf.iter_mut().zip(map) {
        if e == 0 || px[3] <= 0.0 {
            continue;
        }
        let w = (e * s2) >> 16;
        let p = px.map(|v| (v * 16384.0).round() as i32);
        *px = fringe_px(p, e, w, s2 / 2, fx).map(|v| v as f32 / 16384.0);
    }
}

/// Binarize every premultiplied channel, including alpha, without unpremultiplying.
/// SAI compares `round(channel * 16384) > floor(min(threshold, 100) * 16384 / 100)`.
/// Equality produces zero; a strictly larger rounded channel produces one.
pub fn apply_binary(buf: &mut [[f32; 4]], threshold: u32) {
    let t = threshold.min(100) as i32 * 0x4000 / 100;
    for px in buf {
        *px = px.map(|v| {
            if (v * 16384.0).round() as i32 > t {
                1.0
            } else {
                0.0
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fringe_is_a_band_inside_the_edge() {
        let alpha = |x, y| {
            if (20..60).contains(&x) && (20..60).contains(&y) {
                0x4000
            } else {
                0
            }
        };
        let m = fringe_map(alpha, 0, 0, 80, 80, 5);
        let at = |x: usize, y: usize| m[y * 80 + x];
        for y in 0..80 {
            for x in 0..80 {
                if !(20..60).contains(&x)
                    || !(20..60).contains(&y)
                    || ((25..55).contains(&x) && (25..55).contains(&y))
                {
                    assert_eq!(at(x, y), 0);
                } else {
                    assert!(at(x, y) > 0);
                }
            }
        }
        assert!(at(20, 40) > at(23, 40));
        assert!(at(24, 24) > at(24, 40));
    }

    #[test]
    fn full_canvas_has_no_border_fringe() {
        let canvas = [0x4000; 35];
        let alpha = |x: i32, y: i32| canvas[y.clamp(0, 4) as usize * 7 + x.clamp(0, 6) as usize];
        for r in [1, 3, 15] {
            assert_eq!(fringe_map(alpha, 0, 0, 7, 5, r), vec![0; 35]);
        }
    }

    #[test]
    fn running_sums_match_brute_force_columns_then_rows() {
        let mut seed = 12345u32;
        let pixels: Vec<i32> = (0..63)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if seed.is_multiple_of(5) {
                    0
                } else {
                    (seed % 16385) as i32
                }
            })
            .collect();
        let alpha = |x: i32, y: i32| pixels[y.clamp(0, 6) as usize * 9 + x.clamp(0, 8) as usize];
        let boosted = |x, y| {
            let a = alpha(x, y);
            if a > 0 { a + 2048 } else { 0 }
        };
        for r in [1, 3, 15] {
            let actual = fringe_map(alpha, -2, 1, 12, 8, r);
            for y in 0..8 {
                for x in 0..12 {
                    let (cx, cy) = (x as i32 - 2, y as i32 + 1);
                    let mut total = 0;
                    for dx in -r..=r {
                        let column: i32 = (-r..=r).map(|dy| boosted(cx + dx, cy + dy)).sum();
                        total += column / (2 * r + 1);
                    }
                    let mean = total / (2 * r + 1);
                    assert_eq!(
                        actual[y * 12 + x],
                        (8 * (boosted(cx, cy) - mean - 32)).clamp(0, 32767),
                        "r={r}, x={x}, y={y}"
                    );
                }
            }
        }
    }

    #[test]
    fn padded_pixels_are_sampled_once() {
        use std::cell::RefCell;
        use std::collections::HashSet;
        let seen = RefCell::new(HashSet::new());
        let map = fringe_map(
            |x, y| {
                assert!(seen.borrow_mut().insert((x, y)));
                8192
            },
            -256,
            256,
            256,
            256,
            15,
        );
        assert_eq!(seen.borrow().len(), 286 * 286);
        assert!(map.iter().all(|&v| v == 0));
        assert!(fringe_map(|_, _| panic!("empty rectangle"), 0, 0, 0, 1, 1).is_empty());
    }

    #[test]
    fn binary_thresholds_each_channel() {
        let mut buf = [[0.3, 0.6, 0.0, 0.8], [0.; 4]];
        apply_binary(&mut buf, 50);
        assert_eq!(buf, [[0., 1., 0., 1.], [0.; 4]]);
    }

    #[test]
    fn binary_gradient_and_q14_boundary() {
        let mut buf: Vec<_> = (0..=100).map(|v| [v as f32 / 100.; 4]).collect();
        apply_binary(&mut buf, 50);
        for (v, p) in buf.iter().enumerate() {
            assert_eq!(*p, [if v > 50 { 1. } else { 0. }; 4]);
        }
        let mut boundary = [[0.5, 0.5 + 0.25 / 16384., 0.5 + 0.5 / 16384., 1.]];
        apply_binary(&mut boundary, 50);
        assert_eq!(boundary, [[0., 0., 1., 1.]]);
        let mut endpoints = [[0., 1. / 16384., 0.5, 1.]];
        apply_binary(&mut endpoints, 0);
        assert_eq!(endpoints, [[0., 1., 1., 1.]]);
        apply_binary(&mut endpoints, u32::MAX);
        assert_eq!(endpoints, [[0.; 4]]);
    }

    #[test]
    fn fringe_modes_and_no_op_cases() {
        let p = [0.25, 0.5, 0.25, 0.5];
        for fx in 0..5 {
            let mut buf = [p, p, [0.; 4]];
            apply_fringe(&mut buf, &[32767, 0, 32767], 3, 0, fx);
            assert_eq!(buf, [p, p, [0.; 4]]);
            apply_fringe(&mut buf, &[32767, 0, 32767], 3, 100, fx);
            assert_ne!(buf[0], p);
            assert_eq!(buf[1], p);
            assert_eq!(buf[2], [0.; 4]);
            assert!(buf[0].iter().all(|v| (0.0..=1.0).contains(v)));
            let mut clamped = [p];
            apply_fringe(&mut clamped, &[32767], 15, u16::MAX, fx);
            assert_eq!(clamped[0], buf[0]);
        }
    }
}
