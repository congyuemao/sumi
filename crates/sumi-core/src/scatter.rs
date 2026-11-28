//! Ported from GrazySAI (`crates/paint-core/src/scatter.rs`, `crates/paint-core/src/dynamics.rs`, `crates/paint-core/src/stroke.rs`, `crates/paint-brush/src/sai2_tool.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//! Pure scatter placement and color model, calibrated in GrazySAI (its docs/41).
//! Offsets are uniform across the stroke, or independently along both axes (a square).
//! Gaussian offsets use sigma 0.44 times the scatter reach, clipped to 1.3 times it.
//! The caller applies scaling, spacing, pressure/absolute size, integer positioning,
//! and chooses stroke versus shape color seeds according to `each_shape`.
//! Scatter BMP indices are coverage: 0 is empty and 255 is full paint, without inversion.
//! The inspected star and several plant/water assets have zero corners/background;
//! their identity gray palettes and white foreground agree with GrazySAI's direct copy.

use crate::texture::Texture;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
/// Auto and Direction follow stroke heading because this model has no pen tilt.
pub enum AngleControl {
    None,

    #[default]
    Auto,

    Direction,
    Random,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
/// SAI settings: fractions except radians, count, and dimensionless width/height ratio.
/// Scaling is 0.01..=10; spacing is 0.01..=10; ratio is 0.01..=100.
pub struct ScatterParams {
    /// Asset stem; empty means no external picture was selected.
    pub shape: String,
    /// Step as a fraction of shape size; the stroke engine schedules these steps.
    pub spacing: f32,
    pub angle_control: AngleControl,

    pub angle: f32,

    pub angle_jitter: f32,

    /// Shape size relative to brush size, applied by the caller after size jitter.
    pub scaling: f32,
    pub size_jitter: f32,

    pub scattering: f32,

    pub ratio: f32,
    pub ratio_jitter: f32,

    pub count: u8,
    pub count_jitter: f32,
    pub all_directions: bool,
    pub gaussian: bool,

    /// Ask the caller to use the unpressured base size.
    pub absolute_size: bool,

    /// Ask the caller to snap final centres, after adding placement offsets.
    pub int_position: bool,

    pub fg_bg_jitter: f32,
    pub hue_jitter: f32,
    pub sat_jitter: f32,
    pub bri_jitter: f32,

    /// Use each placement color seed; otherwise use one seed for the whole stroke.
    pub each_shape: bool,
    /// Use area sampling for reduced pictures.
    #[serde(default)]
    pub high_quality: bool,
}

impl Default for ScatterParams {
    fn default() -> Self {
        Self {
            shape: String::new(),
            spacing: 0.25,
            angle_control: AngleControl::Auto,
            angle: 0.0,
            angle_jitter: 0.0,
            scaling: 1.0,
            size_jitter: 0.0,
            scattering: 0.0,
            ratio: 1.0,
            ratio_jitter: 0.0,
            count: 1,
            count_jitter: 0.0,
            all_directions: false,
            gaussian: false,
            absolute_size: false,
            int_position: false,
            fg_bg_jitter: 0.0,
            hue_jitter: 0.0,
            sat_jitter: 0.0,
            bri_jitter: 0.0,
            each_shape: false,
            high_quality: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// One placement: canvas offsets, size multiplier (before scaling), radians, and axis squash.
pub struct ScatterShape {
    pub dx: f32,
    pub dy: f32,
    pub size: f32,
    pub angle: f32,
    pub ratio: f32,
    pub color_seed: u64,
}

impl ScatterParams {
    /// Allow the caller to skip color conversion when all jitter is disabled.
    pub fn has_color_jitter(&self) -> bool {
        self.fg_bg_jitter > 0.0
            || self.hue_jitter > 0.0
            || self.sat_jitter > 0.0
            || self.bri_jitter > 0.0
    }

    /// Deterministic placements for dab `n`: offsets use brush diameter in pixels.
    /// Size is the multiplier `1 - size_jitter * u`, before brush size and scaling.
    /// Ratios above one swap the squashed axis by adding a quarter turn.
    pub fn shapes(&self, seed: u64, n: u64, diameter: f32, heading: f32) -> Vec<ScatterShape> {
        let base = seed ^ n.wrapping_mul(0x2545_f491_4f6c_dd1d);
        let mut k = 0u64;
        let mut rnd = || {
            k += 1;
            hash01(base.wrapping_add(k.wrapping_mul(0x9e37_79b9)))
        };
        let count = self.count.clamp(1, 20) as f32;
        let drop = (rnd() * self.count_jitter.clamp(0.0, 1.0) * (count - 1.0)).round();
        let count = (count - drop).max(1.0) as usize;
        let reach = self.scattering.clamp(0.0, 2.0) * diameter;
        let (s, c) = heading.sin_cos();
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let off = |r: &mut dyn FnMut() -> f32| -> f32 {
                if reach <= 0.0 {
                    return 0.0;
                }
                if self.gaussian {
                    // Box-Muller, clipped so rare draws cannot place shapes far away.
                    let (u1, u2) = (r().max(1e-6), r());
                    let g = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
                    (g * 0.44).clamp(-1.3, 1.3) * reach
                } else {
                    (r() * 2.0 - 1.0) * reach
                }
            };
            let across = off(&mut rnd);
            let along = if self.all_directions {
                off(&mut rnd)
            } else {
                0.0
            };
            let size = 1.0 - self.size_jitter.clamp(0.0, 1.0) * rnd();
            let turn = match self.angle_control {
                AngleControl::None => 0.0,
                AngleControl::Random => rnd() * std::f32::consts::TAU,
                AngleControl::Auto | AngleControl::Direction => heading,
            };
            let angle = self.angle
                + turn
                + (rnd() * 2.0 - 1.0) * self.angle_jitter.clamp(0.0, 1.0) * std::f32::consts::PI;
            let r =
                self.ratio.clamp(0.01, 100.0) * (1.0 - self.ratio_jitter.clamp(0.0, 1.0) * rnd());

            let (ratio, angle) = if r <= 1.0 {
                (r, angle)
            } else {
                (1.0 / r, angle + std::f32::consts::FRAC_PI_2)
            };
            let color_seed = (rnd().to_bits() as u64) << 32 | rnd().to_bits() as u64;
            out.push(ScatterShape {
                dx: c * along - s * across,
                dy: s * along + c * across,
                size,
                angle,
                ratio,
                color_seed,
            });
        }
        out
    }

    /// Mix toward background, then jitter HSV: hue by +/-180 degrees times jitter,
    /// saturation/value by +/-jitter with clipping, using a replayable seed.
    pub fn color(&self, fg: [u8; 3], bg: [u8; 3], seed: u64) -> [u8; 3] {
        if !self.has_color_jitter() {
            return fg;
        }
        let r = |i: u64| hash01(seed.wrapping_add(i.wrapping_mul(0x9e37_79b9_7f4a_7c15)));
        let t = r(1) * self.fg_bg_jitter.clamp(0.0, 1.0);
        let mixed: [f32; 3] =
            std::array::from_fn(|i| (fg[i] as f32 * (1.0 - t) + bg[i] as f32 * t) / 255.0);
        let (mut h, mut s, mut v) = rgb_to_hsv(mixed);
        h = (h + (r(2) * 2.0 - 1.0) * self.hue_jitter.clamp(0.0, 1.0) * 0.5).rem_euclid(1.0);
        s = (s + (r(3) * 2.0 - 1.0) * self.sat_jitter.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        v = (v + (r(4) * 2.0 - 1.0) * self.bri_jitter.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        hsv_to_rgb(h, s, v).map(|c| (c * 255.0).round() as u8)
    }
}

fn rgb_to_hsv([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_picture_integrates_partial_cells_and_transparent_edges() {
        let stamp = Stamp {
            width: 2,
            height: 2,
            alpha: vec![255, 0, 0, 255],
        };
        assert_eq!(stamp.half().alpha, vec![128]);
        assert_eq!(stamp.area_sample([1.0, 1.0], [2.0, 2.0]), 0.5);
        assert_eq!(stamp.area_sample([0.0, 0.0], [1.0, 1.0]), 0.25);
    }

    fn many(p: &ScatterParams) -> Vec<ScatterShape> {
        (0..4000).flat_map(|n| p.shapes(7, n, 10.0, 0.0)).collect()
    }

    #[test]
    fn offsets_follow_sai() {
        let p = ScatterParams {
            scattering: 1.0,
            ..Default::default()
        };
        let s = many(&p);
        assert!(s.iter().all(|f| f.dx.abs() < 1e-4 && f.dy.abs() <= 10.0));
        let sd = (s.iter().map(|f| f.dy * f.dy).sum::<f32>() / s.len() as f32).sqrt();
        assert!((sd - 10.0 / 3f32.sqrt()).abs() < 0.3, "{sd}");
        let s = many(&ScatterParams {
            all_directions: true,
            ..p.clone()
        });
        assert!(s.iter().any(|f| f.dx.abs() > 8.0 && f.dy.abs() > 8.0));
        let s = many(&ScatterParams {
            gaussian: true,
            ..p
        });
        let sd = (s.iter().map(|f| f.dy * f.dy).sum::<f32>() / s.len() as f32).sqrt();
        assert!((sd - 4.4).abs() < 0.3, "{sd}");
    }

    #[test]
    fn count_jitter() {
        let p = ScatterParams {
            count: 2,
            count_jitter: 1.0,
            ..Default::default()
        };
        let mean = (0..4000)
            .map(|n| p.shapes(3, n, 10.0, 0.0).len())
            .sum::<usize>() as f32
            / 4000.0;
        assert!((mean - 1.5).abs() < 0.05, "{mean}");
        let p = ScatterParams {
            count: 1,
            count_jitter: 1.0,
            ..Default::default()
        };
        assert!((0..100).all(|n| p.shapes(3, n, 10.0, 0.0).len() == 1));
    }

    #[test]
    fn color_jitter() {
        let p = ScatterParams {
            hue_jitter: 1.0,
            ..Default::default()
        };
        let hues: Vec<f32> = (0..2000)
            .map(|n| {
                rgb_to_hsv(
                    p.color([255, 0, 0], [0, 0, 0], n * 77)
                        .map(|c| c as f32 / 255.0),
                )
                .0
            })
            .collect();
        assert!(hues.iter().any(|h| (0.4..0.6).contains(h)));
        let p = ScatterParams {
            bri_jitter: 1.0,
            ..Default::default()
        };
        let full = (0..2000)
            .filter(|n| p.color([255, 0, 0], [0, 0, 0], n * 77)[0] == 255)
            .count();
        assert!((900..1100).contains(&full), "{full}");
        assert_eq!(
            ScatterParams::default().color([1, 2, 3], [9, 9, 9], 5),
            [1, 2, 3]
        );
    }
}

// SplitMix64's upper 24 bits give reproducible f32 draws without a stateful RNG.
fn hash01(n: u64) -> f32 {
    let mut z = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

impl ScatterParams {
    /// Reject non-finite and out-of-range settings before storing replayable strokes.
    pub fn validate(&self) -> Result<(), String> {
        for (name, value, min, max) in [
            (
                "angle",
                self.angle,
                -std::f32::consts::PI,
                std::f32::consts::PI,
            ),
            ("scaling", self.scaling, 0.01, 10.0),
            ("spacing", self.spacing, 0.01, 10.0),
            ("scattering", self.scattering, 0.0, 2.0),
            ("ratio", self.ratio, 0.01, 100.0),
            ("angle_jitter", self.angle_jitter, 0.0, 1.0),
            ("size_jitter", self.size_jitter, 0.0, 1.0),
            ("ratio_jitter", self.ratio_jitter, 0.0, 1.0),
            ("count_jitter", self.count_jitter, 0.0, 1.0),
            ("fg_bg_jitter", self.fg_bg_jitter, 0.0, 1.0),
            ("hue_jitter", self.hue_jitter, 0.0, 1.0),
            ("sat_jitter", self.sat_jitter, 0.0, 1.0),
            ("bri_jitter", self.bri_jitter, 0.0, 1.0),
        ] {
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(format!("{name} must be finite and in {min}..={max}"));
            }
        }
        if !(1..=20).contains(&self.count) {
            return Err("count must be in 1..=20".into());
        }
        Ok(())
    }
}

/// A picture dab whose palette indices already express coverage (255 = full paint).
#[derive(Clone, Debug, PartialEq)]
pub struct Stamp {
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<u8>,
}

impl Stamp {
    /// Preserve SAI scatter polarity; these are white-on-black coverage images.
    pub fn from_texture(t: &Texture) -> Stamp {
        Self {
            width: t.width,
            height: t.height,
            alpha: t.gray.clone(),
        }
    }

    /// Inverse-rotate and squash before bilinear sampling, fitting the larger side
    /// to `2 * radius`. Pixel centres are at half-integers; outside pixels are empty.
    pub fn coverage_at(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        cos: f32,
        sin: f32,
        ratio: f32,
    ) -> f32 {
        let k = self.width.max(self.height) as f32 / (2.0 * radius.max(0.01));
        let u = (cx * cos + cy * sin) * k + self.width as f32 / 2.0;
        let v = (-cx * sin + cy * cos) * k / ratio.max(0.01) + self.height as f32 / 2.0;
        self.sample(u, v)
    }

    /// SAI 2 selects a mip level before integrating the pixel footprint.
    /// The averaging and rounding of odd mip dimensions are unconfirmed.
    pub(crate) fn half(&self) -> Self {
        let width = self.width.div_ceil(2);
        let height = self.height.div_ceil(2);
        let mut alpha = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0u32;
                let mut count = 0;
                for sy in 2 * y..(2 * y + 2).min(self.height) {
                    for sx in 2 * x..(2 * x + 2).min(self.width) {
                        sum += u32::from(self.alpha[sy * self.width + sx]);
                        count += 1;
                    }
                }
                alpha.push(((sum + count / 2) / count) as u8);
            }
        }
        Self {
            width,
            height,
            alpha,
        }
    }

    /// Average the axis-aligned bounding box of the inverse-transformed pixel,
    /// counting the area outside the image as transparent.
    pub(crate) fn area_sample(&self, center: [f32; 2], extent: [f32; 2]) -> f32 {
        let [u, v] = center;
        let [w, h] = extent;
        let (left, right, top, bottom) = (u - w * 0.5, u + w * 0.5, v - h * 0.5, v + h * 0.5);
        let mut sum = 0.0;
        for y in (top.floor() as usize)..(bottom.ceil() as usize).min(self.height) {
            let dy = bottom.min(y as f32 + 1.0) - top.max(y as f32);
            for x in (left.floor() as usize)..(right.ceil() as usize).min(self.width) {
                let dx = right.min(x as f32 + 1.0) - left.max(x as f32);
                sum += f32::from(self.alpha[y * self.width + x]) * dx * dy;
            }
        }
        sum / (w * h * 255.0)
    }

    /// Include the corners of a rotated square in the caller's traversal bounds.
    pub fn reach(radius: f32) -> f32 {
        radius * std::f32::consts::SQRT_2
    }

    fn sample(&self, u: f32, v: f32) -> f32 {
        if !u.is_finite() || !v.is_finite() {
            return 0.0;
        }
        let (x, y) = (u - 0.5, v - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let at = |xi: f32, yi: f32| -> f32 {
            if xi < 0.0 || yi < 0.0 || xi >= self.width as f32 || yi >= self.height as f32 {
                0.0
            } else {
                (yi as usize)
                    .checked_mul(self.width)
                    .and_then(|i| i.checked_add(xi as usize))
                    .and_then(|i| self.alpha.get(i))
                    .copied()
                    .unwrap_or(0) as f32
            }
        };
        let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
        let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
        (top * (1.0 - fy) + bottom * fy) / 255.0
    }
}

fn number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|x| x.is_finite())
}

// Both formats use percentages, but INI scaling is capped at 200%, tools at 1000%.
fn settings(values: &BTreeMap<String, String>, ini: bool) -> ScatterParams {
    let num = |i: &str, t: &str| values.get(if ini { i } else { t }).and_then(|x| number(x));
    let mut sc = ScatterParams::default();
    if let Some(x) = num("AngleControl", "scatanc") {
        sc.angle_control = match x as i32 {
            0 => AngleControl::None,
            2 => AngleControl::Direction,
            3 => AngleControl::Random,
            _ => AngleControl::Auto,
        };
    }
    if let Some(x) = num("Angle", "scatang") {
        sc.angle = x.clamp(-180.0, 180.0).to_radians();
    }
    for (field, i, t, min, max) in [
        (&mut sc.angle_jitter, "AngleJitter", "scatanj", 0.0, 1.0),
        (
            &mut sc.scaling,
            "Scaling",
            "scatscl",
            0.01,
            if ini { 2.0 } else { 10.0 },
        ),
        (&mut sc.spacing, "Spacing", "scatspc", 0.01, 10.0),
        (&mut sc.size_jitter, "SizeJitter", "scatszj", 0.0, 1.0),
        (&mut sc.scattering, "Scattering", "scatsct", 0.0, 2.0),
        (&mut sc.ratio_jitter, "WxHJitter", "scatwhj", 0.0, 1.0),
        (&mut sc.count_jitter, "CountJitter", "scatcnj", 0.0, 1.0),
        (&mut sc.fg_bg_jitter, "ColJitter", "scatcolj", 0.0, 1.0),
        (&mut sc.hue_jitter, "HueJitter", "scathuej", 0.0, 1.0),
        (&mut sc.sat_jitter, "SaturationJitter", "scatsatj", 0.0, 1.0),
        (&mut sc.bri_jitter, "BrightnessJitter", "scatbrij", 0.0, 1.0),
    ] {
        if let Some(x) = num(i, t) {
            *field = (x / 100.0).clamp(min, max);
        }
    }
    if let Some(x) = num("Count", "scatcnt") {
        sc.count = x.clamp(1.0, 20.0) as u8;
    }
    for (field, i, t) in [
        (&mut sc.all_directions, "AllDirScattering", "scataldf"),
        (&mut sc.gaussian, "GaussianDistribution", "scatgauf"),
        (&mut sc.absolute_size, "AbsoluteSize", "scatabsf"),
        (&mut sc.int_position, "IntegerPosition", "scatintf"),
        (&mut sc.high_quality, "HighQualitySampling", "scathqsf"),
        (&mut sc.each_shape, "ApplyToEachShape", "scataesf"),
    ] {
        if let Some(x) = num(i, t) {
            *field = x != 0.0;
        }
    }
    if ini {
        if let Some((w, h)) = values.get("WxHRatio").and_then(|x| x.split_once(':'))
            && let (Some(w), Some(h)) = (number(w), number(h))
            && w > 0.0
            && h > 0.0
        {
            sc.ratio = (w / h).clamp(0.01, 100.0);
        }
    } else {
        if let Some(x) = num("", "scatwth") {
            sc.ratio = 2f32.powf(x.clamp(-100.0, 100.0) / 100.0);
        }
        sc.shape = values.get("fomnam").cloned().unwrap_or_default();
    }
    sc
}

/// Read `[Parameters]` (or an unsectioned snippet), ignoring semicolon comments.
/// As upstream, `Scattering` identifies a scatter INI. Missing/bad numbers keep
/// defaults; finite numbers are clamped. The caller supplies the asset filename.
/// Return optional Opacity and ShapeSize even when absolute sizing is disabled,
/// so the caller can retain them when changing modes. Legacy UseOriginalSize is ignored.
pub fn parse_ini(text: &str) -> Option<(ScatterParams, Option<f32>, Option<f32>)> {
    let mut values = BTreeMap::new();
    let mut parameters = true;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if line.starts_with('[') {
            parameters = line == "[Parameters]";
        } else if parameters && let Some((key, value)) = line.split_once('=') {
            values.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    values.get("Scattering")?;
    let opacity = values
        .get("Opacity")
        .and_then(|x| number(x))
        .map(|x| (x / 100.0).clamp(0.0, 1.0));
    let size = values
        .get("ShapeSize")
        .and_then(|x| number(x))
        .map(|x| x.clamp(1.0, 5000.0));
    Some((settings(&values, true), opacity, size))
}

/// Read untagged tool values. Scatter tools, category 4 assets, or explicit
/// `scat*` settings identify scatter data; `fomnam` is the scatter asset stem.
pub fn from_tool_values(values: &BTreeMap<String, String>) -> Option<ScatterParams> {
    if values.get("tidstr").is_some_and(|x| x == "scatter")
        || values.get("fomcat").is_some_and(|x| x == "3" || x == "4")
        || values.keys().any(|x| x.starts_with("scat"))
    {
        Some(settings(values, false))
    } else {
        None
    }
}

#[cfg(test)]
mod additional_tests {
    use super::*;

    #[test]
    fn deterministic_shapes_and_jitter_bounds() {
        let p = ScatterParams {
            count: 20,
            count_jitter: 0.5,
            size_jitter: 0.7,
            scattering: 1.0,
            gaussian: true,
            all_directions: true,
            ..Default::default()
        };
        assert_eq!(p.shapes(81, 2, 10.0, 0.3), p.shapes(81, 2, 10.0, 0.3));
        assert_ne!(p.shapes(81, 2, 10.0, 0.3), p.shapes(81, 3, 10.0, 0.3));
        for n in 0..2000 {
            let shapes = p.shapes(81, n, 10.0, 0.0);
            assert!((10..=20).contains(&shapes.len()));
            for shape in shapes {
                assert!((0.3..=1.0).contains(&shape.size));
                assert!(shape.dx.abs() <= 13.0 && shape.dy.abs() <= 13.0);
            }
        }
        for count in 1..=20 {
            let p = ScatterParams {
                count,
                count_jitter: 1.0,
                ..Default::default()
            };
            for n in 0..100 {
                assert!((1..=usize::from(count)).contains(&p.shapes(1, n, 1.0, 0.0).len()));
            }
        }
    }

    #[test]
    fn stamp_polarity_rotation_ratio_and_bilinear_sampling() {
        let stamp = Stamp::from_texture(&Texture {
            width: 3,
            height: 3,
            gray: vec![0, 0, 0, 0, 255, 0, 0, 0, 0],
        });
        for (cos, sin) in [(1.0, 0.0), (0.0, 1.0)] {
            assert_eq!(stamp.coverage_at(0.0, 0.0, 1.5, cos, sin, 1.0), 1.0);
            assert_eq!(stamp.coverage_at(0.5, 0.0, 1.5, cos, sin, 1.0), 0.5);
            assert_eq!(stamp.coverage_at(1.0, 0.0, 1.5, cos, sin, 1.0), 0.0);
            assert_eq!(stamp.coverage_at(20.0, 0.0, 1.5, cos, sin, 1.0), 0.0);
        }
        assert_eq!(stamp.coverage_at(0.0, 0.25, 1.5, 1.0, 0.0, 0.5), 0.5);
        assert_eq!(stamp.coverage_at(0.25, 0.0, 1.5, 0.0, 1.0, 0.5), 0.5);
        assert_eq!(Stamp::reach(2.0), 2.0 * std::f32::consts::SQRT_2);
        let rectangular = Stamp {
            width: 2,
            height: 1,
            alpha: vec![0, 255],
        };
        assert_eq!(rectangular.coverage_at(0.5, 0.0, 1.0, 1.0, 0.0, 1.0), 1.0);
        assert_eq!(rectangular.coverage_at(0.0, 0.5, 1.0, 0.0, 1.0, 1.0), 1.0);
    }

    #[test]
    fn ini_parameters_and_optional_values() {
        let ini = "\u{feff}; 初始参数\n[Parameters]\n; 角度\nAngleControl = 0\nAngle = +0\nAngleJitter = 12\nScaling = 50\nShapeSize = 50\nOpacity = 75 ; 浓度\nSpacing = 50\nSizeJitter = 50\nScattering = 100\nWxHRatio = 100:100\nWxHJitter = 20\nCount = 3\nCountJitter = 25\nAllDirScattering = 1\nGaussianDistribution = 1\nAbsoluteSize = 1\nIntegerPosition = 1\nColJitter = 10\nHueJitter = 100\nSaturationJitter = 30\nBrightnessJitter = 40\nApplyToEachShape = 1\n";
        let (p, opacity, size) = parse_ini(ini).expect("inline INI");
        assert_eq!(
            p,
            ScatterParams {
                angle_control: AngleControl::None,
                angle_jitter: 0.12,
                scaling: 0.5,
                spacing: 0.5,
                size_jitter: 0.5,
                scattering: 1.0,
                ratio_jitter: 0.2,
                count: 3,
                count_jitter: 0.25,
                all_directions: true,
                gaussian: true,
                absolute_size: true,
                int_position: true,
                fg_bg_jitter: 0.1,
                hue_jitter: 1.0,
                sat_jitter: 0.3,
                bri_jitter: 0.4,
                each_shape: true,
                ..Default::default()
            }
        );
        assert_eq!((opacity, size), (Some(0.75), Some(50.0)));
        let (p, opacity, size) =
            parse_ini("Scattering=0\nAngle=+30\nWxHRatio=100:50").expect("snippet");
        assert_eq!(
            (p.angle, p.ratio, opacity, size),
            (30f32.to_radians(), 2.0, None, None)
        );
        assert!(parse_ini("[Parameters]\nDensity=50").is_none());
        assert!(parse_ini("[Other]\nScattering=50").is_none());
    }

    #[test]
    fn tool_values_map_all_scatter_settings() {
        let values = [
            ("tidstr", "scatter"),
            ("fomcat", "4"),
            ("fomnam", "Test shape"),
            ("scatanc", "2"),
            ("scatang", "90"),
            ("scatanj", "12"),
            ("scatscl", "150"),
            ("scatszj", "50"),
            ("scatspc", "58"),
            ("scatsct", "50"),
            ("scatwth", "100"),
            ("scatwhj", "20"),
            ("scatcnt", "3"),
            ("scatcnj", "25"),
            ("scataldf", "1"),
            ("scatgauf", "1"),
            ("scatabsf", "1"),
            ("scatintf", "1"),
            ("scatcolj", "10"),
            ("scathuej", "100"),
            ("scatsatj", "30"),
            ("scatbrij", "40"),
            ("scataesf", "1"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let p = from_tool_values(&values).expect("scatter tool");
        assert_eq!(
            p,
            ScatterParams {
                shape: "Test shape".into(),
                angle_control: AngleControl::Direction,
                angle: std::f32::consts::FRAC_PI_2,
                angle_jitter: 0.12,
                scaling: 1.5,
                size_jitter: 0.5,
                spacing: 0.58,
                scattering: 0.5,
                ratio: 2.0,
                ratio_jitter: 0.2,
                count: 3,
                count_jitter: 0.25,
                all_directions: true,
                gaussian: true,
                absolute_size: true,
                int_position: true,
                fg_bg_jitter: 0.1,
                hue_jitter: 1.0,
                sat_jitter: 0.3,
                bri_jitter: 0.4,
                each_shape: true,
                high_quality: false
            }
        );
        assert!(from_tool_values(&BTreeMap::new()).is_none());
        p.validate().expect("valid imported settings");
        assert_eq!(
            serde_json::from_str::<ScatterParams>(&serde_json::to_string(&p).expect("serialize"))
                .expect("deserialize"),
            p
        );
    }

    #[test]
    fn defaults_schema_and_invalid_settings() {
        let p: ScatterParams = serde_json::from_str("{}").expect("optional fields");
        assert_eq!(p, ScatterParams::default());
        assert_eq!(
            serde_json::to_string(&p.angle_control).expect("enum"),
            "\"auto\""
        );
        p.validate().expect("valid defaults");
        let schema = schemars::schema_for!(ScatterParams);
        assert!(schema.as_value().get("required").is_none());
        for p in [
            ScatterParams {
                count: 0,
                ..p.clone()
            },
            ScatterParams {
                count: 21,
                ..p.clone()
            },
            ScatterParams {
                ratio: 0.0,
                ..p.clone()
            },
            ScatterParams {
                spacing: 11.0,
                ..p.clone()
            },
            ScatterParams {
                angle: f32::NAN,
                ..p.clone()
            },
            ScatterParams {
                scaling: f32::INFINITY,
                ..p.clone()
            },
            ScatterParams {
                hue_jitter: -0.1,
                ..p.clone()
            },
            ScatterParams {
                scattering: 2.1,
                ..p
            },
        ] {
            assert!(p.validate().is_err());
        }
        let (p, _, _) =
            parse_ini("Scattering=9999\nScaling=NaN\nCount=-9\nAngle=inf\nWxHRatio=1:0")
                .expect("tolerant import");
        p.validate().expect("clamped finite settings");
        assert_eq!(
            (p.scattering, p.scaling, p.count, p.angle, p.ratio),
            (2.0, 1.0, 1, 0.0, 1.0)
        );
    }
}

/// SAI's own scatter tool: the 星 picture with the settings of SAI's
/// `init\\scatter\\星.ini` (2024-08-14).
pub fn sai_default() -> ScatterParams {
    ScatterParams {
        shape: "星".into(),
        angle_control: AngleControl::None,
        angle_jitter: 0.12,
        scaling: 0.5,
        size_jitter: 0.5,
        spacing: 0.5,
        scattering: 1.0,
        all_directions: true,
        hue_jitter: 1.0,
        each_shape: true,
        ..ScatterParams::default()
    }
}

/// The settings SAI applies when a scatter picture is chosen: its `.ini`
/// next to the `.bmp` in the scatter folder (with the brush density and
/// size it names, if any). `None` when there is no such file.
pub fn preset_for(name: &str) -> Option<(ScatterParams, Option<f32>, Option<f32>)> {
    let bmp = crate::texture::path(crate::texture::Kind::Scatter, name)?;
    let text = std::fs::read_to_string(bmp.with_extension("ini")).ok()?;
    let (mut sc, density, size) = parse_ini(&text)?;
    sc.shape = name.to_string();
    Some((sc, density, size))
}

/// SAI 2 applies these parameters when choosing an ordinary bitmap form.
/// Saved tools carry the resulting values, so reopening a stroke does not consult its INI.
pub fn brush_shape_preset(name: &str) -> (ScatterParams, f32) {
    let bytes = crate::texture::path(crate::texture::Kind::BrushShape, name)
        .and_then(|p| std::fs::read(p.with_extension("ini")).ok())
        .unwrap_or_default();
    let text = if let Some(b) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<_> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    brush_shape_parameters(name, &text)
}

fn brush_shape_parameters(name: &str, text: &str) -> (ScatterParams, f32) {
    let mut values = BTreeMap::new();
    let mut parameters = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if line.starts_with('[') {
            parameters = line.eq_ignore_ascii_case("[Parameters]");
        } else if parameters
            && let Some((k, v)) = line.split_once('=')
            && let Ok(value) = v.trim().parse::<i32>()
        {
            values.entry(k.trim().to_ascii_lowercase()).or_insert(value);
        }
    }
    let value = |key, default| values.get(key).copied().unwrap_or(default);
    // GetPrivateProfileIntW returns UINT; angle is the single signed control.
    let uint = |key, default, max| (value(key, default) as u32).min(max);
    let percent = |key, default, max| uint(key, default, max) as f32 / 100.0;
    let sc = ScatterParams {
        shape: name.into(),
        angle_control: match uint("anglecontrol", 1, 2) {
            0 => AngleControl::None,
            1 => AngleControl::Auto,
            _ => AngleControl::Direction,
        },
        angle: (value("angle", 0).clamp(-180, 180) as f32).to_radians(),
        angle_jitter: percent("anglejitter", 0, 100),
        scaling: percent("scaling", 100, 200).max(0.01),
        size_jitter: percent("sizejitter", 0, 100),
        // SAI accepts 0%. The native stepping at zero is unconfirmed;
        // Sumi retains its existing 1% minimum for a progressing stroke.
        spacing: percent("spacing", 25, 50).max(0.01),
        scattering: percent("scattering", 0, 50),
        high_quality: value("highqualitysampling", 0) as u8 != 0,
        ..Default::default()
    };
    (sc, percent("density", 100, 100))
}

#[cfg(test)]
mod brush_shape_tests {
    use super::*;

    #[test]
    fn native_picture_selection_applies_only_brush_form_keys() {
        let (sc, density) = brush_shape_parameters(
            "Sample",
            "[PARAMETERS]\nAngleControl=2\nAngle=-30\nSizeJitter=25\nAngleJitter=100\nScaling=125\nSpacing=4\nScattering=15\nHighQualitySampling=1\nOpacity=50\nCount=9\n[Other]\nDensity=10",
        );
        assert_eq!(density, 1.0);
        assert_eq!(sc.shape, "Sample");
        assert_eq!(sc.angle_control, AngleControl::Direction);
        assert_eq!(sc.angle, (-30.0f32).to_radians());
        assert_eq!(
            (sc.angle_jitter, sc.scaling, sc.size_jitter),
            (1.0, 1.25, 0.25)
        );
        assert_eq!((sc.spacing, sc.scattering, sc.count), (0.04, 0.15, 1));
        assert!(sc.high_quality);
        assert!(sc.validate().is_ok());

        let (sc, density) = brush_shape_parameters(
            "B",
            "[Parameters]\nDensity=37\nSpacing=0\nScattering=90\nAngleControl=3",
        );
        assert_eq!(density, 0.37);
        assert_eq!((sc.spacing, sc.scattering), (0.01, 0.5));
        assert_eq!(sc.angle_control, AngleControl::Direction);
    }
}
