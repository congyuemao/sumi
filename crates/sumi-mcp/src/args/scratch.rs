use schemars::JsonSchema;
use serde::Deserialize;
use sumi_core::{BrushParams, Color, StrokePoint};

/// One stroke on the scratch pad.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PadStroke {
    /// Path in pad pixels (origin top-left), with pressure 0..=1 and optional
    /// tip_angle in clockwise degrees from the pad's positive X axis.
    pub points: Vec<StrokePoint>,
    /// The same brush settings as draw_stroke (omitted fields take the
    /// tool's defaults).
    #[serde(default)]
    pub brush: BrushParams,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScratchPaintArgs {
    /// Strokes to paint on the pad, in order (may be empty, e.g. to only
    /// clear or look).
    #[serde(default)]
    pub strokes: Vec<PadStroke>,
    /// Start from a clean pad before painting (default false).
    #[serde(default)]
    pub clear: bool,
    /// Pad size [width, height] in pixels when (re)made by `clear`, 32..=1024
    /// each (default 512 x 320). The pad keeps its size otherwise.
    #[serde(default)]
    pub size: Option<[u32; 2]>,
    /// Pad colour when (re)made by `clear` (default white). The pad is
    /// opaque paint, so mixing tools mix with it like with paper.
    #[serde(default)]
    pub background: Option<Color>,
    /// Longest side of the returned picture (16..=1024, default 512).
    #[serde(default)]
    #[schemars(range(min = 16, max = 1024))]
    pub max_size: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScratchPickArgs {
    /// Pad pixels to read, [[x, y], …] (1..=64 of them).
    pub points: Vec<[i32; 2]>,
}
