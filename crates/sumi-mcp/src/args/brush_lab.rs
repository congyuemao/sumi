//! Arguments for the isolated brush test bench.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use sumi_core::{BrushParams, Color};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewBrushArgs {
    /// One to three brushes, in left-to-right panel order. Uses exactly the
    /// same brush JSON and tool defaults as draw_stroke, including each brush's
    /// optional ink color (color, "#rrggbb").
    // Resolve each entry inside the tool so even type errors name the brush.
    #[schemars(with = "Vec<BrushParams>", length(min = 1, max = 3))]
    pub brushes: Vec<Value>,
    /// Card paper color, "#rrggbb" (default white).
    pub background: Option<Color>,
    /// 2..=8 paint colors ("#rrggbb"), left to right under all four rows
    /// on the stroke layer. Omit for blue/gold paint under row three only.
    #[schemars(length(min = 2, max = 8))]
    pub bands: Option<Vec<Color>>,
    /// Maximum returned image side, 16..=2048 (default 768); never upscales.
    #[serde(default)]
    #[schemars(range(min = 16, max = 2048))]
    pub max_size: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PreviewPaperArgs {
    /// Paper texture name (list_assets kind "paper").
    pub name: String,
    /// Strengths to show side by side, 1..=6 values in percent 0..=100 as
    /// set_paper takes them (default 10, 25, 50, 75, 100).
    #[serde(default)]
    pub strengths: Option<Vec<u16>>,
    /// Texture scale in percent, 10..=500 (default 100 = its own size).
    #[serde(default)]
    pub scale: Option<u16>,
    /// Paint colour of the swatches (default a mid brown).
    #[serde(default)]
    pub color: Option<sumi_core::Color>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveBrushPresetArgs {
    /// Preset name; saving an existing name replaces it. Built-in preset
    /// names are taken.
    pub name: String,
    /// The brush (same JSON as draw_stroke's brush; omitted fields take the
    /// tool's defaults and are stored resolved). Omit to delete the preset.
    #[serde(default)]
    #[schemars(with = "Option<BrushParams>")]
    pub brush: Option<Value>,
    /// One sentence: what the brush is for.
    #[serde(default, rename = "use")]
    pub usage: Option<String>,
}
