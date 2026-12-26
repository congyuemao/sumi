// A tile's composite: a program from sumi-core (`Document::tile_program`)
// run for every pixel, with the
// composite and the clipping source kept in registers.
//
// Stored pixels are exact 15-bit integers. Working pixels stay f32, just
// like sumi-core: rounding to the storage grid between layers is incorrect.
// The blend formulas follow sumi-core's `blend::composite` term by term
// (blend modes numbered in `BlendMode`'s declaration order); the per-channel
// functions were first written in WGSL by GrazySAI (gpu_composite.rs, MIT,
// Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md).

struct Params {
    paper: vec4<f32>,
    width: u32,
    height: u32,
    unused: u32,
    flags: u32,
    ops: array<u32>,
}
@group(0) @binding(0) var tiles: texture_2d<u32>;
@group(0) @binding(1) var<storage, read> params: Params;
// the tile's own texture; the window draws it as it is
@group(0) @binding(2) var output: texture_storage_2d<rgba8unorm, write>;

const NONE: u32 = 0xffffffffu;
const DEPTH: u32 = 12u;

fn dodge(b: f32, s: f32) -> f32 {
    if b <= 0.0 { return 0.0; }
    if s >= 1.0 { return 1.0; }
    return min(b / (1.0 - s), 1.0);
}
fn burn(b: f32, s: f32) -> f32 {
    if b >= 1.0 { return 1.0; }
    if s <= 0.0 { return 0.0; }
    return 1.0 - min((1.0 - b) / s, 1.0);
}
fn hard(b: f32, s: f32) -> f32 {
    if s <= 0.5 { return b * 2.0 * s; }
    let s2 = 2.0 * s - 1.0;
    return b + s2 - b * s2;
}
fn vivid(b: f32, s: f32) -> f32 {
    if s <= 0.5 { return burn(b, 2.0 * s); }
    return dodge(b, 2.0 * s - 1.0);
}

// `blend::channel`: b backdrop, s layer, both straight. One return at the
// end: D3D's FXC rejects a switch whose cases all return.
fn soft(b: f32, s: f32) -> f32 {
    if s <= 0.5 { return b - (1.0 - 2.0 * s) * b * (1.0 - b); }
    var d = sqrt(b);
    if b <= 0.25 { d = ((16.0 * b - 12.0) * b + 4.0) * b; }
    return b + (2.0 * s - 1.0) * (d - b);
}
fn divide(b: f32, s: f32) -> f32 {
    if s <= 0.0 { return 1.0; }
    return min(b / s, 1.0);
}
fn pin(b: f32, s: f32) -> f32 {
    if s <= 0.5 { return min(b, 2.0 * s); }
    return max(b, 2.0 * s - 1.0);
}
fn channel(m: u32, b: f32, s: f32) -> f32 {
    // 27u, 28u: hard mix
    var r = select(0.0, 1.0, b + s >= 1.0);
    switch m {
        case 0u, 30u, 31u, 32u, 33u: { r = s; }
        case 1u: { r = b * s; }
        case 2u: { r = b + s - b * s; }
        case 3u: { r = hard(s, b); }
        case 4u, 18u: { r = min(b, s); }
        case 5u, 19u: { r = max(b, s); }
        case 6u, 22u: { r = dodge(b, s); }
        case 7u, 21u: { r = burn(b, s); }
        case 8u, 16u: { r = min(b + s, 1.0); }
        case 9u, 17u: { r = max(b + s - 1.0, 0.0); }
        case 10u: { r = hard(b, s); }
        case 11u: { r = soft(b, s); }
        case 12u, 29u: { r = abs(b - s); }
        case 13u: { r = b + s - 2.0 * b * s; }
        case 14u: { r = max(b - s, 0.0); }
        case 15u: { r = divide(b, s); }
        case 20u, 25u: { r = clamp(b + 2.0 * s - 1.0, 0.0, 1.0); }
        case 23u, 24u: { r = vivid(b, s); }
        case 26u: { r = pin(b, s); }
        default: {}
    }
    return r;
}
fn channels(m: u32, b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    return vec3(channel(m, b.r, s.r), channel(m, b.g, s.g), channel(m, b.b, s.b));
}

// `blend::non_separable` (W3C Hue, Saturation, Color, Luminosity).
fn lum(c: vec3<f32>) -> f32 { return 0.30 * c.r + 0.59 * c.g + 0.11 * c.b; }
fn lowest(c: vec3<f32>) -> f32 { return min(min(c.r, c.g), c.b); }
fn highest(c: vec3<f32>) -> f32 { return max(max(c.r, c.g), c.b); }
fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum(c);
    let n = lowest(c);
    let x = highest(c);
    var v = c;
    // `blend::non_separable`'s guards: a gray just outside 0..=1 is not
    // scaled (it divided 0 by 0)
    if n < 0.0 && l > n { v = vec3(l) + (v - vec3(l)) * l / (l - n); }
    if x > 1.0 && x > l { v = vec3(l) + (v - vec3(l)) * (1.0 - l) / (x - l); }
    return clamp(v, vec3(0.0), vec3(1.0));
}
fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> { return clip_color(c + vec3(l - lum(c))); }
fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let n = lowest(c);
    let x = highest(c);
    if x <= n { return vec3(0.0); }
    return (c - vec3(n)) * s / (x - n);
}
fn non_separable(m: u32, b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    if m == 30u { return set_lum(set_sat(s, highest(b) - lowest(b)), lum(b)); }
    if m == 31u { return set_lum(set_sat(b, highest(s) - lowest(s)), lum(b)); }
    if m == 32u { return set_lum(s, lum(b)); }
    return set_lum(b, lum(s));
}

// `blend::composite`: premultiplied `src` onto premultiplied `dst` with
// layer opacity `op`. The checks come in sumi-core's order, except that the
// Normal / transparent-backdrop case is taken first (every case before it
// there needs an opaque-ish backdrop). `channels` is called in one place:
// D3D's FXC inlines every call, and each call site costs compile time.
fn composite(dst: vec4<f32>, src: vec4<f32>, op: f32, m: u32) -> vec4<f32> {
    let sa = src.a * op;
    if sa <= 0.0 { return dst; }
    let da = dst.a;
    let oa = sa + da - sa * da;
    // Shine and Shade work on premultiplied color
    if m == 16u {
        return vec4(min(dst.rgb + src.rgb * op, vec3(oa)), oa);
    }
    if m == 0u || da <= 0.0 {
        return vec4(src.rgb * op + dst.rgb * (1.0 - sa), oa);
    }
    // Multiply, Screen, Overlay and Linear Dodge, the commonest after
    // Normal, with the straight-color divisions cancelled (sumi-core's terms
    // rearranged, as the first GPU prototype had them; equal up to float
    // rounding). The general path below costs 2–3 times as much.
    if m == 1u || m == 2u || m == 3u || m == 8u {
        let s = src.rgb * op;
        let b = dst.rgb;
        var mixed = b * s;
        if m == 2u {
            mixed = b * sa + s * da - b * s;
        } else if m == 3u {
            mixed = select(vec3(sa * da) - 2.0 * (vec3(da) - b) * (vec3(sa) - s),
                s * 2.0 * b, b * 2.0 <= vec3(da));
        } else if m == 8u {
            mixed = min(b * sa + s * da, vec3(sa * da));
        }
        return vec4((1.0 - da) * s + (1.0 - sa) * b + mixed, oa);
    }
    if m == 17u {
        let lack = vec3(sa) - src.rgb * op;
        return vec4(max(dst.rgb - lack * da, vec3(0.0)) + src.rgb * op * (1.0 - da), oa);
    }
    let b = dst.rgb / da;
    let c = src.rgb / src.a;
    // Hard Mix and Difference apply opacity as fill
    if m == 12u {
        return vec4(src.rgb * op * (1.0 - da) + da * abs(b - sa * c), oa);
    }
    if m == 27u && sa < 1.0 {
        let mixed = clamp((b - sa * (vec3(1.0) - c)) / (1.0 - sa), vec3(0.0), vec3(1.0));
        return vec4(src.rgb * op * (1.0 - da) + da * mixed, oa);
    }
    if m >= 30u && m <= 33u {
        let mixed = non_separable(m, b, c);
        return vec4(sa * (1.0 - da) * c + da * (1.0 - sa) * b + sa * da * mixed, oa);
    }
    if m == 18u || m == 19u {
        var mixed = b;
        if (lum(c) < lum(b)) == (m == 18u) { mixed = c; }
        return vec4(sa * (1.0 - da) * c + da * (1.0 - sa) * b + sa * da * mixed, oa);
    }
    // the "fill" modes: the layer mixed with the neutral color first
    let fill = m >= 20u && m <= 23u;
    var cm = m;
    var s = c;
    if fill {
        var neutral = 0.5;
        cm = 25u;
        if m == 21u { cm = 7u; neutral = 1.0; }
        if m == 22u { cm = 6u; neutral = 0.0; }
        if m == 23u { cm = 24u; }
        s = vec3(neutral) + (c - vec3(neutral)) * sa;
    }
    let mixed = channels(cm, b, s);
    if m == 27u {
        return vec4(src.rgb * op * (1.0 - da) + da * mixed, oa);
    }
    if fill {
        return vec4(sa * (1.0 - da) * c + da * mixed, oa);
    }
    return vec4(sa * (1.0 - da) * c + da * (1.0 - sa) * b + sa * da * mixed, oa);
}

fn load(slot: u32, p: vec2<u32>) -> vec4<f32> {
    let origin = vec2(slot & 65535u, slot >> 16u);
    return vec4<f32>(textureLoad(tiles, vec2<i32>(p + origin), 0)) / 32768.0;
}

// A kept map's numbers: stored as `(v + 4) × 8192` (cache::MAP_OFFSET,
// MAP_SCALE).
fn load_map(slot: u32, p: vec2<u32>) -> vec4<f32> {
    let origin = vec2(slot & 65535u, slot >> 16u);
    return vec4<f32>(textureLoad(tiles, vec2<i32>(p + origin), 0)) / 8192.0 - 4.0;
}

// `× (1 − mask)`; masks are stored in the red channel.
fn masked(px: vec4<f32>, mask: u32, p: vec2<u32>) -> vec4<f32> {
    if mask == NONE { return px; }
    let v = load(mask, p).r;
    if v > 0.0 { return px * (1.0 - min(v, 1.0)); }
    return px;
}

// `texture::apply` on one premultiplied pixel: Q14 integers (one = 16384),
// the same operations as `texture::apply_q14_fx` and its helpers, shift for
// shift (signed `>>` is arithmetic in both).
// `f32::round`: halves away from zero (WGSL's round goes to even, and
// stored values × 16384 often end in exactly .5).
fn q14(v: f32) -> i32 {
    let x = abs(v) * 16384.0;
    let f = floor(x);
    return i32(sign(v) * (f + select(0.0, 1.0, x - f >= 0.5)));
}
fn toward_q14(p: vec4<i32>, t: vec4<i32>, w: i32) -> vec4<i32> {
    return p + (((clamp(t, vec4(0), vec4(16384)) - p) * w) >> vec4(14u));
}
fn light_q14(p: vec4<i32>) -> vec4<i32> {
    let a = p.w;
    let c = min((((3 * p.rgb + vec3(a)) & vec3(0xffff)) >> vec3(2u)) + p.rgb, vec3(a));
    return vec4(c, a);
}
fn mult_q14(p: vec4<i32>) -> vec4<i32> {
    let t = 16384 - p.w;
    let v = 2 * (p + vec4(t));
    let u = 2 * t;
    return max(((v * v) >> vec4(16u)) - vec4((u * u) >> 16u), vec4(0));
}
fn ver1_q14(p: vec4<i32>) -> vec4<i32> {
    let a = p.w;
    let sh = max(vec3(2 * a) - 3 * p.rgb, vec3(0));
    let short = sh.x + sh.y + sh.z;
    let c = max(max(3 * p.rgb - vec3(2 * a), vec3(0)) - vec3(short >> 2u), vec3(0));
    return vec4(c, 2 * a);
}
fn dense_q14(p: vec4<i32>, gray: bool) -> vec4<i32> {
    let a = p.w;
    let mn = min(min(p.r, p.g), p.b);
    let mx = max(max(p.r, p.g), p.b);
    var d = 0;
    if gray { d = (mx - mn) >> 3u; }
    let cp = max(p.rgb - vec3(d), vec3(0));
    let col = 2 * cp - min(vec3(a >> 1u), min(2 * (vec3(mx) - cp), vec3(0x7fff)));
    let alpha = a + ((min(a, mx) + a) >> 1u);
    let e = max(alpha - 16384, 0);
    return vec4(col - vec3(e), alpha - e);
}
fn paper_q14(p: vec4<i32>, g: i32, strength: i32, fx: u32) -> vec4<i32> {
    if all(p <= vec4(0)) { return p; }
    let one = 16384;
    let s = min(strength, 100) * one / 100;
    let t = (g * 257) >> 1u;
    let k = (((t - one) * s) >> 16u) * 2;
    let w = abs(k);
    var out = p;
    if fx == 2u {
        let a = p.w;
        let d = select(vec3(a), vec3(2 * a) - p.rgb, k < 0);
        out = vec4(clamp(p.rgb + (((d * k) >> vec3(16u)) << vec3(1u)), vec3(0), vec3(a)), a);
    } else if fx == 3u {
        if k < 0 {
            out = toward_q14(p, mult_q14(p), min(2 * w, 0x7fff));
        } else {
            out = toward_q14(p, light_q14(p), w);
        }
    } else if fx == 4u {
        let w4 = (abs(t - one) * 2 * s) >> 16u;
        var goal = light_q14(p);
        if t < one { goal = ver1_q14(p); }
        out = max(p + ((((min(goal, vec4(one)) - p) * w4) >> vec4(16u)) << vec4(2u)), vec4(0));
    } else {
        var goal = light_q14(p);
        if k < 0 { goal = dense_q14(p, fx == 0u); }
        out = toward_q14(p, goal, w);
    }
    return out;
}
fn apply_paper(px: vec4<f32>, g: i32, strength: i32, fx: u32) -> vec4<f32> {
    if px.a <= 0.0 { return px; }
    let q = vec4(q14(px.r), q14(px.g), q14(px.b), q14(px.a));
    return vec4<f32>(paper_q14(q, g, strength, fx)) / 16384.0;
}

fn word(i: u32) -> u32 { return params.ops[i]; }
fn value(i: u32) -> f32 { return bitcast<f32>(params.ops[i]); }

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = id.xy;
    var kept_dst: array<vec4<f32>, DEPTH>;
    var kept_src: array<vec4<f32>, DEPTH>;
    var sp = 0u;
    var dst = params.paper;
    var s = vec4(0.0);
    var pc = 0u;
    loop {
        let op = word(pc);
        if op == 0u { break; }
        // what to blend, if anything: `top` onto `dst`, or (clipping) onto
        // `base`'s color taken as opaque, its alpha kept
        var blend = false;
        var clip = false;
        var base = vec4(0.0);
        var top = vec4(0.0);
        var m = 0u;
        var o = 0.0;
        if op == 1u {
            blend = true;
            top = load(word(pc + 1u), p);
            m = word(pc + 2u);
            o = value(pc + 3u);
            pc += 4u;
        } else if op == 2u {
            s = masked(load(word(pc + 1u), p), word(pc + 2u), p);
            pc += 3u;
        } else if op == 3u {
            blend = true;
            clip = true;
            base = s;
            top = masked(load(word(pc + 1u), p), word(pc + 2u), p);
            m = word(pc + 3u);
            o = value(pc + 4u);
            pc += 5u;
        } else if op == 4u {
            blend = true;
            top = s;
            m = word(pc + 1u);
            o = value(pc + 2u);
            pc += 3u;
        } else if op == 5u || op == 6u {
            kept_dst[sp] = dst;
            kept_src[sp] = s;
            sp += 1u;
            if op == 5u { dst = vec4(0.0); }
            pc += 1u;
        } else if op == 7u || op == 8u {
            let t = masked(dst, word(pc + 1u), p);
            sp -= 1u;
            dst = kept_dst[sp];
            if op == 7u {
                s = t;
                pc += 2u;
            } else {
                blend = true;
                clip = true;
                base = kept_src[sp];
                top = t;
                m = word(pc + 2u);
                o = value(pc + 3u);
                pc += 4u;
            }
        } else if op == 9u {
            // the end of a pass-through folder: its content shows by its
            // opacity × (1 − mask) (sumi-core's `pass_through_share`)
            sp -= 1u;
            let kept = kept_dst[sp];
            s = kept_src[sp];
            var k = value(pc + 1u);
            let mask = word(pc + 2u);
            if mask != NONE {
                let v = load(mask, p).r;
                if v > 0.0 { k = k * (1.0 - min(v, 1.0)); }
            }
            dst = kept + (dst - kept) * k;
            pc += 3u;
        } else if op == 11u {
            // a kept composite of everything so far
            dst = load(word(pc + 1u), p);
            pc += 2u;
        } else if op == 12u {
            // a kept map of the layers above: [p0 p1 p2 q0] [q1 q2 r0 r1] [r2 u]
            let a = load_map(word(pc + 1u), p);
            let b = load_map(word(pc + 2u), p);
            let c = load_map(word(pc + 3u), p);
            let al = dst.a;
            dst = vec4(
                a.x * dst.r + a.w * al + b.z,
                a.y * dst.g + b.x * al + b.w,
                a.z * dst.b + b.y * al + c.x,
                c.y * al + 1.0 - c.y,
            );
            pc += 4u;
        } else {
            // 10u: a folder's paper on its content
            let slot = word(pc + 1u);
            let origin = vec2(slot & 65535u, slot >> 16u);
            let g = i32(textureLoad(tiles, vec2<i32>(p + origin), 0).r);
            dst = apply_paper(dst, g, i32(word(pc + 2u)), word(pc + 3u));
            pc += 4u;
        }
        if clip && (base.a <= 0.0 || top.a <= 0.0) {
            s = base;
        } else if blend {
            var under = dst;
            if clip { under = vec4(base.rgb / base.a, 1.0); }
            let mixed = composite(under, top, o, m);
            if clip {
                s = vec4(mixed.rgb * base.a, base.a);
            } else {
                dst = mixed;
            }
        }
    }
    let a = clamp(dst.a, 0.0, 1.0);
    var q = vec4<u32>(0u);
    if a > 0.0 {
        q = vec4<u32>(vec4(clamp(dst.rgb / a, vec3(0.0), vec3(1.0)), a) * 255.0 + 0.5);
    }
    if (params.flags & 1u) != 0u {
        q = vec4<u32>(clamp(dst, vec4(0.0), vec4(1.0)) * 255.0 + 0.5);
        q = vec4(min(q.rgb, vec3(q.a)), q.a);
    }
    if id.x < params.width && id.y < params.height {
        // q / 255 converts back to exactly q: the rounding stays the CPU's
        textureStore(output, p, vec4<f32>(q) / 255.0);
    }
}
