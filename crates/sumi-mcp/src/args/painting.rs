//! Arguments for raster painting and image placement.

use schemars::JsonSchema;

use super::{BrushInput, BrushMap, Look};
use serde::Deserialize;
use sumi_core::selection::FillMode;
use sumi_core::{Color, LayerId, SampleSource, StrokePoint, Target};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BucketArgs {
    pub layer: LayerId,
    /// The pixel to start from (canvas pixels from the top-left).
    pub x: f64,
    pub y: f64,
    pub color: Color,
    /// Compare the colors of this layer (default: the layer being filled);
    /// set `merged` instead to compare all visible layers merged.
    #[serde(default)]
    pub sample_layer: Option<LayerId>,
    /// Compare all visible layers merged (without the paper), like the
    /// "Canvas" sample mode.
    #[serde(default)]
    pub merged: bool,
    /// 0..=255 color difference, or enclosed alpha threshold (default 0).
    #[serde(default)]
    pub tolerance: Option<u8>,
    /// connected (default): connected similar RGBA; enclosed: connected alpha
    /// <= tolerance (opaque seed falls back to connected); all_similar: all
    /// matching pixels, ignoring gap. Expand applies to every mode.
    #[serde(default)]
    pub mode: FillMode,
    /// Explicit sample source: {"layer": id}, "flattened", or "marked".
    /// Marked merges visible marked raster layers without paper; no marked
    /// layers means a fully transparent sample. Overrides legacy layer/merged options.
    #[serde(default)]
    pub source: Option<SampleSource>,
    /// Treat gaps in outlines up to 2*gap px as closed (0..=20).
    #[serde(default)]
    pub gap: Option<u32>,
    /// Grow the area by this many px under the line (0..=10).
    #[serde(default)]
    pub expand: Option<u32>,
    /// Also take semi-transparent specks at line tips.
    #[serde(default)]
    pub omissions: bool,
    /// Smooth region edges.
    #[serde(default)]
    pub antialias: bool,
    /// With marked sampling, exclude foreground-colored paint on the target layer.
    #[serde(default)]
    pub ignore_filled: bool,
    /// 0..=1, default 1.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PlaceImageArgs {
    /// A PNG, JPEG, BMP or TGA file to read (absolute path) …
    #[serde(default)]
    pub path: Option<String>,
    /// … or the PNG, JPEG, BMP or TGA data, base64-encoded.
    #[serde(default)]
    pub png_base64: Option<String>,
    /// Canvas position of the image's top-left corner (default 0, 0).
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    /// Put the new layer right above this layer (default: on top).
    #[serde(default)]
    pub above: Option<LayerId>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PickArgs {
    pub x: i32,
    pub y: i32,
    /// Read one layer's own pixels (a folder: its layers as they show
    /// inside it); omit to read the picture as shown, over the paper.
    #[serde(default)]
    pub layer: Option<LayerId>,
    /// Read the reference picture (set_reference) at this canvas pixel
    /// instead of the document.
    #[serde(default)]
    pub reference: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StrokeArgs {
    /// Required but ignored for target selection; need not identify a layer.
    pub layer: LayerId,
    /// Path of the stroke in canvas pixels; origin is the top-left corner.
    /// Pressure (0..=1, default 1) changes size and/or density per the brush.
    /// Optional tip_angle is clockwise degrees from canvas +X for pen-direction tips.
    pub points: Vec<StrokePoint>,
    /// Optional input stabilizer level ("0".."15" or "S-1".."S-7").
    /// When omitted, samples are unsmoothed. The brush may still request cubic interpolation.
    /// An interpolated or stabilized stroke can contain up to one million output samples.
    #[serde(default)]
    pub stabilizer: Option<String>,
    /// Brush settings. Omitted fields use the selected tool preset.
    /// An empty brush is a 1 px black pencil. Set `size` for a wider stroke.
    /// Use `base` to inherit a named brush, then override individual fields.
    /// Nested objects replace the corresponding settings as a whole.
    #[serde(default)]
    pub brush: BrushInput,
    /// Named brushes for this call, searched before saved presets.
    #[serde(default)]
    pub brushes: BrushMap,
    /// "pixels" (default) or "mask": paint on the layer's mask instead —
    /// dark colors hide, light colors reveal, the eraser reveals.
    /// "selection": add coverage, or remove it with eraser; ignores layer,
    /// locks and color. Mixing kinds act as plain paint. Blur/smudge work on
    /// pixels (never add color); target mask refuses these two kinds.
    #[serde(default)]
    pub target: Target,
    /// Override the active symmetry ruler for this stroke only. Angles
    /// are radians from the +x axis; y points down.
    #[serde(default)]
    pub symmetry: Option<sumi_core::symmetry::Symmetry>,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FillArgs {
    pub layer: LayerId,
    pub color: Color,
    /// 0..=1, default 1.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// "pixels" (default) or "mask" (black hides, white reveals).
    #[serde(default)]
    pub target: Target,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClearArgs {
    pub layer: LayerId,
    /// "pixels" (default) or "mask" (reveal everything / the selection).
    #[serde(default)]
    pub target: Target,
}
