/// Apply paper to premultiplied Q14 RGBA (one = 16384), strength 0..100.
pub fn apply_q14(p: [i32; 4], g: u8, strength: u16) -> [i32; 4] {
    apply_q14_fx(p, g, strength, 0)
}

/// Decode normal, vivid, deep, multiply and version 1 tags; unknown is normal.
pub fn fx_of(tag: &[u8; 4]) -> u8 {
    match tag {
        b"vivd" => 1,
        b"deep" => 2,
        b"mult" => 3,
        b"ver1" => 4,
        _ => 0,
    }
}

/// Encode an effect number, clamping to the last supported mode.
pub fn fx_tag(fx: u8) -> [u8; 4] {
    *[b"norm", b"vivd", b"deep", b"mult", b"ver1"][fx.min(4) as usize]
}

/// Preserve the distinct integer rounding of each SAI layer effect mode.
pub fn apply_q14_fx(p: [i32; 4], g: u8, strength: u16, fx: u8) -> [i32; 4] {
    if p.iter().all(|&c| c <= 0) {
        return p;
    }
    let one = 0x4000i32;
    let s = (strength.min(100) as i32) * one / 100;
    let t = (g as i32 * 257) >> 1;
    let k = (((t - one) * s) >> 16) * 2;
    let w = k.abs();
    match fx {
        2 => {
            let a = p[3];
            let mut out = p;
            for c in 0..3 {
                let d = if k < 0 { 2 * a - p[c] } else { a };
                out[c] = (p[c] + (((d * k) >> 16) << 1)).clamp(0, a);
            }
            out
        }

        3 => {
            let (target, w) = if k < 0 {
                (mult_q14(p), (2 * w).min(0x7fff))
            } else {
                (light_q14(p), w)
            };
            toward_q14(p, target, w)
        }

        4 => {
            let w = ((t - one).abs() * 2 * s) >> 16;
            let target = if t < one { ver1_q14(p) } else { light_q14(p) };
            let mut out = p;
            for c in 0..4 {
                let d = target[c].min(one) - p[c];
                out[c] = (p[c] + (((d * w) >> 16) << 2)).max(0);
            }
            out
        }
        _ => {
            let target = if k < 0 {
                dense_q14_fx(p, fx == 0)
            } else {
                light_q14(p)
            };
            toward_q14(p, target, w)
        }
    }
}

/// Dense target reduces channels by one eighth of their range in normal mode,
/// doubles with a highlight correction, and increases alpha. Excess alpha is
/// subtracted from every channel; interpolation clamps the target.
pub(crate) fn dense_q14_fx(p: [i32; 4], gray: bool) -> [i32; 4] {
    let one = 0x4000;
    let [c0, c1, c2, a] = p;
    let mn = c0.min(c1).min(c2);
    let mx = c0.max(c1).max(c2);
    let d = if gray { (mx - mn) >> 3 } else { 0 };
    let cp = [c0, c1, c2].map(|c| (c - d).max(0));
    let col = cp.map(|c| 2 * c - (a >> 1).min((2 * (mx - c)).min(0x7fff)));
    let alpha = a + ((a.min(mx) + a) >> 1);
    let e = (alpha - one).max(0);
    [col[0] - e, col[1] - e, col[2] - e, alpha - e]
}

/// Square color on white, then return to premultiplied form:
/// (c + 1 - a)^2 - (1 - a)^2, with alpha 1 - (1 - a)^2.
pub(crate) fn mult_q14(p: [i32; 4]) -> [i32; 4] {
    let t = 0x4000 - p[3];
    let sq = |v: i32| ((2 * v) * (2 * v)) >> 16;
    p.map(|c| (sq(c + t) - sq(t)).max(0))
}

/// Version 1 subtracts a quarter of summed channel deficits from
/// max(3c - 2a, 0), with doubled alpha.
pub(crate) fn ver1_q14(p: [i32; 4]) -> [i32; 4] {
    let a = p[3];
    let short: i32 = (0..3).map(|c| (2 * a - 3 * p[c]).max(0)).sum();
    let col = |c: i32| ((3 * c - 2 * a).max(0) - (short >> 2)).max(0);
    [col(p[0]), col(p[1]), col(p[2]), 2 * a]
}

/// Shift channels toward white while retaining alpha.
fn light_q14(p: [i32; 4]) -> [i32; 4] {
    let [c0, c1, c2, a] = p;
    let l = |c: i32| ((((3 * c + a) & 0xffff) >> 2) + c).min(a);
    [l(c0), l(c1), l(c2), a]
}

/// Move toward a clamped target by a Q14 weight.
pub(crate) fn toward_q14(p: [i32; 4], target: [i32; 4], w: i32) -> [i32; 4] {
    let mut out = p;
    for i in 0..4 {
        let diff = target[i].clamp(0, 0x4000) - p[i];
        out[i] = p[i] + ((diff * w) >> 14);
    }
    out
}

/// Apply paper to paired float pixels and values via Q14, retaining transparent pixels.
pub fn apply(buf: &mut [[f32; 4]], vals: &[u8], strength: u16, fx: u8) {
    for (px, &g) in buf.iter_mut().zip(vals) {
        if px[3] <= 0.0 {
            continue;
        }
        let q = px.map(|v| (v * 16384.0).round() as i32);
        let r = apply_q14_fx(q, g, strength, fx);
        *px = r.map(|v| v as f32 / 16384.0);
    }
}
