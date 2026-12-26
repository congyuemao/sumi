//! Arguments for document layers, masks, filters, and linework.

use schemars::JsonSchema;

use super::Look;
use serde::Deserialize;
use sumi_core::{BlendMode, Color, LayerId, Locks, MaskInit, StrokePoint};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NewDocumentArgs {
    /// Canvas width in pixels (1..=100000).
    pub width: u32,
    /// Canvas height in pixels (1..=100000).
    pub height: u32,
    /// Paper color, default "#ffffff". Ignored when `transparent` is true.
    #[serde(default)]
    pub background: Option<Color>,
    /// Transparent canvas instead of paper.
    #[serde(default)]
    pub transparent: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddLayerArgs {
    #[serde(default)]
    pub name: Option<String>,
    /// Put the new layer directly above this layer id (in that layer's
    /// folder); default is the top.
    #[serde(default)]
    pub above: Option<LayerId>,
    /// Put the new layer on top of this folder (or, with `above`, the
    /// folder `above` is in). Default: the top level.
    #[serde(default)]
    pub parent: Option<LayerId>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddFolderArgs {
    #[serde(default)]
    pub name: Option<String>,
    /// Put the folder directly above this layer id; default is the top of
    /// `parent` (or of the document).
    #[serde(default)]
    pub above: Option<LayerId>,
    /// Create it inside this folder.
    #[serde(default)]
    pub parent: Option<LayerId>,
    /// Pass-through: its layers blend straight onto what is below the
    /// folder. Default false: they are composited on their own first, then
    /// the folder blends with its own blend mode and opacity.
    #[serde(default)]
    pub pass_through: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GroupArgs {
    /// Sibling layer ids (same folder) to put into a new folder.
    pub layers: Vec<LayerId>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FolderArg {
    pub folder: LayerId,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaskAction {
    /// Give the layer a mask (see `init`).
    Add,
    /// Remove the mask; the whole layer shows again.
    Delete,
    /// Bake the mask into the pixels and remove it (raster layers only).
    Apply,
    /// Hidden becomes visible and the other way round.
    Invert,
    /// Switch the mask on.
    Enable,
    /// Switch the mask off without removing it.
    Disable,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MaskArgs {
    pub layer: LayerId,
    pub action: MaskAction,
    /// For "add": "reveal_all" (default, nothing hidden), "hide_all", or
    /// "from_selection" (the selected part stays visible).
    #[serde(default)]
    pub init: MaskInit,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetMaskArgs {
    pub layer: LayerId,
    /// Longest side of the returned image (16..=1024, default 256).
    #[serde(default)]
    pub max_size: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LayerArg {
    pub layer: LayerId,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AdjustHueSaturationArgs {
    /// Raster layer to adjust, limited to the selection and layer locks.
    pub layer: LayerId,
    /// Hue rotation in degrees (-180..=180), default 0; absolute hue with colorize.
    #[serde(default)]
    pub hue: f32,
    /// -100..=100, default 0. Colorize uses fixed (saturation + 100)/200.
    #[serde(default)]
    pub saturation: f32,
    /// -100..=100, default 0; extremes give black/white.
    #[serde(default)]
    pub lightness: f32,
    /// Set hue and fixed saturation, keeping lightness; default false.
    #[serde(default)]
    pub colorize: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AdjustBrightnessContrastArgs {
    /// Raster layer to adjust, limited to the selection and layer locks.
    pub layer: LayerId,
    /// Shift lightness toward black/white (-100..=100), default 0.
    #[serde(default)]
    pub brightness: f32,
    /// Scale RGB around mid-grey by 1 + contrast/100 (-100..=100), default 0.
    #[serde(default)]
    pub contrast: f32,
    /// Scale HSL color intensity (-100..=100), default 0.
    #[serde(default)]
    pub saturation: f32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GaussianBlurArgs {
    /// Raster layer to blur, limited to the selection and layer locks.
    pub layer: LayerId,
    /// Gaussian sigma in pixels (0.1..=1000), default 1. Large radii can be slow.
    #[serde(default = "one")]
    pub radius: f32,
    /// With a selection: false (default) averages only selected pixels;
    /// true also uses the pixels around it, blending
    /// the selection's edge with its surroundings.
    #[serde(default)]
    pub sample_outside: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListAssetsArgs {
    /// "shape" (brush.shape names, blotmap files), "texture" (brush.texture
    /// names, brushtex files), "paper" (set_paper names, papertex files),
    /// "bristle", "brush_shape" (brshape picture tip) or "scatter".
    pub kind: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateAssetArgs {
    /// Source layer id from document_info or add_layer.
    pub layer: LayerId,
    /// paper, texture, shape (blotmap), brush_shape, bristle or scatter.
    pub kind: String,
    /// New filename stem, without an extension or folder. Must be unused.
    pub name: String,
    /// white_on_black (default), black_on_white or alpha. Bristles use black_on_white.
    /// argb is a valid scatter image type but produces no file. This export
    /// command requires a file-producing mode and returns an error for argb.
    pub mode: Option<sumi_core::texture::ImageType>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetLayerEffectArgs {
    pub layer: LayerId,
    /// "none", "water_fringe" (水彩边界: paint thickens along the edge of the
    /// painted area) or "binary_color" (颜色二值化: every channel full or empty).
    pub effect: String,
    /// water_fringe width 1..=15 (default 2).
    #[serde(default)]
    pub width: Option<u16>,
    /// water_fringe strength 0..=100 (default 100).
    #[serde(default)]
    pub strength: Option<u16>,
    /// binary_color threshold 0..=100 (default 50).
    #[serde(default)]
    pub threshold: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddFigureArgs {
    /// A shape layer (add_shape_layer).
    pub layer: LayerId,
    /// "rectangle" (default), "ellipse" or "triangle" (apex at the top).
    #[serde(default)]
    pub kind: sumi_core::linework::FigureKind,
    /// The figure's box [x0, y0, x1, y1] in canvas pixels.
    pub rect: [f64; 4],
    /// Fill color, e.g. "#3060ff" (default black).
    #[serde(default)]
    pub color: Option<sumi_core::Color>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddPenLayerArgs {
    #[serde(default)]
    pub name: Option<String>,
    /// Put it directly above this layer (default: on top).
    #[serde(default)]
    pub above: Option<LayerId>,
    /// Put it on top of this folder.
    #[serde(default)]
    pub parent: Option<LayerId>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PenStrokeArgs {
    /// Override the active ruler for this path only.
    #[serde(default)]
    pub symmetry: Option<sumi_core::symmetry::Symmetry>,
    /// A pen layer (add_pen_layer).
    pub layer: LayerId,
    /// Canvas points with pressure (0..=1). Points also accept tip_angle
    /// in clockwise degrees from +X. Vector paths retain geometry and pressure.
    pub points: Vec<StrokePoint>,
    /// Color, width (size, px), density, min_size (width at zero pressure
    /// as a fraction), hardness 0..=4. Default: black, 3 px, hardest.
    #[serde(default)]
    pub style: sumi_core::linework::PenStyle,
    /// How far (px) the curve may stray from the points, 0.1..=100 (default 1).
    #[serde(default)]
    pub tolerance: Option<f32>,
    /// "bezier" (editable cubic handles), "normal" (default) or "ver1" (the Ver.1 curve style).
    #[serde(default)]
    pub curve: sumi_core::linework::PenCurve,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PenPathArgs {
    /// Override the active ruler for this path only.
    #[serde(default)]
    pub symmetry: Option<sumi_core::symmetry::Symmetry>,
    pub layer: LayerId,
    /// The nodes: a smooth curve passes through them; `sharp` nodes are
    /// corners. `pressure` (0..=1) is the line width there as a fraction of
    /// style.size — taper ends with low pressure for an inked look.
    /// Optional handle_in/handle_out are absolute canvas coordinates.
    pub nodes: Vec<sumi_core::linework::PenNode>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub style: sumi_core::linework::PenStyle,
    /// "bezier" (editable cubic handles), "normal" (default) or "ver1" (the Ver.1 curve style).
    #[serde(default)]
    pub curve: sumi_core::linework::PenCurve,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PenLayerArgs {
    pub layer: LayerId,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditPenArgs {
    /// For action geometry: duplicate or connect paths, transform selected nodes, or edit a handle.
    #[serde(default)]
    pub geometry: Option<sumi_core::linework::geometry::GeometryEdit>,
    pub layer: LayerId,
    /// "delete" (paths), "style" (paths + color and/or size), "move"
    /// (paths + dx, dy) or "set_nodes" (one path + nodes, optional closed).
    pub action: String,
    /// For action "pressure": node ID returned by get_pen_paths.
    #[serde(default)]
    pub node: Option<u32>,
    /// For action "pressure": set, insert, move or delete. Point IDs belong to the node.
    #[serde(default)]
    pub edit: Option<sumi_core::linework::PressureEdit>,
    /// Path ids (from pen_stroke / pen_path / get_pen_paths).
    #[serde(default)]
    pub paths: Vec<u32>,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub size: Option<f32>,
    /// "style": density 0..=1.
    #[serde(default)]
    pub density: Option<f32>,
    /// "style": hardness 0..=4.
    #[serde(default)]
    pub hardness: Option<u8>,
    /// "style": binary (no anti-aliasing) on/off.
    #[serde(default)]
    pub binary: Option<bool>,
    #[serde(default)]
    pub dx: Option<f64>,
    #[serde(default)]
    pub dy: Option<f64>,
    #[serde(default)]
    pub nodes: Option<Vec<sumi_core::linework::PenNode>>,
    #[serde(default)]
    pub closed: Option<bool>,
    /// "erase": the eraser's way (canvas points; one point = a dab).
    #[serde(default)]
    pub points: Option<Vec<[f64; 2]>>,
    /// "erase": eraser radius in px (default 5).
    #[serde(default)]
    pub radius: Option<f64>,
    /// "erase": "touched" (default, only under the eraser), "intersection"
    /// (to the nearest crossings) or "whole".
    #[serde(default)]
    pub extent: sumi_core::linework::EraseExtent,
    /// Layer scope and optional independent intersection source for an erase.
    #[serde(flatten)]
    pub erase_scopes: sumi_core::linework::PenEraseScopes,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPaperArgs {
    pub layer: LayerId,
    /// Paper texture name from list_assets kind "paper"; omit to remove it.
    #[serde(default)]
    pub name: Option<String>,
    /// Percent 0..=100 as the window shows it (default 100) — unlike a brush
    /// texture's strength, which is a fraction 0..=1. preview_paper shows
    /// strengths side by side.
    #[serde(default)]
    pub strength: Option<u16>,
    /// 10..=500 percent (default 100).
    #[serde(default)]
    pub scale: Option<u16>,
    /// 应用到钢笔线: pen lines also take the paper while they are drawn, on
    /// top of the paper the finished layer always shows (default false).
    #[serde(default)]
    pub apply_to_lines: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OutlineArgs {
    /// Raster layer to outline, limited to the selection and layer locks.
    pub layer: LayerId,
    /// Band color, e.g. "#ffffff".
    pub color: Color,
    /// Band width in pixels, 1..=100.
    pub width: f32,
    /// "inside" (default), "center" or "outside" the edge of the opaque area.
    #[serde(default)]
    pub position: Option<sumi_core::outline::Position>,
    /// Treat the canvas edge as an edge too (default false).
    #[serde(default)]
    pub canvas_border: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LuminanceToOpacityArgs {
    /// Raster layer to convert, limited to the selection and layer locks.
    pub layer: LayerId,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GradientArgs {
    /// Raster layer to paint, limited to the selection and layer locks.
    pub layer: LayerId,
    /// Start point in canvas pixels; colors are sampled at pixel centers.
    pub from: [f64; 2],
    /// End point in canvas pixels, distinct from from; constant color beyond ends.
    pub to: [f64; 2],
    /// Start color, as #rrggbb.
    pub start: Color,
    /// End color; omitted/null fades the start color to transparent.
    #[serde(default)]
    pub end: Option<Color>,
    /// Swap the endpoint colors, default false.
    #[serde(default)]
    pub reverse: bool,
    /// Smoothstep interpolation, default false.
    #[serde(default)]
    pub s_curve: bool,
    /// Painting opacity (0..=1), default 1.
    #[serde(default = "one")]
    pub opacity: f32,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetLayerArgs {
    pub layer: LayerId,
    #[serde(default)]
    pub name: Option<String>,
    /// 0..=1, rounded to whole percents as .sai2 files keep them
    /// (0.375 becomes 0.38).
    #[serde(default)]
    pub opacity: Option<f32>,
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub blend: Option<BlendMode>,
    /// Clip to the layer below in the same folder: only visible where that
    /// layer has paint.
    #[serde(default)]
    pub clipping: Option<bool>,
    /// Folders only: pass-through. Nothing clips to a pass-through folder:
    /// clipping layers above it show as ordinary layers.
    #[serde(default)]
    pub pass_through: Option<bool>,
    /// Layer locks, all four given together: {"alpha": keep each
    /// pixel's opacity while painting (锁定透明像素), "paint": refuse
    /// painting, "position": refuse moving/transforming, "all": both}.
    #[serde(default)]
    pub locks: Option<Locks>,
    /// Mark the layer as a selection source (指定为选区样本).
    #[serde(default)]
    pub selection_source: Option<bool>,
    /// Picture of the result in the same reply (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}

/// How `merge_layers` merges.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeMode {
    /// `layer` onto the raster layer right below it; `layer` is removed.
    Down,
    /// Transfer Down: like "down", but `layer` stays, emptied.
    TransferDown,
    /// All visible top-level layers into one new layer (hidden ones stay).
    Visible,
    /// Everything into one layer; hidden layers are deleted.
    Flatten,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MergeArgs {
    pub mode: MergeMode,
    /// Modes "down" and "transfer_down": the upper layer.
    #[serde(default)]
    pub layer: Option<LayerId>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MoveLayerArgs {
    pub layer: LayerId,
    /// The folder to move it into; omit or null for the top level (with
    /// `to`: omit to stay in the folder it is in).
    #[serde(default)]
    pub parent: Option<LayerId>,
    /// New position among the layers of that folder (or the top level),
    /// counted after the move, 0 = bottom. Give exactly one of `index`,
    /// `to`, `above` and `below`.
    #[serde(default)]
    pub index: Option<usize>,
    /// "top" or "bottom" of the folder (`parent`, or the one it is in).
    #[serde(default)]
    pub to: Option<MovePlace>,
    /// Right above this layer, in that layer's folder.
    #[serde(default)]
    pub above: Option<LayerId>,
    /// Right below this layer, in that layer's folder.
    #[serde(default)]
    pub below: Option<LayerId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MovePlace {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridSnap {
    None,
    Lines,
    Knots,
}

/// Add a guide overlay; coordinates are canvas pixels, never exported pixels.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddPerspectiveGridArgs {
    /// Perspective point count: 2 or 3.
    #[schemars(range(min = 2, max = 3))]
    pub points: u32,
    pub name: Option<String>,
    pub above: Option<LayerId>,
    pub parent: Option<LayerId>,
    /// Four convex corners in cyclic order, in canvas pixels.
    pub corners: Option<[[f64; 2]; 4]>,
    /// Green, blue, red division counts, each 1..=100.
    pub divisions: Option<[u32; 3]>,
    pub snap: Option<GridSnap>,
}

/// Edit a guide; omitted fields stay. Movement applies after corner replacement.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPerspectiveGridArgs {
    /// Place the grid on this plane of the active perspective ruler before other edits.
    pub ruler_plane: Option<sumi_core::persgrid::RulerPlane>,
    pub layer: LayerId,
    /// Finite red vanishing point [x,y] in canvas pixels (three-point grid).
    pub red: Option<[f64; 2]>,
    /// Unitless signed fraction from the base center toward finite red, -10..=0.95.
    pub depth_ratio: Option<f64>,
    /// Signed center-to-center distance in local pixels for a parallel red axis.
    pub depth_distance: Option<f64>,
    /// Relative face selection applied last: 0 current, 1 opposite, 2/3 green sides, 4/5 blue sides.
    #[schemars(range(min = 0, max = 5))]
    pub surface: Option<u8>,
    /// Preserve vanishing points during interactive corner and edge edits.
    pub fixed: Option<bool>,
    /// Four convex corners in cyclic order, in canvas pixels.
    pub corners: Option<[[f64; 2]; 4]>,
    /// Green, blue, red division counts, each 1..=100.
    pub divisions: Option<[u32; 3]>,
    pub snap: Option<GridSnap>,
    /// Translate by [dx, dy] canvas pixels.
    pub r#move: Option<[f64; 2]>,
}

/// Partial updates use canvas coordinates. Placement is applied before controls.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PerspectiveRulerOptions {
    /// Rotation in radians.
    pub angle: Option<f64>,
    /// Absolute origin in canvas pixels.
    pub origin: Option<[f64; 2]>,
    /// Five canvas control points, in stored order: green end, blue end,
    /// near corner (where the green and blue edges meet), green upright,
    /// blue upright.
    pub controls: Option<[[f64; 2]; 5]>,
    /// Enabled axes: green=1, blue=2, red=4.
    #[schemars(range(min = 0, max = 7))]
    pub detect: Option<u8>,
    /// Lock green, blue and red vanishing points.
    pub fixed: Option<[bool; 3]>,
}
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddPerspectiveRulerArgs {
    #[schemars(range(min = 1, max = 3))]
    pub points: u32,
    pub name: Option<String>,
    pub above: Option<LayerId>,
    pub parent: Option<LayerId>,
    #[serde(flatten)]
    pub options: PerspectiveRulerOptions,
}
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPerspectiveRulerArgs {
    /// Restore the default geometry for this point count at canvas center before other edits.
    #[serde(default)]
    pub reset: bool,
    pub layer: LayerId,
    #[serde(flatten)]
    pub options: PerspectiveRulerOptions,
    /// Apply a final translation by [dx, dy] in canvas pixels.
    pub r#move: Option<[f64; 2]>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SymmetryRulerOptions {
    /// Canvas coordinates in pixels.
    pub center: Option<[f64; 2]>,
    /// Ruler angle in radians, as .sai2 files store it. Zero is a vertical mirror axis.
    pub angle: Option<f64>,
    /// Rotations around the center. With mirror enabled each has a reflected copy.
    #[schemars(range(min = 1, max = 20))]
    pub divisions: Option<u8>,
    pub mirror: Option<bool>,
    /// Align the center to pixel boundaries when dragging, or to pixel centers.
    pub pixel_boundary: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddSymmetryRulerArgs {
    pub name: Option<String>,
    pub above: Option<LayerId>,
    pub parent: Option<LayerId>,
    #[serde(flatten)]
    pub options: SymmetryRulerOptions,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetSymmetryRulerArgs {
    pub layer: LayerId,
    #[serde(flatten)]
    pub options: SymmetryRulerOptions,
}

/// Add editable text at a canvas origin. Font defaults to Microsoft YaHei, size to 24, color to black.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddTextArgs {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub above: Option<LayerId>,
    #[serde(default)]
    pub parent: Option<LayerId>,
    pub text: String,
    #[serde(default)]
    pub font: Option<String>,
    #[serde(default)]
    pub size: Option<f32>,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub bold: Option<bool>,
    #[serde(default)]
    pub italic: Option<bool>,
    #[serde(default)]
    pub vertical: Option<bool>,
    pub x: f64,
    pub y: f64,
}

/// Edit a text layer; omitted fields stay unchanged.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetTextArgs {
    pub layer: LayerId,
    /// Replace all runs; excludes text/font/size/color/bold/italic. Allows vertical/x/y.
    #[serde(default)]
    pub runs: Option<Vec<sumi_core::text::TextRun>>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font: Option<String>,
    #[serde(default)]
    pub size: Option<f32>,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub bold: Option<bool>,
    #[serde(default)]
    pub italic: Option<bool>,
    #[serde(default)]
    pub vertical: Option<bool>,
    /// "Align outlines to pixel boundaries" (hinted glyphs at the
    /// rounded size, whole-pixel placement). Allowed with runs.
    #[serde(default)]
    pub hinted: Option<bool>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
}
