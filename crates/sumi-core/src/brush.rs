//! Brush settings: SAI 2's painting tools and their parameters.
//!
//! The parameter model follows GrazySAI (commit 0dece6f, MIT License,
//! Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md. The Basic
//! raster presets use the settings of SAI 2's factory tools.
//!
//! The painting engine itself is in [`crate::stroke`].

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::error::{Error, Result};
use crate::mix::MixParams;

/// SAI's painting tools. They share one dab engine; what differs is the
/// preset and whether paint mixes with the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// 铅笔: plain paint, hard edge, pressure on size.
    #[default]
    Pencil,
    /// 喷枪: plain paint, softest edge, pressure on size and density.
    Airbrush,
    /// 笔: mixes with the paint already on the layer (blending, dilution,
    /// persistence); at light pressure it only smears.
    Brush,
    /// 水彩笔: like Brush, and also blurs the layer under the stroke.
    Watercolor,
    /// 马克笔: recolors opaque paint with the pure brush color; mixes only
    /// into transparent areas.
    Marker,
    /// 橡皮擦: removes paint.
    Eraser,
    /// Blur the layer without adding brush color.
    Blur,
    /// Drag paint from the preceding dab without adding brush color.
    Smudge,
    /// 二值笔: no antialiasing — every pixel whose center lies in the
    /// (whole-pixel) dab circle gets the paint, at the brush density
    /// (not built up); dabs follow the pixel grid like SAI's.
    Binary,
    /// 像素画 (SAI's Pixel Art pen, `dotpen`): the binary pen without
    /// pressure, 1 px by default.
    PixelPen,
    /// 二值橡皮擦: erases with binary dabs.
    BinaryEraser,
    /// 散布: copies of a picture from SAI's `scatter` folder strewn along
    /// the stroke with random offset, size, angle and color
    /// (`BrushParams::scatter`).
    Scatter,
    /// 特效笔: each stroke is laid like a layer of its own, with a blend mode
    /// (`BrushParams::blend`) onto the paint already there.
    EffectPen,
}

impl ToolKind {
    pub const ALL: [ToolKind; 13] = [
        ToolKind::Pencil,
        ToolKind::Airbrush,
        ToolKind::Brush,
        ToolKind::Watercolor,
        ToolKind::Marker,
        ToolKind::Eraser,
        ToolKind::Blur,
        ToolKind::Smudge,
        ToolKind::Binary,
        ToolKind::PixelPen,
        ToolKind::BinaryEraser,
        ToolKind::Scatter,
        ToolKind::EffectPen,
    ];

    /// The binary tools (no antialiasing).
    pub fn binary(self) -> bool {
        matches!(
            self,
            ToolKind::Binary | ToolKind::PixelPen | ToolKind::BinaryEraser
        )
    }

    /// The tool mixes its paint with the canvas.
    pub fn mixes(self) -> bool {
        matches!(
            self,
            ToolKind::Brush | ToolKind::Watercolor | ToolKind::Marker
        )
    }

    /// A newly created Basic-group tool. Replay and sparse historical brush specs use
    /// neutral sensitivities through `preset`, including the older hard-round raster.
    pub fn basic_preset(self) -> BrushParams {
        let mut b = self.previous_basic_preset();
        match self {
            Self::Pencil => {
                // A fine ink line with a usable pressure range, even at 100% zoom.
                b.size = 6.0;
                b.min_size = 0.04;
                b.details.size_sensitivity = 90;
                b.sharpness = 0.72;
            }
            Self::Airbrush => {
                b.size = 96.0;
                b.min_size = 0.72;
                b.density = 0.32;
            }
            Self::Brush => {
                b.size = 32.0;
                b.min_size = 0.20;
                b.min_density = 0.25;
                b.blending = 0.30;
                b.persistence = 0.32;
                b.blend_by_pressure = false;
                b.blur_pressure = 0.0;
            }
            Self::Watercolor => {
                // Let pressure control the amount of wash continuously. Crossing
                // the old 50% blur-only threshold left isolated stamps on white.
                b.size = 55.0;
                b.min_size = 0.38;
                b.hardness = 0.75;
                b.density = 0.81;
                b.min_density = 0.18;
                b.blending = 0.63;
                b.dilution = 0.22;
                b.persistence = 0.66;
                b.blend_by_pressure = false;
                b.blur_pressure = 0.0;
                b.ver1_density = false;
                b.amplify = 0.0;
            }
            Self::Marker => {
                b.size = 32.0;
                b.min_size = 0.84;
                b.hardness = 0.9;
                b.blending = 0.25;
                b.persistence = 0.36;
                b.shape = Some(BrushShape {
                    kind: ShapeKind::Bristle,
                    name: "sumi 斜头".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Bristle {
                        hair_size: 0.9,
                        hair_min: 0.8,
                        randomize: 0.0,
                        direction: 0,
                    },
                });
            }
            _ => {}
        }
        b
    }

    /// Match saved, unedited Basic tools without mistaking a sparse command
    /// or a custom brush for a factory default.
    pub fn previous_basic_preset(self) -> BrushParams {
        let mut b = self.preset();
        b.details.flatten = !self.binary() && !matches!(self, Self::Scatter | Self::Smudge);
        b.details.density_sensitivity = if self == Self::Brush {
            160
        } else if self.binary() {
            0
        } else {
            100
        };
        b.details.blur_width_by_pressure = self == Self::Blur;
        // SAI's blotsharpf defaults to off (the soft kernel).
        b.details.sharp_blot = Some(false);
        if self == Self::Scatter {
            b.details.scatter_hardness = Some(100);
        }
        b
    }

    /// Replay-compatible settings for this tool, in black.
    pub fn preset(self) -> BrushParams {
        // SAI: normalized percentages and wavno steps from the Basic group.
        // Sumi: spacing 0 selects the engine's automatic round-dab spacing.
        let base = BrushParams {
            tool: self,
            size: 50.0,
            color: Color::BLACK,
            density: 1.0,
            hardness: 1.0,
            min_size: 0.5,
            min_density: 0.0,
            size_by_pressure: true,
            density_by_pressure: true,
            spacing: 0.0,
            sharpness: 0.5,
            ver1_density: false,
            amplify: 0.0,
            blending: 0.0,
            dilution: 0.0,
            persistence: 0.5,
            blend_by_pressure: false,
            blur_pressure: 0.0,
            details: Box::default(),
            shape: None,
            texture: None,
            scatter: None,
            blend: crate::BlendMode::Normal,
        };
        match self {
            ToolKind::Pencil => BrushParams {
                size: 1.0,
                min_size: 0.0,
                density_by_pressure: false,
                ..base
            },
            ToolKind::Airbrush => BrushParams {
                hardness: 0.0,
                ..base
            },
            ToolKind::Brush => BrushParams {
                blending: 0.5,
                blend_by_pressure: true,
                blur_pressure: 0.5,
                ..base
            },
            ToolKind::Watercolor => BrushParams {
                min_size: 0.6,
                sharpness: 0.0,
                ver1_density: true,
                amplify: 0.5,
                blending: 0.3,
                dilution: 0.3,
                blend_by_pressure: true,
                blur_pressure: 0.5,
                ..base
            },
            ToolKind::Marker => BrushParams {
                sharpness: 0.0,
                ver1_density: true,
                amplify: 0.5,
                blending: 0.5,
                persistence: 0.8,
                blend_by_pressure: true,
                ..base
            },
            ToolKind::Eraser => BrushParams {
                min_size: 0.0,
                size_by_pressure: false,
                density_by_pressure: false,
                ..base
            },
            // Sumi uses density for effect strength. SAI's separate blur
            // and smudge controls have no equivalent in this engine.
            ToolKind::Blur => BrushParams {
                min_size: 0.0,
                hardness: 0.0,
                size_by_pressure: false,
                blend_by_pressure: true,
                ..base
            },
            ToolKind::Smudge => BrushParams {
                min_size: 0.0,
                density: 0.9,
                hardness: 0.0,
                sharpness: 0.0,
                blur_pressure: 0.9,
                ..base
            },
            // The binary group has separate presets and solid pixel coverage.
            ToolKind::Binary | ToolKind::PixelPen | ToolKind::BinaryEraser => BrushParams {
                size: if self == ToolKind::BinaryEraser {
                    50.0
                } else {
                    1.0
                },
                min_size: 0.0,
                sharpness: 0.0,
                size_by_pressure: self == ToolKind::Binary,
                density_by_pressure: false,
                blend_by_pressure: true,
                blur_pressure: 0.5,
                ..base
            },
            ToolKind::Scatter => BrushParams {
                hardness: 0.0,
                sharpness: 0.0,
                // SAI's constructor leaves the picture name empty (scale 100%,
                // spacing 25%, no jitter), and sumi then paints plain round
                // dabs. Sumi's choice: start with SAI's 星 picture and the
                // settings of its 星.ini, so the tool scatters out of the box.
                scatter: Some(Box::new(crate::scatter::sai_default())),
                ..base
            },
            ToolKind::EffectPen => base,
        }
    }
}

/// SAI's brush 形状 (shape) other than the plain circle: a `blotmap`
/// texture that eats into the dab's edge ("bleeding" edges). The texture is
/// fixed to the canvas, as in SAI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrushShape {
    /// "blot" (default): a `brushfom\blotmap` texture eats into the dab
    /// edge; "bristle": a `brushfom\bristle` picture gives the positions
    /// of hair tufts, each drawn as its own line of small hard dabs.
    #[serde(default)]
    pub kind: ShapeKind,
    /// Asset name (file name without `.bmp`) in the folder of `kind`.
    pub name: String,
    /// 强度 0..=1 (SAI 0–100): 0 is the plain circle.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default = "full")]
    pub strength: f32,
    /// 倍率 in percent, 10..=500 (default 100).
    #[schemars(range(min = 10, max = 500))]
    #[serde(default = "hundred")]
    pub scale: u16,
    /// Bristle settings (used when `kind` is bristle).
    #[serde(default)]
    pub bristle: Bristle,
}

/// Which kind of brush shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    #[default]
    Blot,
    Bristle,
}

/// SAI's bristle (鬃毛) settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Bristle {
    /// 笔毛 (Hair Size) 0..=1 (SAI 0–100, default 0.5): tuft diameter is
    /// 0.2 × this × the brush size. Tufts are spread over about the brush
    /// width, so with few tufts in the picture a small value leaves gaps
    /// between them (separate parallel streaks, as in SAI); raise it for a
    /// closed stroke.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub hair_size: f32,
    /// Tuft size at zero pressure as a fraction of full size, 0..=1
    /// (default 0). At 0, light pressure thins every tuft to a hairline
    /// and the stroke breaks into a comb of thin lines; 0.5–1 keeps the
    /// tufts thick, so they close up.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub hair_min: f32,
    /// 随机 0..=1 (default 0): moves every tuft randomly at the stroke
    /// start, breaking the even spacing of the picture's tufts.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub randomize: f32,
    /// 方向: 0 fixed, 1 follows the stroke (default), 2 follows the pen tip.
    #[schemars(range(min = 0, max = 2))]
    pub direction: u8,
}

impl Default for Bristle {
    fn default() -> Self {
        Bristle {
            hair_size: 0.5,
            hair_min: 0.0,
            randomize: 0.0,
            direction: 1,
        }
    }
}

/// SAI's brush 纹理 (texture): a gray texture fixed to the canvas that takes
/// paint away where it is dark.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BrushTexture {
    /// Asset name in SAI's `brushtex` folder; omitted = the layer's own
    /// paper texture (SAI's 【图层纸张】).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Box<str>>,
    /// 强度 0..=1 (SAI 0–100, default 1).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default = "full")]
    pub strength: f32,
    /// 倍率 in percent, 10..=500 (default 100).
    #[schemars(range(min = 10, max = 500))]
    #[serde(default = "hundred")]
    pub scale: u16,
    /// SAI "受最小浓度影响" (Affect by MinDens, default on): small brushes
    /// and light pressure with a minimum density show more texture.
    #[serde(default = "yes")]
    pub by_min_density: bool,
}

fn full() -> f32 {
    1.0
}

/// SAI 2 applies the pressure curve independently to three samples. Sensitivity
/// below 100 raises pressure to a power. Above 100, linear gain is capped at one
/// and zero pressure still gives zero.
pub(crate) fn pressure_curve(pressure: f32, sensitivity: u16) -> f32 {
    let p = pressure.clamp(0.0, 1.0);
    match sensitivity.cmp(&100) {
        std::cmp::Ordering::Less => {
            f64::from(p).powf(1.0 + f64::from(100 - sensitivity) * 0.02) as f32
        }
        std::cmp::Ordering::Equal => p,
        std::cmp::Ordering::Greater => {
            (f64::from(p) * f64::from(sensitivity.min(200)) * 0.01).min(1.0) as f32
        }
    }
}

fn hundred() -> u16 {
    100
}

fn yes() -> bool {
    true
}

/// SAI's five hardness steps, softest to hardest (the edge-shape icons in
/// its tool panel), as `hardness` values.
pub const HARDNESS_STEPS: [f32; 5] = [0.0, 0.5, 0.75, 0.9, 1.0];

/// Shape, grain and effect controls shared by imported tools and stroke replay.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BrushDetails {
    /// Input filter chosen in this tool's properties (SAI tfmode).
    #[serde(skip_serializing_if = "crate::stabilizer::StabilizerMode::is_inherited")]
    #[schemars(skip)]
    pub stabilizer_mode: crate::stabilizer::StabilizerMode,
    /// Interpolate stabilized input samples with SAI cubic handles.
    pub curve_interpolation: bool,
    /// Pixel Art pen only: pick straight RGB and tool opacity from the current layer.
    pub layer_argb: bool,
    /// Pixel Art pen source opacity (0..=255), independent of dab coverage.
    pub pixel_opacity: u8,
    /// Reduce ripples on the hardest regular round brush.
    pub flatten: bool,
    /// Independent SAI pen sensitivities, integers from 0 to 200. 100 is linear.
    pub size_sensitivity: u16,
    pub density_sensitivity: u16,
    pub blend_sensitivity: u16,
    pub blur_sensitivity: u16,
    /// Apply the blur tool's pressure channel to the blur radius.
    pub blur_width_by_pressure: bool,
    /// Use a brushfom/brshape picture and the placement settings in scatter.
    pub image_shape: bool,
    /// Opacity of an ordinary brush picture, 0..=1.
    pub image_density: f32,
    /// Second color for scatter jitter. Omitted replays the original single-color behavior.
    pub background: Option<Color>,
    /// Detect right-angle reversals of an automatically turning bristle.
    pub detect_turn: bool,
    /// Additional texture erosion at low pressure, 0..=1.
    pub scratch_pressure: f32,
    /// Apply pressure to water dilution independently of blending.
    pub dilution_by_pressure: Option<bool>,
    /// Use the current scatter angle once and honor its each_shape switch.
    /// Old saved strokes used the older double-angle and per-copy behavior.
    pub scatter_placement: bool,
    /// SAI scathard, 0..=100, for the scatter tool's pictureless stamp.
    /// Absent in older sumi strokes, which used the generic round dab.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 100))]
    pub scatter_hardness: Option<u8>,
    /// Freehand pen Anti-Hook range, in screen pixels (SAI antihook).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 10))]
    pub anti_hook: Option<u8>,
    pub invert_blot: bool,
    pub invert_blot_transparent: bool,
    /// Blot shape only: SAI 清晰洇染 (`blotsharpf`). `true` works the blot out
    /// at every pixel centre from the exact dab centre. `false` works it out
    /// with the centre on the pixel grid and shifts the result bilinearly to
    /// the exact centre, which softens the blot texture. Omitting this setting
    /// keeps the exact-centre result of older sumi strokes. New Basic-group
    /// tools start at `false` as in SAI 2.
    pub sharp_blot: Option<bool>,
    /// Mixing tools (brush, watercolor, marker) only: SAI 保持不透明度
    /// (`keepaf`). While sampling the canvas, pixels whose opacity is at most
    /// 3/4 of the previous sample's opacity count as that previous sample, so
    /// the paint keeps its opacity when the brush runs onto thin or empty areas.
    /// This has no effect with locked transparency.
    pub keep_opacity: bool,
    pub invert_texture: bool,
    pub invert_texture_transparent: bool,
    /// Toggle coloring the pixels carried by the smudge tool.
    pub smudge_coloring: bool,
    /// Foreground color fraction above the smudge pressure threshold.
    pub smudge_color: f32,
    /// Pressure at or below which smudging carries only existing color.
    pub smudge_uncolor: f32,
    /// Blur radius relative to the brush size. 0.5 preserves legacy blur.
    pub blur_width: f32,
}

impl Default for BrushDetails {
    fn default() -> Self {
        Self {
            stabilizer_mode: Default::default(),
            curve_interpolation: false,
            layer_argb: false,
            pixel_opacity: 255,
            flatten: false,
            size_sensitivity: 100,
            density_sensitivity: 100,
            blend_sensitivity: 100,
            blur_sensitivity: 100,
            blur_width_by_pressure: false,
            image_shape: false,
            image_density: 1.0,
            background: None,
            detect_turn: false,
            scratch_pressure: 0.0,
            dilution_by_pressure: None,
            scatter_placement: false,
            scatter_hardness: None,
            anti_hook: None,
            invert_blot: false,
            invert_blot_transparent: false,
            sharp_blot: None,
            keep_opacity: false,
            invert_texture: false,
            invert_texture_transparent: false,
            smudge_coloring: false,
            smudge_color: 0.2,
            smudge_uncolor: 0.9,
            blur_width: 0.5,
        }
    }
}

/// Brush settings for one stroke.
///
/// In JSON every field is optional; omitted fields take the preset of
/// `tool` (see [`ToolKind::preset`]), so `{}` is a 1 px black pencil and
/// `{"tool": "watercolor"}` is SAI's default watercolor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "BrushSpec", into = "BrushSpec")]
pub struct BrushParams {
    pub tool: ToolKind,
    /// Diameter in pixels at full pressure.
    pub size: f32,
    pub color: Color,
    /// Paint density (SAI 浓度) at full pressure, 0..=1.
    pub density: f32,
    /// Edge hardness 0..=1; SAI's steps are [`HARDNESS_STEPS`].
    pub hardness: f32,
    /// Diameter at zero pressure as a fraction of `size`.
    pub min_size: f32,
    /// Density at zero pressure as a fraction of `density`.
    pub min_density: f32,
    pub size_by_pressure: bool,
    pub density_by_pressure: bool,
    /// Distance between dabs as a fraction of the diameter; 0 = SAI's own
    /// rule (depends on size and hardness).
    pub spacing: f32,
    /// SAI "Sharpness" (Miscellaneous), 0..=1: narrows the edge of thin
    /// brushes.
    pub sharpness: f32,
    /// SAI "Ver1 Prs Spec.": version-1 rule for pressure on density.
    pub ver1_density: bool,
    /// SAI "Amplify Density", 0..=1.
    pub amplify: f32,
    /// Mixing tools: blending (混色) 0..=1.
    pub blending: f32,
    /// Mixing tools: dilution (水分量) 0..=1.
    pub dilution: f32,
    /// Mixing tools: persistence (色延伸) 0..=1.
    pub persistence: f32,
    /// When true, mixing tools only smear below `blur_pressure` and lay no new color.
    pub blend_by_pressure: bool,
    /// Mixing tools lay no new color below this 0..=1 pressure threshold when `blend_by_pressure` is true.
    pub blur_pressure: f32,
    /// 形状: `None` = SAI's 【常规的圆形】 (plain circle).
    pub shape: Option<BrushShape>,
    pub details: Box<BrushDetails>,
    /// 纹理: `None` = 【无纹理】.
    pub texture: Option<BrushTexture>,
    /// The 散布 tool: its scatter settings (ignored by other tools).
    pub scatter: Option<Box<crate::scatter::ScatterParams>>,
    /// The 特效笔: how its stroke is blended onto the layer (ignored by
    /// other tools).
    pub blend: crate::BlendMode,
}

impl Default for BrushParams {
    fn default() -> Self {
        ToolKind::Pencil.preset()
    }
}

impl BrushParams {
    pub fn validate(&self) -> Result<()> {
        let check = |name: &str, v: f32, lo: f32, hi: f32| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                return Ok(());
            }
            // say what the unit is: agents mix up SAI's 0–100 % sliders
            // (as set_paper takes them) with the fractions used here
            let unit = if name.ends_with("scale") {
                " (percent: 100 = the asset's own size)"
            } else if hi == 1.0 && lo == 0.0 {
                " (a fraction: SAI's 0–100 % divided by 100, e.g. 10 % = 0.1)"
            } else if name == "size" {
                " (diameter in pixels)"
            } else {
                ""
            };
            Err(Error::Invalid(format!(
                "brush.{name} must be in {lo}..={hi}{unit}, got {v}"
            )))
        };
        check("size", self.size, 0.1, 5000.0)?;
        check("density", self.density, 0.0, 1.0)?;
        check("hardness", self.hardness, 0.0, 1.0)?;
        if let Some(h) = self.details.scatter_hardness {
            check("details.scatter_hardness", f32::from(h), 0.0, 100.0)?;
        }
        if let Some(px) = self.details.anti_hook {
            check("details.anti_hook", f32::from(px), 0.0, 10.0)?;
        }
        check("min_size", self.min_size, 0.0, 1.0)?;
        check("min_density", self.min_density, 0.0, 1.0)?;
        check("spacing", self.spacing, 0.0, 2.0)?;
        check("sharpness", self.sharpness, 0.0, 1.0)?;
        check("amplify", self.amplify, 0.0, 1.0)?;
        check("blending", self.blending, 0.0, 1.0)?;
        check("dilution", self.dilution, 0.0, 1.0)?;
        check("persistence", self.persistence, 0.0, 1.0)?;
        for (name, sensitivity) in [
            ("size_sensitivity", self.details.size_sensitivity),
            ("density_sensitivity", self.details.density_sensitivity),
            ("blend_sensitivity", self.details.blend_sensitivity),
            ("blur_sensitivity", self.details.blur_sensitivity),
        ] {
            check(name, f32::from(sensitivity), 0.0, 200.0)?;
        }
        check("details.blur_width", self.details.blur_width, 0.0, 0.5)?;
        check("blur_pressure", self.blur_pressure, 0.0, 1.0)?;
        for (name, value) in [
            ("details.scratch_pressure", self.details.scratch_pressure),
            ("details.image_density", self.details.image_density),
            ("details.smudge_color", self.details.smudge_color),
            ("details.smudge_uncolor", self.details.smudge_uncolor),
        ] {
            check(name, value, 0.0, 1.0)?;
        }
        if let Some(s) = &self.shape {
            check("shape.strength", s.strength, 0.0, 1.0)?;
            check("shape.scale", f32::from(s.scale), 10.0, 500.0)?;
            check("shape.bristle.hair_size", s.bristle.hair_size, 0.0, 1.0)?;
            check("shape.bristle.hair_min", s.bristle.hair_min, 0.0, 1.0)?;
            check("shape.bristle.randomize", s.bristle.randomize, 0.0, 1.0)?;
            check(
                "shape.bristle.direction",
                f32::from(s.bristle.direction),
                0.0,
                2.0,
            )?;
        }
        if let Some(sc) = &self.scatter {
            sc.validate()
                .map_err(|e| Error::Invalid(format!("brush.scatter: {e}")))?;
        }
        if let Some(t) = &self.texture {
            check("texture.strength", t.strength, 0.0, 1.0)?;
            check("texture.scale", f32::from(t.scale), 10.0, 500.0)?;
        }
        Ok(())
    }

    /// The stroke removes paint.
    pub fn erases(&self) -> bool {
        matches!(self.tool, ToolKind::Eraser | ToolKind::BinaryEraser)
    }

    /// Mixing settings, for the tools that mix paint with the canvas.
    pub fn mix(&self) -> Option<MixParams> {
        self.tool.mixes().then(|| MixParams {
            blending: self.blending,
            dilution: self.dilution,
            persistence: self.persistence,
            blend_by_pressure: self.blend_by_pressure,
            blur_pressure: self.blur_pressure,
            blend_sensitivity: self.details.blend_sensitivity,
            blur: self.tool == ToolKind::Watercolor,
            marker: self.tool == ToolKind::Marker,
            dilution_by_pressure: self
                .details
                .dilution_by_pressure
                .unwrap_or(self.blend_by_pressure),
        })
    }

    /// Diameter at `pressure`.
    pub fn diameter_at(&self, pressure: f32) -> f32 {
        if !self.size_by_pressure {
            return self.size;
        }
        let p = pressure_curve(pressure, self.details.size_sensitivity);
        self.size * (self.min_size + (1.0 - self.min_size) * p)
    }

    /// Density at `pressure`.
    pub fn density_at(&self, pressure: f32) -> f32 {
        if !self.density_by_pressure {
            return self.density;
        }
        let p = pressure_curve(pressure, self.details.density_sensitivity);
        self.density * (self.min_density + (1.0 - self.min_density) * p)
    }
}

/// The JSON form of [`BrushParams`]: every field optional, defaults from
/// the tool preset.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "BrushParams")]
pub struct BrushSpec {
    /// Omitted fields use the selected tool's factory preset. The default
    /// pencil is 1 px, hard, with pressure on size. Airbrush is 50 px with
    /// the softest edge. Brush, watercolor and marker are 50 px and mix
    /// with the layer: blending/dilution/persistence are 0.5/0/0.5,
    /// 0.3/0.3/0.5 and 0.5/0/0.8 respectively. Eraser is 50 px, hard,
    /// with no pressure. Blur and smudge are 50 px with the softest edge
    /// and strengths 1 and 0.9. Effect pen is 50 px, hard, in normal mode.
    /// Scatter is 50 px and starts with SAI's 星 (star) picture. Binary and
    /// pixel_pen are 1 px; binary_eraser is 50 px.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolKind>,
    /// Diameter in pixels at full pressure (0.1..=5000).
    #[schemars(range(min = 0.1, max = 5000.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// Brush color (default black). Ignored by eraser, blur and smudge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Paint density (opacity of the stroke) at full pressure, 0..=1
    /// (default 0.9 for smudge, 1 otherwise). One pass of a non-mixing tool reaches it; going back over
    /// the same spot within the stroke builds up further, as in SAI 2.
    /// Blur/smudge instead use this as per-dab strength.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    /// Edge hardness 0..=1. SAI has five steps: 0 (softest), 0.5, 0.75,
    /// 0.9, 1 (hardest, antialiased hard edge).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardness: Option<f32>,
    /// Diameter at zero pressure as a fraction of `size`, 0..=1 (used when
    /// `size_by_pressure`).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size: Option<f32>,
    /// Density at zero pressure as a fraction of `density`, 0..=1 (used
    /// when `density_by_pressure`).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_density: Option<f32>,
    /// Pen pressure changes the diameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_by_pressure: Option<bool>,
    /// Pen pressure changes the density.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_by_pressure: Option<bool>,
    /// Distance between dabs as a fraction of the diameter, 0..=2; 0 (the
    /// default) uses SAI's own spacing rule.
    #[schemars(range(min = 0.0, max = 2.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f32>,
    /// SAI "Sharpness", 0..=1: narrows the antialiased edge of thin brushes.
    /// Defaults to 0.5 for pencil, airbrush, brush, eraser, blur and effect_pen;
    /// 0 for the other tools.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpness: Option<f32>,
    /// SAI "Ver1 Prs Spec." (on for watercolor and marker): pressure scales
    /// the dab opacity by pressure^1.2 instead of changing the target density.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ver1_density: Option<bool>,
    /// SAI "Amplify Density", 0..=1 (0.5 for watercolor and marker).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amplify: Option<f32>,
    /// Mixing tools (brush, watercolor, marker): blending 0..=1 — how much
    /// of the canvas color goes into the paint.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blending: Option<f32>,
    /// Mixing tools: dilution 0..=1 — how much of the canvas transparency
    /// the paint picks up (on an empty layer, high dilution paints faintly).
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dilution: Option<f32>,
    /// Mixing tools: persistence 0..=1 — how far picked-up color is dragged
    /// along the stroke.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistence: Option<f32>,
    /// When true (default), mixing tools only smear below `blur_pressure` and lay no new color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_by_pressure: Option<bool>,
    /// Mixing tools lay no new color below this 0..=1 pressure threshold (default 0.5, marker 0) when `blend_by_pressure` is true.
    #[schemars(range(min = 0.0, max = 1.0))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur_pressure: Option<f32>,
    /// SAI's 形状 (brush shape): a texture from SAI's `brushfom\blotmap`
    /// folder eating into the dab edge, e.g. {"name": "渗化", "strength":
    /// 0.5}. Omitted: plain circle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<BrushShape>,
    /// SAI's 纹理 (brush texture) from the `brushtex` folder, e.g. {"name":
    /// "画布", "strength": 0.9}; without a name it uses the layer's paper.
    /// Omitted: no texture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<BrushTexture>,
    /// Shape inversion, ordinary picture stamps, blur width and smudge coloring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<BrushDetails>>,
    /// Tool "scatter" (散布): the picture (`shape`, a name from SAI's
    /// scatter folder) and how copies are strewn: scattering, count, size,
    /// angle and color jitter. Omitted fields take SAI's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scatter: Option<Box<crate::scatter::ScatterParams>>,
    /// Tool "effect_pen" (特效笔): the blend mode its stroke is laid with,
    /// like a layer's (multiply, screen, overlay, …; default normal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<crate::BlendMode>,
}

impl From<BrushSpec> for BrushParams {
    fn from(s: BrushSpec) -> Self {
        let p = s.tool.unwrap_or_default().preset();
        BrushParams {
            tool: p.tool,
            size: s.size.unwrap_or(p.size),
            color: s.color.unwrap_or(p.color),
            density: s.density.unwrap_or(p.density),
            hardness: s.hardness.unwrap_or(p.hardness),
            min_size: s.min_size.unwrap_or(p.min_size),
            min_density: s.min_density.unwrap_or(p.min_density),
            size_by_pressure: s.size_by_pressure.unwrap_or(p.size_by_pressure),
            density_by_pressure: s.density_by_pressure.unwrap_or(p.density_by_pressure),
            spacing: s.spacing.unwrap_or(p.spacing),
            sharpness: s.sharpness.unwrap_or(p.sharpness),
            ver1_density: s.ver1_density.unwrap_or(p.ver1_density),
            amplify: s.amplify.unwrap_or(p.amplify),
            blending: s.blending.unwrap_or(p.blending),
            dilution: s.dilution.unwrap_or(p.dilution),
            persistence: s.persistence.unwrap_or(p.persistence),
            blend_by_pressure: s.blend_by_pressure.unwrap_or(p.blend_by_pressure),
            blur_pressure: s.blur_pressure.unwrap_or(p.blur_pressure),
            details: s.details.unwrap_or_default(),
            shape: s.shape.or(p.shape),
            texture: s.texture.or(p.texture),
            scatter: s.scatter.or(p.scatter),
            blend: s.blend.unwrap_or(p.blend),
        }
    }
}

impl From<BrushParams> for BrushSpec {
    fn from(b: BrushParams) -> Self {
        BrushSpec {
            tool: Some(b.tool),
            size: Some(b.size),
            color: Some(b.color),
            density: Some(b.density),
            hardness: Some(b.hardness),
            min_size: Some(b.min_size),
            min_density: Some(b.min_density),
            size_by_pressure: Some(b.size_by_pressure),
            density_by_pressure: Some(b.density_by_pressure),
            spacing: Some(b.spacing),
            sharpness: Some(b.sharpness),
            ver1_density: Some(b.ver1_density),
            amplify: Some(b.amplify),
            blending: Some(b.blending),
            dilution: Some(b.dilution),
            persistence: Some(b.persistence),
            blend_by_pressure: Some(b.blend_by_pressure),
            blur_pressure: Some(b.blur_pressure),
            details: Some(b.details),
            shape: b.shape,
            texture: b.texture,
            scatter: b.scatter,
            blend: Some(b.blend),
        }
    }
}

impl JsonSchema for BrushParams {
    fn schema_name() -> Cow<'static, str> {
        "BrushParams".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        BrushSpec::json_schema(generator)
    }
}

/// Convert a premultiplied layer pixel to the Pixel Art pen's foreground
/// color and separate 8-bit opacity. On an empty color pixel the existing
/// foreground RGB survives.
///
/// The work happens on a 14-bit integer scale (16384 = one): each channel is
/// rounded to that scale, colour is un-premultiplied with truncation and
/// capped at one, then rounded to 8 bits. Opacity below 1/256 counts as an
/// empty pixel; opacity goes to 8 bits truncated.
pub fn pixel_pen_sample(pixel: [f32; 4]) -> (Option<Color>, u8) {
    /// One on the 14-bit scale.
    const ONE: u32 = 1 << 14;
    /// Opacity below 1/256 (64 in 16384) counts as an empty pixel.
    const MIN_ALPHA: u32 = ONE / 256;
    /// Half an 8-bit step on the 14-bit scale, 16384 / 510 ≈ 32.1 rounded
    /// down: added before truncating to 8 bits so colour rounds to nearest.
    const HALF_STEP: u32 = 32;
    let word = |v: f32| (v.clamp(0.0, 1.0) * ONE as f32).round() as u32;
    // Truncates; at most 255 for inputs up to ONE + HALF_STEP.
    let to_u8 = |v: u32| (v * 255 / ONE) as u8;
    let alpha = word(pixel[3]);
    if alpha < MIN_ALPHA {
        return (None, 0);
    }
    let channel = |v| {
        let straight = (word(v) * ONE / alpha).min(ONE);
        to_u8(straight + HALF_STEP)
    };
    (
        Some(Color([
            channel(pixel[0]),
            channel(pixel[1]),
            channel(pixel[2]),
        ])),
        to_u8(alpha),
    )
}

/// One input sample in canvas coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// Pen pressure 0..=1 (default 1).
    #[serde(default = "full_pressure")]
    pub pressure: f32,
    /// Pen-tip direction in clockwise degrees from canvas +X. Omit for legacy brush placement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_angle: Option<f32>,
}

/// Exactly half a turn keeps its sign, as in SAI 2.
pub(crate) fn angle_delta(from: f32, to: f32) -> f32 {
    let d = (f64::from(to) - f64::from(from)) % 360.0;
    (if d > 180.0 {
        d - 360.0
    } else if d < -180.0 {
        d + 360.0
    } else {
        d
    }) as f32
}

impl StrokePoint {
    /// The tip angle follows the shortest arc. Between measured and unmeasured
    /// samples, hold the one available direction.
    pub(crate) fn tip_angle_at(self, end: Self, t: f32) -> Option<f32> {
        match (self.tip_angle, end.tip_angle) {
            (a, _) if t == 0.0 => a,
            (_, b) if t == 1.0 => b,
            (Some(a), Some(b)) if a == b => Some(a),
            (Some(a), Some(b)) => Some((a % 360.0 + angle_delta(a, b) * t).rem_euclid(360.0)),
            (a, b) => a.or(b),
        }
    }
}

fn full_pressure() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_pen_sample_rounds_on_the_14_bit_scale() {
        let q = |v: u32| v as f32 / 16384.0;
        // below 1/256 opacity the pixel counts as empty
        assert_eq!(pixel_pen_sample([q(63); 4]), (None, 0));
        // at 1/256: colour un-premultiplies and rounds to nearest, opacity truncates to 0
        assert_eq!(
            pixel_pen_sample([q(64), q(0), q(32), q(64)]),
            (Some(Color([255, 0, 127])), 0)
        );
        assert_eq!(
            pixel_pen_sample([0.2, 0.2, 0.2, 1.0]),
            (Some(Color([51; 3])), 255)
        );
        assert_eq!(
            pixel_pen_sample([0.0, 0.0, 0.0, q(16383)]),
            (Some(Color([0; 3])), 254)
        );
        // colour above alpha is capped at full
        assert_eq!(
            pixel_pen_sample([1.0, 1.0, 1.0, 0.5]),
            (Some(Color([255; 3])), 127)
        );
    }

    #[test]
    fn optional_tip_angle_round_trips_and_preserves_half_turn_signs() {
        let old: StrokePoint = serde_json::from_str(r#"{"x":0,"y":1}"#).unwrap();
        assert_eq!((old.pressure, old.tip_angle), (1.0, None));
        assert!(
            serde_json::to_value(old)
                .unwrap()
                .get("tip_angle")
                .is_none()
        );
        let tip = |degrees| StrokePoint {
            tip_angle: Some(degrees),
            ..old
        };
        assert_eq!(tip(360.).tip_angle_at(tip(180.), 0.5), Some(270.));
        assert_eq!(tip(0.).tip_angle_at(tip(180.), 0.5), Some(90.));
        assert_eq!(old.tip_angle_at(tip(30.), 0.5), Some(30.));
        assert_eq!(tip(30.).tip_angle_at(old, 1.), None);
        assert_eq!(
            serde_json::from_value::<StrokePoint>(serde_json::to_value(tip(0.)).unwrap()).unwrap(),
            tip(0.)
        );
    }

    #[test]
    fn empty_json_is_the_default_pencil() {
        let b: BrushParams = serde_json::from_str("{}").unwrap();
        assert_eq!(b, BrushParams::default());
        assert_eq!(b.tool, ToolKind::Pencil);
        assert_eq!(b.size, 1.0);
        assert!(b.mix().is_none());
    }

    #[test]
    fn omitted_fields_take_the_tool_preset() {
        let b: BrushParams =
            serde_json::from_str(r##"{"tool":"watercolor","size":30,"color":"#336699"}"##).unwrap();
        assert_eq!(b.size, 30.0);
        assert_eq!(b.color, Color([0x33, 0x66, 0x99]));
        assert_eq!((b.blending, b.dilution, b.persistence), (0.3, 0.3, 0.5));
        let m = b.mix().unwrap();
        assert!(m.blur && !m.marker && b.ver1_density);
        let e: BrushParams = serde_json::from_str(r#"{"tool":"eraser"}"#).unwrap();
        assert!(e.erases() && !e.size_by_pressure && e.hardness == 1.0);
    }

    #[test]
    fn factory_mixing_and_scatter_settings() {
        let brush = ToolKind::Brush.preset();
        let marker = ToolKind::Marker.preset();
        assert_eq!((brush.blending, brush.sharpness), (0.5, 0.5));
        assert_eq!((marker.blending, marker.persistence), (0.5, 0.8));

        let b = ToolKind::Scatter.preset();
        assert_eq!((b.size, b.min_size, b.hardness), (50.0, 0.5, 0.0));
        assert!(b.size_by_pressure && b.density_by_pressure);
        let sc = b.scatter.unwrap();
        assert_eq!(sc.shape, "星");
        assert_eq!((sc.scaling, sc.spacing, sc.scattering), (0.5, 0.5, 1.0));
    }

    #[test]
    fn serializes_round_trip_and_rejects_unknown_fields() {
        for tool in ToolKind::ALL {
            let b = BrushParams {
                size: 33.0,
                ..tool.preset()
            };
            let json = serde_json::to_string(&b).unwrap();
            assert_eq!(serde_json::from_str::<BrushParams>(&json).unwrap(), b);
            b.validate().unwrap();
        }
        assert!(serde_json::from_str::<BrushParams>(r#"{"opacity":0.5}"#).is_err());
    }

    #[test]
    fn keep_opacity_and_sharp_blot_default_to_the_old_behavior() {
        // older JSON without the fields: no keepaf, legacy (exact-centre) blot
        let old: BrushParams =
            serde_json::from_str(r#"{"tool":"brush","details":{"invert_blot":true}}"#).unwrap();
        assert!(!old.details.keep_opacity);
        assert_eq!(old.details.sharp_blot, None);
        let b: BrushParams = serde_json::from_str(
            r#"{"tool":"brush","details":{"keep_opacity":true,"sharp_blot":false}}"#,
        )
        .unwrap();
        assert!(b.details.keep_opacity);
        assert_eq!(b.details.sharp_blot, Some(false));
        let json = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<BrushParams>(&json).unwrap(), b);
        // a new Basic-group tool starts with SAI's blotsharpf = 0
        assert_eq!(
            ToolKind::Pencil.basic_preset().details.sharp_blot,
            Some(false)
        );
        assert_eq!(ToolKind::Pencil.preset().details.sharp_blot, None);
    }

    #[test]
    fn schema_lists_the_fields() {
        let schema = serde_json::to_value(schemars::schema_for!(BrushParams)).unwrap();
        let props = schema["properties"].as_object().unwrap();
        for k in [
            "tool",
            "size",
            "density",
            "hardness",
            "blending",
            "sharpness",
        ] {
            assert!(props.contains_key(k), "{k} missing in {schema}");
        }
    }

    #[test]
    fn independent_sensitivities_match_sai_breakpoints_and_old_defaults() {
        assert_eq!(pressure_curve(0.5, 0), 0.125);
        assert_eq!(pressure_curve(0.5, 50), 0.25);
        assert_eq!(pressure_curve(0.5, 100), 0.5);
        assert_eq!(pressure_curve(0.5, 160), 0.8);
        assert_eq!(pressure_curve(0.75, 160), 1.0);
        for s in [0, 50, 100, 160, 200] {
            assert_eq!(pressure_curve(0.0, s), 0.0);
            assert_eq!(pressure_curve(1.0, s), 1.0);
        }
        let b = ToolKind::Brush.basic_preset();
        assert_eq!(
            (b.details.size_sensitivity, b.details.density_sensitivity),
            (100, 160)
        );
        assert!(b.details.flatten);
        let mut old = serde_json::to_value(&b).unwrap();
        old.as_object_mut().unwrap().remove("details");
        let replay: BrushParams = serde_json::from_value(old).unwrap();
        assert_eq!(*replay.details, BrushDetails::default());
    }

    #[test]
    fn pressure_scales_size_and_density() {
        let b = ToolKind::Airbrush.preset();
        assert_eq!(b.diameter_at(0.0), 25.0);
        assert_eq!(b.diameter_at(1.0), 50.0);
        assert_eq!(b.density_at(0.5), 0.5);
        let bad = BrushParams {
            size: 0.0,
            ..Default::default()
        };
        assert!(bad.validate().is_err());
    }
}
