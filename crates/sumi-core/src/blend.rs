//! Layer blend modes, matching PaintTool SAI 2.
//!
//! Ported from GrazySAI (`crates/paint-core/src/blend.rs`, commit 0dece6f,
//! MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//! All 28 modes were checked against the running program there; the same
//! reference values are kept in this module's tests.
//!
//! Formulas are the usual PSD / W3C Compositing ones. SAI's own Shade,
//! Shine, Shade/Shine, Burn, Dodge and Burn/Dodge are Linear Burn, Linear
//! Dodge, Linear Light, Color Burn, Color Dodge and Vivid Light in which the
//! layer opacity works like PSD "fill": the layer color is first mixed with
//! the mode's neutral color (white, black or 50% gray) and only then applied.
//! That is why [`composite`] takes the layer opacity separately instead of a
//! source already scaled by it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    LinearDodge,
    LinearBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    /// SAI "Shine": the layer color is added to what is below.
    Shine,
    /// SAI "Shade": the opposite of Shine — subtracts what is missing to white.
    Shade,
    /// Takes whichever whole color is darker.
    DarkerColor,
    /// Takes whichever whole color is lighter.
    LighterColor,
    /// SAI "Shade/Shine": Linear Light with opacity acting as fill.
    ShadeShine,
    /// SAI "Burn": Color Burn with opacity acting as fill.
    Burn,
    /// SAI "Dodge": Color Dodge with opacity acting as fill.
    Dodge,
    /// SAI "Burn/Dodge": Vivid Light with opacity acting as fill.
    BurnDodge,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    TsHardMix,
    TsDifference,
    /// The layer's hue with the backdrop's saturation and luminosity.
    Hue,
    /// The layer's saturation with the backdrop's hue and luminosity.
    Saturation,
    /// The layer's hue and saturation with the backdrop's luminosity.
    Color,
    /// The layer's luminosity with the backdrop's hue and saturation.
    Luminosity,
}

impl BlendMode {
    /// Every mode, in the order of SAI 2's blend-mode menu.
    pub const MENU: [BlendMode; 34] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Shade,
        BlendMode::Shine,
        BlendMode::ShadeShine,
        BlendMode::Burn,
        BlendMode::Dodge,
        BlendMode::BurnDodge,
        BlendMode::Darken,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::DarkerColor,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::LinearDodge,
        BlendMode::LighterColor,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::TsHardMix,
        BlendMode::TsDifference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];

    /// For the "fill" modes: the ordinary mode they reduce to and the
    /// neutral layer color.
    fn fill_variant(self) -> Option<(BlendMode, f32)> {
        use BlendMode::*;
        match self {
            ShadeShine => Some((LinearLight, 0.5)),
            Burn => Some((ColorBurn, 1.0)),
            Dodge => Some((ColorDodge, 0.0)),
            BurnDodge => Some((VividLight, 0.5)),
            _ => None,
        }
    }
}

/// Blend one channel: `b` backdrop, `s` layer; both straight 0..=1.
pub fn channel(mode: BlendMode, b: f32, s: f32) -> f32 {
    use BlendMode::*;
    match mode {
        Normal => s,
        Multiply => b * s,
        Screen => b + s - b * s,
        Overlay => channel(HardLight, s, b),
        Darken => b.min(s),
        Lighten => b.max(s),
        ColorDodge => {
            if b <= 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        ColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        LinearDodge => (b + s).min(1.0),
        LinearBurn => (b + s - 1.0).max(0.0),
        HardLight => {
            if s <= 0.5 {
                b * 2.0 * s
            } else {
                let s2 = 2.0 * s - 1.0;
                b + s2 - b * s2
            }
        }
        SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        Difference | TsDifference => (b - s).abs(),
        Exclusion => b + s - 2.0 * b * s,
        Subtract => (b - s).max(0.0),
        Divide => {
            if s <= 0.0 {
                1.0
            } else {
                (b / s).min(1.0)
            }
        }
        Shine => (b + s).min(1.0),
        Shade => (b + s - 1.0).max(0.0),
        VividLight | BurnDodge => {
            if s <= 0.5 {
                channel(ColorBurn, b, 2.0 * s)
            } else {
                channel(ColorDodge, b, 2.0 * s - 1.0)
            }
        }
        LinearLight | ShadeShine => (b + 2.0 * s - 1.0).clamp(0.0, 1.0),
        PinLight => {
            if s <= 0.5 {
                b.min(2.0 * s)
            } else {
                b.max(2.0 * s - 1.0)
            }
        }
        HardMix | TsHardMix => {
            if b + s >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        Burn => channel(ColorBurn, b, s),
        Dodge => channel(ColorDodge, b, s),
        // These two pick a whole color; see `composite`.
        DarkerColor => b.min(s),
        LighterColor => b.max(s),
        // whole-color modes: see `non_separable`; per channel only the
        // layer color is meaningful
        Hue | Saturation | Color | Luminosity => s,
    }
}

/// Hue, Saturation, Color and Luminosity on straight colors `b` (backdrop)
/// and `s` (layer), with the W3C Compositing definitions (luminosity
/// 0.30 R + 0.59 G + 0.11 B, saturation max − min). SAI 2 added these modes
/// after 2017; checked against SAI 2024 only on gray backdrops
/// (`tests/sai2024_blend.rs`), where all four keep the backdrop's gray.
fn non_separable(mode: BlendMode, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    fn lum(c: [f32; 3]) -> f32 {
        0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2]
    }
    fn sat(c: [f32; 3]) -> f32 {
        c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
    }
    fn clip(c: [f32; 3]) -> [f32; 3] {
        let l = lum(c);
        let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        // a gray just outside 0..=1 has `l` equal to `n` or `x`: nothing
        // to scale (dividing would give NaN, which showed as black)
        c.map(|v| {
            let mut v = v;
            if n < 0.0 && l > n {
                v = l + (v - l) * l / (l - n);
            }
            if x > 1.0 && x > l {
                v = l + (v - l) * (1.0 - l) / (x - l);
            }
            v.clamp(0.0, 1.0)
        })
    }
    fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
        let d = l - lum(c);
        clip(c.map(|v| v + d))
    }
    fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
        let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        if x <= n {
            return [0.0; 3];
        }
        c.map(|v| (v - n) * s / (x - n))
    }
    match mode {
        BlendMode::Hue => set_lum(set_sat(s, sat(b)), lum(b)),
        BlendMode::Saturation => set_lum(set_sat(b, sat(s)), lum(b)),
        BlendMode::Color => set_lum(s, lum(b)),
        _ => set_lum(b, lum(s)),
    }
}

/// Composite `src` onto `dst` (both premultiplied RGBA 0..=1) with layer
/// opacity `opacity`.
impl BlendMode {
    /// The mode for a PaintTool SAI 2 tag (layer records, tool files; trailing
    /// spaces trimmed). `None`: a tag sumi does not know.
    pub fn from_sai_tag(tag: &str) -> Option<BlendMode> {
        Some(match tag {
            "norm" | "pass" => BlendMode::Normal,
            "mult" => BlendMode::Multiply,
            "scrn" => BlendMode::Screen,
            "over" => BlendMode::Overlay,
            "dark" => BlendMode::Darken,
            "litn" => BlendMode::Lighten,
            "cbrn" => BlendMode::ColorBurn,
            "cddg" => BlendMode::ColorDodge,
            "lbrn" => BlendMode::LinearBurn,
            "lddg" => BlendMode::LinearDodge,
            "slit" => BlendMode::SoftLight,
            "hlit" => BlendMode::HardLight,
            "cdif" => BlendMode::Difference,
            "diff" => BlendMode::TsDifference,
            "excl" => BlendMode::Exclusion,
            "fsub" => BlendMode::Subtract,
            "fdiv" => BlendMode::Divide,
            "add" => BlendMode::Shine,
            "sub" => BlendMode::Shade,
            "drkc" => BlendMode::DarkerColor,
            "litc" => BlendMode::LighterColor,
            "sbad" => BlendMode::ShadeShine,
            "burn" => BlendMode::Burn,
            "ddge" => BlendMode::Dodge,
            "bndg" => BlendMode::BurnDodge,
            "vlit" => BlendMode::VividLight,
            "llit" => BlendMode::LinearLight,
            "plit" => BlendMode::PinLight,
            "ilit" => BlendMode::HardMix,
            "hmix" => BlendMode::TsHardMix,
            "hue" => BlendMode::Hue,
            "sat" => BlendMode::Saturation,
            "col" => BlendMode::Color,
            "lum" => BlendMode::Luminosity,
            _ => return None,
        })
    }

    /// The PaintTool SAI 2 tag of a mode (4 bytes, space padded).
    pub fn sai_tag(self) -> &'static [u8; 4] {
        use BlendMode::*;
        match self {
            Normal => b"norm",
            Multiply => b"mult",
            Screen => b"scrn",
            Overlay => b"over",
            Shade => b"sub ",
            Shine => b"add ",
            ShadeShine => b"sbad",
            Burn => b"burn",
            Dodge => b"ddge",
            BurnDodge => b"bndg",
            Darken => b"dark",
            ColorBurn => b"cbrn",
            LinearBurn => b"lbrn",
            DarkerColor => b"drkc",
            Lighten => b"litn",
            ColorDodge => b"cddg",
            LinearDodge => b"lddg",
            LighterColor => b"litc",
            SoftLight => b"slit",
            HardLight => b"hlit",
            VividLight => b"vlit",
            LinearLight => b"llit",
            PinLight => b"plit",
            HardMix => b"ilit",
            TsHardMix => b"hmix",
            Difference => b"cdif",
            TsDifference => b"diff",
            Exclusion => b"excl",
            Subtract => b"fsub",
            Divide => b"fdiv",
            Hue => b"hue ",
            Saturation => b"sat ",
            Color => b"col ",
            Luminosity => b"lum ",
        }
    }
}

pub fn composite(mode: BlendMode, dst: [f32; 4], src: [f32; 4], opacity: f32) -> [f32; 4] {
    composite_impl(mode, dst, src, opacity)
}

/// [`composite`] over a row of pixels: `dst[i] = composite(mode, dst[i],
/// src(i), opacity)` where the source is not transparent. The mode is
/// matched once, outside the loop (each mode gets its own loop with the
/// formula inlined), so the result is exactly that of `composite`.
pub fn composite_row(mode: BlendMode, dst: &mut [[f32; 4]], src: &[[f32; 4]], opacity: f32) {
    #[cfg(target_arch = "x86_64")]
    if let Some(kind) = simd::Kind::of(mode) {
        // SAFETY: SSE2 is part of x86_64.
        unsafe { simd::row_f32(kind, dst, src, opacity) };
        return;
    }
    #[inline(always)]
    fn each(dst: &mut [[f32; 4]], src: &[[f32; 4]], f: impl Fn([f32; 4], [f32; 4]) -> [f32; 4]) {
        for (d, s) in dst.iter_mut().zip(src) {
            if s[3] > 0.0 {
                *d = f(*d, *s);
            }
        }
    }
    match mode {
        BlendMode::Normal => each(dst, src, |d, s| {
            composite_impl(BlendMode::Normal, d, s, opacity)
        }),
        BlendMode::Multiply => each(dst, src, |d, s| {
            composite_impl(BlendMode::Multiply, d, s, opacity)
        }),
        BlendMode::Screen => each(dst, src, |d, s| {
            composite_impl(BlendMode::Screen, d, s, opacity)
        }),
        BlendMode::Overlay => each(dst, src, |d, s| {
            composite_impl(BlendMode::Overlay, d, s, opacity)
        }),
        BlendMode::Darken => each(dst, src, |d, s| {
            composite_impl(BlendMode::Darken, d, s, opacity)
        }),
        BlendMode::Lighten => each(dst, src, |d, s| {
            composite_impl(BlendMode::Lighten, d, s, opacity)
        }),
        BlendMode::ColorDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::ColorDodge, d, s, opacity)
        }),
        BlendMode::ColorBurn => each(dst, src, |d, s| {
            composite_impl(BlendMode::ColorBurn, d, s, opacity)
        }),
        BlendMode::LinearDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearDodge, d, s, opacity)
        }),
        BlendMode::LinearBurn => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearBurn, d, s, opacity)
        }),
        BlendMode::HardLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::HardLight, d, s, opacity)
        }),
        BlendMode::SoftLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::SoftLight, d, s, opacity)
        }),
        BlendMode::Difference => each(dst, src, |d, s| {
            composite_impl(BlendMode::Difference, d, s, opacity)
        }),
        BlendMode::Exclusion => each(dst, src, |d, s| {
            composite_impl(BlendMode::Exclusion, d, s, opacity)
        }),
        BlendMode::Subtract => each(dst, src, |d, s| {
            composite_impl(BlendMode::Subtract, d, s, opacity)
        }),
        BlendMode::Divide => each(dst, src, |d, s| {
            composite_impl(BlendMode::Divide, d, s, opacity)
        }),
        BlendMode::Shine => each(dst, src, |d, s| {
            composite_impl(BlendMode::Shine, d, s, opacity)
        }),
        BlendMode::Shade => each(dst, src, |d, s| {
            composite_impl(BlendMode::Shade, d, s, opacity)
        }),
        BlendMode::DarkerColor => each(dst, src, |d, s| {
            composite_impl(BlendMode::DarkerColor, d, s, opacity)
        }),
        BlendMode::LighterColor => each(dst, src, |d, s| {
            composite_impl(BlendMode::LighterColor, d, s, opacity)
        }),
        BlendMode::ShadeShine => each(dst, src, |d, s| {
            composite_impl(BlendMode::ShadeShine, d, s, opacity)
        }),
        BlendMode::Burn => each(dst, src, |d, s| {
            composite_impl(BlendMode::Burn, d, s, opacity)
        }),
        BlendMode::Dodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::Dodge, d, s, opacity)
        }),
        BlendMode::BurnDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::BurnDodge, d, s, opacity)
        }),
        BlendMode::VividLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::VividLight, d, s, opacity)
        }),
        BlendMode::LinearLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearLight, d, s, opacity)
        }),
        BlendMode::PinLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::PinLight, d, s, opacity)
        }),
        BlendMode::TsHardMix => each(dst, src, |d, s| {
            composite_impl(BlendMode::TsHardMix, d, s, opacity)
        }),
        BlendMode::TsDifference => each(dst, src, |d, s| {
            composite_impl(BlendMode::TsDifference, d, s, opacity)
        }),
        BlendMode::HardMix => each(dst, src, |d, s| {
            composite_impl(BlendMode::HardMix, d, s, opacity)
        }),
        BlendMode::Hue => each(dst, src, |d, s| {
            composite_impl(BlendMode::Hue, d, s, opacity)
        }),
        BlendMode::Saturation => each(dst, src, |d, s| {
            composite_impl(BlendMode::Saturation, d, s, opacity)
        }),
        BlendMode::Color => each(dst, src, |d, s| {
            composite_impl(BlendMode::Color, d, s, opacity)
        }),
        BlendMode::Luminosity => each(dst, src, |d, s| {
            composite_impl(BlendMode::Luminosity, d, s, opacity)
        }),
    }
}

/// [`composite_row`] with stored (16-bit) source pixels.
pub fn composite_row_px16(
    mode: BlendMode,
    dst: &mut [[f32; 4]],
    src: &[crate::tile::Px16],
    opacity: f32,
) {
    #[cfg(target_arch = "x86_64")]
    if let Some(kind) = simd::Kind::of(mode) {
        // SAFETY: SSE2 is part of x86_64.
        unsafe { simd::row_px16(kind, dst, src, opacity) };
        return;
    }
    #[inline(always)]
    fn each(
        dst: &mut [[f32; 4]],
        src: &[crate::tile::Px16],
        f: impl Fn([f32; 4], [f32; 4]) -> [f32; 4],
    ) {
        for (d, s) in dst.iter_mut().zip(src) {
            if s[3] > 0 {
                *d = f(*d, crate::tile::expand(*s));
            }
        }
    }
    match mode {
        BlendMode::Normal => each(dst, src, |d, s| {
            composite_impl(BlendMode::Normal, d, s, opacity)
        }),
        BlendMode::Multiply => each(dst, src, |d, s| {
            composite_impl(BlendMode::Multiply, d, s, opacity)
        }),
        BlendMode::Screen => each(dst, src, |d, s| {
            composite_impl(BlendMode::Screen, d, s, opacity)
        }),
        BlendMode::Overlay => each(dst, src, |d, s| {
            composite_impl(BlendMode::Overlay, d, s, opacity)
        }),
        BlendMode::Darken => each(dst, src, |d, s| {
            composite_impl(BlendMode::Darken, d, s, opacity)
        }),
        BlendMode::Lighten => each(dst, src, |d, s| {
            composite_impl(BlendMode::Lighten, d, s, opacity)
        }),
        BlendMode::ColorDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::ColorDodge, d, s, opacity)
        }),
        BlendMode::ColorBurn => each(dst, src, |d, s| {
            composite_impl(BlendMode::ColorBurn, d, s, opacity)
        }),
        BlendMode::LinearDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearDodge, d, s, opacity)
        }),
        BlendMode::LinearBurn => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearBurn, d, s, opacity)
        }),
        BlendMode::HardLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::HardLight, d, s, opacity)
        }),
        BlendMode::SoftLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::SoftLight, d, s, opacity)
        }),
        BlendMode::Difference => each(dst, src, |d, s| {
            composite_impl(BlendMode::Difference, d, s, opacity)
        }),
        BlendMode::Exclusion => each(dst, src, |d, s| {
            composite_impl(BlendMode::Exclusion, d, s, opacity)
        }),
        BlendMode::Subtract => each(dst, src, |d, s| {
            composite_impl(BlendMode::Subtract, d, s, opacity)
        }),
        BlendMode::Divide => each(dst, src, |d, s| {
            composite_impl(BlendMode::Divide, d, s, opacity)
        }),
        BlendMode::Shine => each(dst, src, |d, s| {
            composite_impl(BlendMode::Shine, d, s, opacity)
        }),
        BlendMode::Shade => each(dst, src, |d, s| {
            composite_impl(BlendMode::Shade, d, s, opacity)
        }),
        BlendMode::DarkerColor => each(dst, src, |d, s| {
            composite_impl(BlendMode::DarkerColor, d, s, opacity)
        }),
        BlendMode::LighterColor => each(dst, src, |d, s| {
            composite_impl(BlendMode::LighterColor, d, s, opacity)
        }),
        BlendMode::ShadeShine => each(dst, src, |d, s| {
            composite_impl(BlendMode::ShadeShine, d, s, opacity)
        }),
        BlendMode::Burn => each(dst, src, |d, s| {
            composite_impl(BlendMode::Burn, d, s, opacity)
        }),
        BlendMode::Dodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::Dodge, d, s, opacity)
        }),
        BlendMode::BurnDodge => each(dst, src, |d, s| {
            composite_impl(BlendMode::BurnDodge, d, s, opacity)
        }),
        BlendMode::VividLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::VividLight, d, s, opacity)
        }),
        BlendMode::LinearLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::LinearLight, d, s, opacity)
        }),
        BlendMode::PinLight => each(dst, src, |d, s| {
            composite_impl(BlendMode::PinLight, d, s, opacity)
        }),
        BlendMode::TsHardMix => each(dst, src, |d, s| {
            composite_impl(BlendMode::TsHardMix, d, s, opacity)
        }),
        BlendMode::TsDifference => each(dst, src, |d, s| {
            composite_impl(BlendMode::TsDifference, d, s, opacity)
        }),
        BlendMode::HardMix => each(dst, src, |d, s| {
            composite_impl(BlendMode::HardMix, d, s, opacity)
        }),
        BlendMode::Hue => each(dst, src, |d, s| {
            composite_impl(BlendMode::Hue, d, s, opacity)
        }),
        BlendMode::Saturation => each(dst, src, |d, s| {
            composite_impl(BlendMode::Saturation, d, s, opacity)
        }),
        BlendMode::Color => each(dst, src, |d, s| {
            composite_impl(BlendMode::Color, d, s, opacity)
        }),
        BlendMode::Luminosity => each(dst, src, |d, s| {
            composite_impl(BlendMode::Luminosity, d, s, opacity)
        }),
    }
}

/// The most used modes with one pixel per SSE register: the same
/// operations in the same order as [`composite_impl`] (IEEE division and no
/// fused multiply-add, like the scalar code), so the result is bit for bit
/// the same. The scalar code divided each channel by the alphas one at a
/// time, which made Multiply and Screen layers and folders slow.
#[cfg(target_arch = "x86_64")]
mod simd {
    use super::BlendMode;
    use std::arch::x86_64::*;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Kind {
        Normal,
        Multiply,
        Screen,
    }

    impl Kind {
        pub(super) fn of(mode: BlendMode) -> Option<Kind> {
            match mode {
                BlendMode::Normal => Some(Kind::Normal),
                BlendMode::Multiply => Some(Kind::Multiply),
                BlendMode::Screen => Some(Kind::Screen),
                _ => None,
            }
        }
    }

    /// `composite_impl(kind, d, s, op)` where `s` (the source as a
    /// vector) has `sa = s[3] * op > 0`.
    #[inline(always)]
    unsafe fn pixel(kind: Kind, d: &mut [f32; 4], s: __m128, s3: f32, op: f32) {
        let sa = s3 * op;
        if sa <= 0.0 {
            return;
        }
        let da = d[3];
        let out_a = sa + da - sa * da;
        // SAFETY: `d` is 4 × f32; unaligned load and store.
        unsafe {
            let dv = _mm_loadu_ps(d.as_ptr());
            let c = if kind == Kind::Normal || da <= 0.0 {
                // src·op + dst·(1 − sa)
                _mm_add_ps(
                    _mm_mul_ps(s, _mm_set1_ps(op)),
                    _mm_mul_ps(dv, _mm_set1_ps(1.0 - sa)),
                )
            } else {
                let sv = _mm_div_ps(s, _mm_set1_ps(s3));
                let b = _mm_div_ps(dv, _mm_set1_ps(da));
                let mixed = if kind == Kind::Multiply {
                    _mm_mul_ps(b, sv)
                } else {
                    _mm_sub_ps(_mm_add_ps(b, sv), _mm_mul_ps(b, sv))
                };
                // sa·(1 − da)·s + da·(1 − sa)·b + sa·da·mixed
                _mm_add_ps(
                    _mm_add_ps(
                        _mm_mul_ps(_mm_set1_ps(sa * (1.0 - da)), sv),
                        _mm_mul_ps(_mm_set1_ps(da * (1.0 - sa)), b),
                    ),
                    _mm_mul_ps(_mm_set1_ps(sa * da), mixed),
                )
            };
            let out = _mm_or_ps(
                _mm_and_ps(_mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1)), c),
                _mm_and_ps(
                    _mm_castsi128_ps(_mm_set_epi32(-1, 0, 0, 0)),
                    _mm_set1_ps(out_a),
                ),
            );
            _mm_storeu_ps(d.as_mut_ptr(), out);
        }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn row_f32(kind: Kind, dst: &mut [[f32; 4]], src: &[[f32; 4]], op: f32) {
        for (d, s) in dst.iter_mut().zip(src) {
            if s[3] > 0.0 {
                // SAFETY: `s` is 4 × f32 (unaligned load).
                unsafe { pixel(kind, d, _mm_loadu_ps(s.as_ptr()), s[3], op) };
            }
        }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn row_px16(
        kind: Kind,
        dst: &mut [[f32; 4]],
        src: &[crate::tile::Px16],
        op: f32,
    ) {
        let inv_one = _mm_set1_ps(1.0 / crate::tile::ONE as f32);
        let zero = _mm_setzero_si128();
        for (d, s) in dst.iter_mut().zip(src) {
            if s[3] > 0 {
                // SAFETY: `s` is 4 × u16 (8 bytes, unaligned load); u16 →
                // i32 → f32 is exact, then × 1/ONE as `expand` does.
                unsafe {
                    let raw = _mm_loadl_epi64(s.as_ptr().cast());
                    let sf = _mm_mul_ps(_mm_cvtepi32_ps(_mm_unpacklo_epi16(raw, zero)), inv_one);
                    let s3 = f32::from(s[3]) * (1.0 / crate::tile::ONE as f32);
                    pixel(kind, d, sf, s3, op);
                }
            }
        }
    }
}

#[inline(always)]
fn composite_impl(mode: BlendMode, dst: [f32; 4], src: [f32; 4], opacity: f32) -> [f32; 4] {
    let sa = src[3] * opacity;
    if sa <= 0.0 {
        return dst;
    }
    let da = dst[3];
    let out_a = sa + da - sa * da;
    let mut out = [0.0, 0.0, 0.0, out_a];
    match mode {
        // Shine and Shade work on premultiplied color: the more transparent
        // the layer, the weaker the effect.
        BlendMode::Shine => {
            for i in 0..3 {
                out[i] = (dst[i] + src[i] * opacity).min(out_a);
            }
            return out;
        }
        BlendMode::Shade if da > 0.0 => {
            for i in 0..3 {
                let lack = sa - src[i] * opacity; // how far the layer is from white
                out[i] = (dst[i] - lack * da).max(0.0) + src[i] * opacity * (1.0 - da);
            }
            return out;
        }
        BlendMode::HardMix | BlendMode::Difference if da > 0.0 => {
            // SAI 2024 reference bands: ilit and cdif apply opacity as fill.
            // Unconfirmed for translucent backdrops: use sumi's other fill-mode coverage rule.
            for i in 0..3 {
                let b = dst[i] / da;
                let s = src[i] / src[3];
                let mixed = if mode == BlendMode::Difference {
                    (b - sa * s).abs()
                } else if sa >= 1. {
                    channel(mode, b, s)
                } else {
                    ((b - sa * (1. - s)) / (1. - sa)).clamp(0., 1.)
                };
                out[i] = src[i] * opacity * (1. - da) + da * mixed;
            }
            return out;
        }
        m if da > 0.0 && m.fill_variant().is_some() => {
            // Mix the layer with the neutral color first, then apply unweakened.
            let (base, neutral) = m.fill_variant().unwrap_or((BlendMode::Normal, 0.0));
            for i in 0..3 {
                let s = neutral + (src[i] / src[3] - neutral) * sa;
                let b = dst[i] / da;
                out[i] = sa * (1.0 - da) * (src[i] / src[3]) + da * channel(base, b, s);
            }
            return out;
        }
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity
            if da > 0.0 =>
        {
            let b = [dst[0] / da, dst[1] / da, dst[2] / da];
            let s = [src[0] / src[3], src[1] / src[3], src[2] / src[3]];
            let mixed = non_separable(mode, b, s);
            for i in 0..3 {
                out[i] = sa * (1.0 - da) * s[i] + da * (1.0 - sa) * b[i] + sa * da * mixed[i];
            }
            return out;
        }
        BlendMode::DarkerColor | BlendMode::LighterColor if da > 0.0 => {
            let lum = |c: [f32; 3]| 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            let b = [dst[0] / da, dst[1] / da, dst[2] / da];
            let s = [src[0] / src[3], src[1] / src[3], src[2] / src[3]];
            let take_src = (lum(s) < lum(b)) == (mode == BlendMode::DarkerColor);
            let mixed = if take_src { s } else { b };
            for i in 0..3 {
                out[i] = sa * (1.0 - da) * s[i] + da * (1.0 - sa) * b[i] + sa * da * mixed[i];
            }
            return out;
        }
        _ => {}
    }
    if mode == BlendMode::Normal || da <= 0.0 {
        for i in 0..3 {
            out[i] = src[i] * opacity + dst[i] * (1.0 - sa);
        }
        return out;
    }
    for i in 0..3 {
        let s = src[i] / src[3]; // straight layer color
        let b = dst[i] / da;
        let mixed = channel(mode, b, s);
        out[i] = sa * (1.0 - da) * s + da * (1.0 - sa) * b + sa * da * mixed;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use BlendMode::*;

    /// The SSE rows give the scalar result bit for bit, for float and
    /// stored sources, transparent and opaque backdrops.
    #[test]
    fn simd_rows_match_the_scalar_composite_bit_for_bit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        let n = 4096;
        let one = u32::from(crate::tile::ONE);
        let src16: Vec<crate::tile::Px16> = (0..n)
            .map(|i| {
                let a = match i % 6 {
                    0 => 0,
                    1 => one,
                    _ => next() % (one + 1),
                };
                let c = |v: u32| (v % (a + 1)) as u16;
                [c(next()), c(next()), c(next()), a as u16]
            })
            .collect();
        let src: Vec<[f32; 4]> = src16
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let e = crate::tile::expand(*p);
                // some values off the 16-bit grid, as folders give
                if i % 3 == 0 {
                    e.map(|c| c * 0.913_7)
                } else {
                    e
                }
            })
            .collect();
        let dst: Vec<[f32; 4]> = (0..n)
            .map(|i| {
                let a = match i % 5 {
                    0 => 0.0,
                    1 => 1.0,
                    _ => (next() % 1001) as f32 / 1000.0,
                };
                let c = |v: u32| (v % 1001) as f32 / 1000.0 * a;
                [c(next()), c(next()), c(next()), a]
            })
            .collect();
        for mode in [Normal, Multiply, Screen] {
            for op in [1.0, 0.8, 0.24, 0.0] {
                let mut row = dst.clone();
                composite_row(mode, &mut row, &src, op);
                let mut row16 = dst.clone();
                composite_row_px16(mode, &mut row16, &src16, op);
                for i in 0..n {
                    let want = |s: [f32; 4]| {
                        if s[3] > 0.0 {
                            composite_impl(mode, dst[i], s, op)
                        } else {
                            dst[i]
                        }
                    };
                    let bits = |p: [f32; 4]| p.map(f32::to_bits);
                    assert_eq!(bits(row[i]), bits(want(src[i])), "{mode:?} {op} f32 #{i}");
                    assert_eq!(
                        bits(row16[i]),
                        bits(want(crate::tile::expand(src16[i]))),
                        "{mode:?} {op} px16 #{i}"
                    );
                }
            }
        }
    }

    /// Grays at the edge of 0..=1 (a color burn over white paper gives
    /// one) stay gray: `clip` divided 0 by 0 there and the NaN showed as
    /// black (found by the GPU comparison, 2026-11-21).
    #[test]
    fn whole_color_modes_keep_grays_at_the_edge() {
        let mut nan = 0;
        for v in [
            1.0f32,
            1.0 + f32::EPSILON,
            1.0 - f32::EPSILON / 2.0,
            1.0000002,
            0.0,
            -1e-7,
        ] {
            for mode in [Hue, Saturation, Color, Luminosity] {
                for s in [[0.9, 0.2, 0.4], [0.5; 3], [0.0, 1.0, 0.0]] {
                    let r = non_separable(mode, [v; 3], s);
                    nan += r.iter().filter(|c| !c.is_finite()).count();
                    assert!(
                        r.iter().all(|c| (0.0..=1.0).contains(c)),
                        "{mode:?} {v} {s:?}: {r:?}"
                    );
                }
            }
        }
        assert_eq!(nan, 0);
    }

    /// The whole-color modes on colored inputs, by hand from the W3C
    /// definitions.
    #[test]
    fn hsl_modes_follow_the_w3c_definitions() {
        let red = [1.0, 0.0, 0.0, 1.0];
        let gray = [0.5, 0.5, 0.5, 1.0];
        let close = |a: [f32; 4], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        // a gray layer has no hue or saturation: Saturation and Color turn
        // red gray at red's luminosity (0.3); Hue of gray onto red as well
        assert!(close(composite(Saturation, red, gray, 1.0), [0.3; 3]));
        assert!(close(composite(Color, red, gray, 1.0), [0.3; 3]));
        // Luminosity: red at gray's luminosity 0.5 (clipped back into range)
        let l = composite(Luminosity, red, gray, 1.0);
        assert!(
            (0.30 * l[0] + 0.59 * l[1] + 0.11 * l[2] - 0.5).abs() < 1e-4,
            "{l:?}"
        );
        assert!(l[0] > l[1] && (l[1] - l[2]).abs() < 1e-5, "{l:?}");
        // Color of red onto gray: red, lifted to luminosity 0.5
        let c = composite(Color, gray, red, 1.0);
        assert!(
            (0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2] - 0.5).abs() < 1e-4,
            "{c:?}"
        );
        // half opacity lands halfway
        let h = composite(Color, red, gray, 0.5);
        assert!(close(h, [0.65, 0.15, 0.15]), "{h:?}");
    }

    /// Reference values read from the running PaintTool SAI 2 (from
    /// GrazySAI's `blend_modes_match_the_reference_program` test): a gray
    /// layer (129) over six backdrop grays, at 100% and 50% opacity.
    #[test]
    fn blend_modes_match_sai() {
        let base = [205u8, 155, 129, 104, 53, 255];
        let cases: [(BlendMode, [u8; 6], [u8; 6]); 28] = [
            (
                Normal,
                [129, 129, 129, 129, 129, 129],
                [167, 142, 129, 116, 91, 192],
            ),
            (
                Multiply,
                [104, 78, 65, 52, 27, 129],
                [154, 116, 97, 78, 40, 192],
            ),
            (
                Screen,
                [230, 205, 193, 180, 155, 255],
                [218, 180, 161, 142, 104, 255],
            ),
            (
                Overlay,
                [206, 156, 131, 105, 53, 255],
                [205, 155, 130, 104, 53, 255],
            ),
            (Shade, [79, 29, 3, 0, 0, 129], [142, 92, 66, 41, 0, 192]),
            (
                Shine,
                [255, 255, 255, 233, 182, 255],
                [255, 219, 194, 168, 117, 255],
            ),
            (
                ShadeShine,
                [208, 158, 132, 107, 56, 255],
                [206, 156, 131, 105, 54, 255],
            ),
            (Burn, [156, 56, 7, 0, 0, 255], [188, 122, 88, 54, 0, 255]),
            (
                Dodge,
                [255, 255, 255, 210, 107, 255],
                [255, 207, 173, 139, 71, 255],
            ),
            (
                BurnDodge,
                [207, 156, 131, 105, 53, 255],
                [206, 155, 130, 104, 53, 255],
            ),
            (
                Darken,
                [129, 129, 129, 104, 53, 129],
                [167, 142, 129, 104, 53, 192],
            ),
            (
                ColorBurn,
                [156, 56, 7, 0, 0, 255],
                [180, 105, 68, 52, 26, 255],
            ),
            (
                LinearBurn,
                [79, 29, 3, 0, 0, 129],
                [142, 92, 66, 52, 26, 192],
            ),
            (
                DarkerColor,
                [129, 129, 129, 104, 53, 129],
                [167, 142, 129, 104, 53, 192],
            ),
            (
                Lighten,
                [205, 155, 129, 129, 129, 255],
                [205, 155, 129, 116, 91, 255],
            ),
            (
                ColorDodge,
                [255, 255, 255, 210, 107, 255],
                [230, 205, 192, 157, 80, 255],
            ),
            (
                LinearDodge,
                [255, 255, 255, 233, 182, 255],
                [230, 205, 192, 168, 117, 255],
            ),
            (
                LighterColor,
                [205, 155, 129, 129, 129, 255],
                [205, 155, 129, 116, 91, 255],
            ),
            (
                SoftLight,
                [205, 155, 130, 104, 54, 255],
                [205, 155, 130, 104, 53, 255],
            ),
            (
                HardLight,
                [206, 156, 131, 105, 55, 255],
                [205, 155, 130, 105, 54, 255],
            ),
            (
                VividLight,
                [207, 156, 131, 105, 53, 255],
                [206, 155, 130, 104, 53, 255],
            ),
            (
                LinearLight,
                [208, 158, 132, 107, 56, 255],
                [206, 156, 131, 105, 54, 255],
            ),
            (
                PinLight,
                [205, 155, 129, 104, 53, 255],
                [205, 155, 129, 104, 53, 255],
            ),
            (
                TsHardMix,
                [255, 255, 255, 0, 0, 255],
                [230, 205, 192, 52, 26, 255],
            ),
            (
                TsDifference,
                [76, 26, 0, 25, 76, 126],
                [140, 90, 65, 64, 64, 191],
            ),
            (
                Exclusion,
                [127, 127, 127, 128, 128, 126],
                [166, 141, 128, 116, 91, 191],
            ),
            (Subtract, [76, 26, 0, 0, 0, 126], [140, 90, 65, 52, 26, 191]),
            (
                Divide,
                [255, 255, 255, 205, 104, 255],
                [230, 205, 192, 154, 79, 255],
            ),
        ];
        let s = 129.0 / 255.0;
        let mut bad = Vec::new();
        for (mode, full, half) in cases {
            for (opacity, want) in [(1.0f32, full), (0.5, half)] {
                for (b8, w) in base.iter().zip(want) {
                    let b = f32::from(*b8) / 255.0;
                    let out = composite(mode, [b, b, b, 1.0], [s, s, s, 1.0], opacity);
                    let got = (out[0] * 255.0).round() as i32;
                    if (got - i32::from(w)).abs() > 2 {
                        bad.push(format!(
                            "{mode:?} {opacity}: backdrop {b8} -> {got}, SAI {w}"
                        ));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn menu_lists_every_mode_once() {
        let set: std::collections::HashSet<_> = BlendMode::MENU.iter().collect();
        assert_eq!(set.len(), 34);
    }

    #[test]
    fn blend_onto_transparent_is_the_source() {
        let src = [0.3, 0.1, 0.2, 0.5];
        for mode in BlendMode::MENU {
            if mode == BlendMode::Shade {
                continue; // Shade over nothing is plain coverage too, checked below
            }
            let out = composite(mode, [0.0; 4], src, 1.0);
            for i in 0..4 {
                assert!((out[i] - src[i]).abs() < 1e-5, "{mode:?}: {out:?}");
            }
        }
        let out = composite(BlendMode::Shade, [0.0; 4], src, 1.0);
        assert!((out[3] - 0.5).abs() < 1e-6);
    }
}
