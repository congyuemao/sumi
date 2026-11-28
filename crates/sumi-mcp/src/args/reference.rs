use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sumi_core::LayerId;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetReferenceArgs {
    /// A PNG or JPEG file to use as the reference (absolute path) …
    #[serde(default)]
    pub path: Option<String>,
    /// … or the PNG / JPEG itself, base64-encoded.
    #[serde(default)]
    pub png_base64: Option<String>,
    /// Adopt the already-open reference with this id from window_state.references
    /// (--attach only). Ids stay valid when other reference windows close.
    #[serde(default)]
    pub window: Option<u64>,
    /// Canvas position of the reference's top-left corner (default 0, 0).
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    /// Canvas pixels per reference pixel (default: fitted inside the
    /// canvas; 1 = pixel for pixel).
    #[serde(default)]
    pub scale: Option<f32>,
    /// Remove the reference instead.
    #[serde(default)]
    pub clear: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompareMode {
    /// Painting left, reference right, same area and scale (default).
    #[default]
    SideBySide,
    /// The reference blended over the painting.
    Overlay,
    /// The reference alone.
    Reference,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CompareViewArgs {
    /// Canvas area [x0, y0, x1, y1] to compare (default the whole canvas).
    #[serde(default)]
    pub region: Option<[u32; 4]>,
    /// "side_by_side" (default), "overlay" or "reference".
    #[serde(default)]
    pub mode: CompareMode,
    /// Overlay: how much of the reference shows, 0..=1 (default 0.5).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub opacity: Option<f32>,
    /// Show only these layers of the painting (folders with their contents),
    /// without changing their visibility in the document.
    #[serde(default)]
    pub layers: Option<Vec<LayerId>>,
    /// Longest side of the view, 16..=2048 (default 768). side_by_side
    /// returns two such views next to each other (each at most 1024), so
    /// the image is about twice as wide; pass `region` to look closer.
    #[serde(default)]
    pub max_size: Option<u32>,
    /// Grid lines every this many canvas pixels, on both halves.
    #[serde(default)]
    pub grid: Option<u32>,
}
