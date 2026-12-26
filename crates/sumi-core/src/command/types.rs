//! Serializable command definitions and their argument types.

use super::{FillMode, MaskInit};
use crate::blend::BlendMode;
use crate::brush::{BrushParams, StrokePoint};
use crate::color::Color;
use crate::gridwarp::GridWarp;
use crate::layer::{LayerId, Locks, Target};
use crate::resample::Mode;
use crate::selection::Combine;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// SAI 2 header byte 0x12 selects the length unit and its pixel conversion factor
/// from four choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum LengthUnit {
    Pixels,
    Inch,
    Cm,
    Mm,
}

impl LengthUnit {
    pub const ALL: [Self; 4] = [Self::Pixels, Self::Inch, Self::Cm, Self::Mm];

    pub fn pixels_per_unit(self, dpi: f64) -> f64 {
        match self {
            Self::Pixels => 1.0,
            Self::Inch => dpi,
            Self::Cm => dpi / 2.54,
            Self::Mm => dpi / 25.4,
        }
    }
}

/// Pixel density unit stored in SAI 2 header byte 0x13.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum DensityUnit {
    Ppi,
    Ppcm,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrintSettings {
    /// Pixels per inch, independently of the display units.
    pub dpi: Option<f64>,
    pub unit: Option<LengthUnit>,
    pub dpi_unit: Option<DensityUnit>,
}

/// Optional pixel geometry committed together with print settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanvasSizing {
    Resize {
        width: u32,
        height: u32,
        #[serde(default)]
        anchor: Anchor,
    },
    Resample {
        width: u32,
        height: u32,
        #[serde(default)]
        mode: Mode,
    },
}

impl CanvasSizing {
    /// Keep the original geometry command (and history label) for size-only edits.
    pub fn command(self, print: PrintSettings) -> Command {
        if print != PrintSettings::default() {
            return Command::SetCanvasPrint {
                print,
                size: Some(self),
            };
        }
        match self {
            Self::Resize {
                width,
                height,
                anchor,
            } => Command::ResizeCanvas {
                width,
                height,
                anchor,
            },
            Self::Resample {
                width,
                height,
                mode,
            } => Command::ResampleCanvas {
                width,
                height,
                mode,
            },
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Resize { width, height, .. } | Self::Resample { width, height, .. } => {
                (width, height)
            }
        }
    }
}

/// Every document change, in a form that can be logged, replayed or sent
/// over MCP.
///
/// Coordinates are canvas pixels with the origin at the top-left corner of
/// the canvas, x to the right and y down; pixel (x, y) covers the square
/// `[x, x+1) × [y, y+1)`.
///
/// Layers form a tree: folders hold layers (bottom to top), ids are unique
/// in the whole tree. Painting and pixel-moving commands need a raster
/// layer (a folder id is refused), or with `target: "mask"` a layer (or
/// folder) that has a mask.
///
/// While a selection exists, painting (`stroke`, `fill`, `clear`) changes
/// only selected pixels — partly selected pixels partly — and the
/// pixel-moving commands move only the selected part of the layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Set the canvas background mode and its independent custom RGB color.
    SetCanvasBackground { background: crate::CanvasBackground },
    /// Set the canvas-wide layer effect color (SAI2 header 0x3c).
    SetEffectColor { color: crate::EffectColor },
    /// Add an empty raster layer: directly above `above`, or on top of the
    /// folder `parent`, or on top of the document. (Giving both, `above`
    /// must be inside `parent`.)
    AddLayer {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
    },
    /// Add an empty folder, placed like `add_layer`. A pass-through folder
    /// composites its layers straight onto what is below it (nothing clips
    /// to it: clipping layers above it show as ordinary ones); a normal one
    /// (default) composites them on their own first, then blends the result
    /// with its blend mode and opacity.
    AddFolder {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
        #[serde(default)]
        pass_through: bool,
    },
    /// Delete a layer, or a folder with everything in it. The last raster
    /// layer cannot be deleted.
    DeleteLayer { layer: LayerId },
    /// Change layer properties; omitted fields stay as they are.
    SetLayer {
        layer: LayerId,
        #[serde(default)]
        name: Option<String>,
        /// 0..=1, rounded to whole percents (what `.sai2` stores).
        #[serde(default)]
        opacity: Option<f32>,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        blend: Option<BlendMode>,
        /// Clip to the layer below in the same folder (SAI "Clipping
        /// Group").
        #[serde(default)]
        clipping: Option<bool>,
        /// Folders only: pass-through.
        #[serde(default)]
        pass_through: Option<bool>,
        /// SAI's layer locks: `alpha` keeps every pixel's opacity while
        /// painting, `paint` refuses painting, `position` refuses moving
        /// and transforming, `all` both.
        #[serde(default)]
        locks: Option<Locks>,
        /// Mark the layer as a selection source (SAI's 指定为选区样本).
        #[serde(default)]
        selection_source: Option<bool>,
    },
    /// Copy a layer (or a folder with everything in it) right above it.
    /// Returns the copy's id.
    DuplicateLayer { layer: LayerId },
    /// Merge a layer onto the layer right below it in the same folder (a
    /// raster layer). The result keeps the lower layer's id and properties,
    /// and the upper layer is removed. It looks as the two did when the
    /// lower layer is at full opacity, in Normal mode and without a mask;
    /// otherwise those properties now apply to the merged paint as well. With
    /// `keep_upper` (SAI's Transfer Down) the upper layer stays, emptied.
    MergeDown {
        layer: LayerId,
        #[serde(default)]
        keep_upper: bool,
    },
    /// Merge the consecutive clipping layers above a raster base into it.
    /// Keep the base's properties and remove the clipping layers in one undo
    /// step. This is SAI's default Merge Layers action on a clipping base.
    MergeClippingGroup { layer: LayerId },
    /// Put an image on a new raster layer right above `above` (default:
    /// on top of the document), its top-left corner at canvas pixel (`x`,
    /// `y`); what falls outside the canvas is cut off. `rgba` is straight
    /// (not premultiplied) 8-bit RGBA, row by row, `width × height × 4`
    /// bytes. Returns the new layer's id.
    PasteImage {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// A copy of a layer (or folder) from another document, as
    /// `Document::layer_data` gives it, right above `above` (default: on
    /// top). The view selector does this when a layer is dropped on
    /// another view's tab in SAI 2. Returns the new layer's
    /// id. Not offered to AI clients because the data is an internal encoding.
    #[schemars(skip)]
    InsertLayerData {
        #[serde(default)]
        above: Option<LayerId>,
        data: Vec<u8>,
    },
    /// Merge all visible layers (and folders) at the top level into one
    /// new raster layer where the lowest of them was; hidden ones stay.
    /// Returns the new layer's id.
    MergeVisible,
    /// Flatten the picture into one raster layer; hidden layers are
    /// deleted. Returns the new layer's id.
    Flatten,
    /// Move a layer (or folder) into the folder `parent` (`null` = the top
    /// level) at position `index` among its new siblings, counted after the
    /// move (0 = bottom). A folder cannot be moved into itself.
    MoveLayer {
        layer: LayerId,
        #[serde(default)]
        parent: Option<LayerId>,
        index: usize,
    },
    /// Put sibling layers into a new folder (where the topmost of them was;
    /// their order is kept). Returns the folder's id.
    GroupLayers {
        layers: Vec<LayerId>,
        #[serde(default)]
        name: Option<String>,
    },
    /// Remove a folder but keep its layers, in place and in order. The
    /// folder's own opacity, blend mode, visibility and mask go with it.
    Ungroup { folder: LayerId },
    /// Merge a folder into one raster layer with the folder's id, name,
    /// opacity, visibility, clipping and mask: its visible layers as they
    /// show inside the folder (a pass-through folder becomes a Normal
    /// layer).
    MergeFolder { folder: LayerId },
    /// Draw one stroke on a layer's pixels or, with `target: "mask"`, on
    /// its mask (dark colors hide, light colors reveal, the eraser
    /// reveals). Limited to the selection, if any. With target "selection",
    /// ordinary tools add coverage and eraser removes it; layer and locks
    /// are ignored, mixing/effect tools act as plain paint.
    Stroke {
        layer: LayerId,
        #[serde(default)]
        brush: BrushParams,
        points: Vec<StrokePoint>,
        #[serde(default)]
        target: Target,
        /// Repeat every dab at the images of a symmetry ruler (SAI's 対称定規):
        /// a mirror line or rotational copies around a point.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symmetry: Option<crate::symmetry::Symmetry>,
    },
    /// Fill the canvas area of a layer with a color — only the selected
    /// part when there is a selection. On the mask (`target: "mask"`) the
    /// color's darkness is how much is hidden (black hides, white reveals).
    Fill {
        layer: LayerId,
        color: Color,
        #[serde(default = "one")]
        opacity: f32,
        #[serde(default)]
        target: Target,
    },
    /// Adjust straight sRGB through HSL, preserving alpha. Saturation scales
    /// by 1 + saturation/100; lightness moves toward black or white.
    AdjustHueSaturation {
        layer: LayerId,
        /// Hue rotation in degrees (-180..=180), or absolute hue in colorize mode.
        #[serde(default)]
        hue: f32,
        /// -100..=100. Colorize uses fixed saturation (saturation + 100)/200.
        #[serde(default)]
        saturation: f32,
        /// -100..=100; -100 is black, +100 is white.
        #[serde(default)]
        lightness: f32,
        #[serde(default)]
        colorize: bool,
    },
    /// Shift HSL lightness, scale RGB contrast around 0.5, then scale HSL
    /// saturation, preserving alpha. Contrast factor is 1 + contrast/100.
    AdjustBrightnessContrast {
        layer: LayerId,
        /// -100..=100, default 0.
        #[serde(default)]
        brightness: f32,
        /// -100..=100, default 0.
        #[serde(default)]
        contrast: f32,
        /// Color intensity, -100..=100, default 0.
        #[serde(default)]
        saturation: f32,
    },
    /// Blur premultiplied RGBA with a Gaussian of standard deviation
    /// `radius` (exact up to 3, three box blurs above), sampling across tile
    /// boundaries and repeating the canvas edge outwards.
    GaussianBlur {
        layer: LayerId,
        /// 0.1..=40 pixels, default 1.
        #[serde(default = "one")]
        radius: f32,
        /// While a selection exists, only selected pixels are averaged (by
        /// how much they are selected), so blurring a selected background
        /// does not pull in the colors around it. True also takes samples
        /// from outside the selection, as SAI 2 does (it blurs the whole
        /// layer's pixels), which blends the selected area with its
        /// surroundings. Either way only selected pixels change.
        #[serde(default)]
        sample_outside: bool,
    },
    /// Set or remove a layer’s 纸张质感 (paper texture). Dark areas of the
    /// `papertex` image thicken paint and light areas thin it. Strength ranges
    /// from 0 to 100% and scale from 10 to 500%. The document’s 特殊效果的显色
    /// controls the appearance.
    SetPaper {
        layer: LayerId,
        #[serde(default)]
        paper: Option<crate::layer::PaperTexture>,
    },
    /// Set a raster layer's 特殊效果 (layer effect): SAI has at most one —
    /// water fringe (`fringe`: paint thickens along the edge of the painted
    /// area, width 1..=15, strength 0..=100) or binary color (`binary`:
    /// every channel full or empty by a threshold 0..=100). Giving one
    /// removes the other; giving neither removes the effect.
    SetLayerEffect {
        layer: LayerId,
        #[serde(default)]
        fringe: Option<crate::layer::Fringe>,
        #[serde(default)]
        binary: Option<crate::layer::BinaryColor>,
    },
    /// SAI 2's Layer > Convert Luminance to Opacity turns every pixel black and
    /// subtracts its luminance from its opacity (0.299 R + 0.587 G + 0.114 B on
    /// premultiplied values). White turns transparent and dark line art stays.
    LuminanceToOpacity { layer: LayerId },
    /// SAI's Layer > Stroke (描边): a band of `color`, `width` pixels wide,
    /// along the edge of the layer's opaque area (alpha at least one half):
    /// inside it, centered on it or outside it. With `canvas_border` the
    /// canvas edge counts as an edge too. An outside band goes under the
    /// layer's paint (its anti-aliased edge stays as it was), the others
    /// over it.
    Outline {
        layer: LayerId,
        color: Color,
        /// 1..=100 pixels.
        width: f32,
        /// "inside" (default, as in SAI's dialog), "center" or "outside".
        #[serde(default = "outline_inside")]
        position: crate::outline::Position,
        #[serde(default)]
        canvas_border: bool,
    },
    /// Paint a linear or circular sRGB gradient with normal blending. Sample at pixel
    /// centers; clamp beyond the endpoints. Coincident endpoints are refused.
    Gradient {
        /// Use distance from `from`, with `to` defining the radius.
        #[serde(default)]
        circular: bool,
        layer: LayerId,
        from: [f64; 2],
        to: [f64; 2],
        start: Color,
        /// Omitted/null fades the start color to transparent.
        #[serde(default)]
        end: Option<Color>,
        #[serde(default)]
        reverse: bool,
        #[serde(default)]
        s_curve: bool,
        #[serde(default = "one")]
        opacity: f32,
    },
    /// SAI's bucket: find an area using mode (connected by default), on
    /// `layer`, limited to the selection if there is one.
    BucketFill {
        layer: LayerId,
        x: f64,
        y: f64,
        color: Color,
        /// What colors are compared (default: the layer itself).
        #[serde(default)]
        source: Option<SampleSource>,
        #[serde(default)]
        tolerance: u8,
        /// connected (default), enclosed (alpha threshold), or all_similar.
        #[serde(default)]
        mode: FillMode,
        /// Close gaps in outlines up to 2×`gap` px (0..=20).
        #[serde(default)]
        gap: u32,
        /// Grow the area by this many px under the line (0..=10).
        #[serde(default)]
        expand: u32,
        #[serde(default)]
        omissions: bool,
        #[serde(default)]
        antialias: bool,
        #[serde(default)]
        ignore_filled: bool,
        #[serde(default = "one")]
        opacity: f32,
    },
    /// Make a layer fully transparent — only the selected part when there
    /// is a selection (SAI's Delete). On the mask: reveal everything (or
    /// the selected part).
    Clear {
        layer: LayerId,
        #[serde(default)]
        target: Target,
    },

    // ---- layer masks ----
    /// Give a layer (or folder) a mask: `init` "reveal_all" (default, an
    /// empty mask), "hide_all", or "from_selection" (the selected part
    /// stays visible, the rest is hidden).
    AddMask {
        layer: LayerId,
        #[serde(default)]
        init: MaskInit,
    },
    /// Remove a layer's mask (the whole layer shows again).
    DeleteMask { layer: LayerId },
    /// Bake the mask into the layer's pixels (what it hides is erased) and
    /// remove it. Raster layers only.
    ApplyMask { layer: LayerId },
    /// Hidden becomes visible and the other way round (within the canvas).
    InvertMask { layer: LayerId },
    /// Switch the mask on or off without removing it.
    SetMaskEnabled { layer: LayerId, enabled: bool },

    // ---- selection ----
    /// Select a rectangle from (`x0`, `y0`) to (`x1`, `y1`) (corners in any
    /// order; fractional edges give partly selected pixels).
    SelectRect {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        #[serde(default)]
        combine: Combine,
    },
    /// Select an inscribed ellipse without polygon facets; corners may be in any order.
    SelectEllipse {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        #[serde(default)]
        combine: Combine,
        /// Area coverage keeps the curved edge smooth; false thresholds at half coverage.
        #[serde(default = "yes")]
        antialias: bool,
    },
    /// Select a polygon (SAI's lasso): `points` are its corners, closed
    /// automatically; overlapping parts count by non-zero winding.
    SelectPolygon {
        points: Vec<[f64; 2]>,
        #[serde(default)]
        combine: Combine,
        /// Soft (antialiased) edge; without it a pixel is selected when more
        /// than half of it is inside.
        #[serde(default = "yes")]
        antialias: bool,
    },
    /// Magic wand: select pixels using mode (connected by default).
    /// Enclosed uses tolerance as the alpha threshold, falling back to
    /// connected for an opaque seed. AllSimilar ignores gap.
    SelectWand {
        x: f64,
        y: f64,
        /// What colors are compared: one layer's pixels, or all visible
        /// layers merged, or visible marked layers (without the paper).
        source: SampleSource,
        /// 0..=255, the largest allowed difference of the straight 8-bit
        /// RGBA channels (0 = exactly the same color).
        #[serde(default)]
        tolerance: u8,
        /// connected (default), enclosed (alpha threshold), or all_similar.
        #[serde(default)]
        mode: FillMode,
        /// Close gaps in outlines up to 2×`gap` px (0..=20).
        #[serde(default)]
        gap: u32,
        /// Grow the result by this many px under the line (0..=10).
        #[serde(default)]
        expand: u32,
        /// SAI 2's "Reduce Small Omissions": also take semi-transparent
        /// specks next to the area (at tapering line ends).
        #[serde(default)]
        omissions: bool,
        #[serde(default)]
        antialias: bool,
        #[serde(default)]
        ignore_selected: bool,
        #[serde(default)]
        combine: Combine,
    },
    /// Select the whole canvas.
    SelectAll,
    /// Remove the selection (painting is allowed everywhere again).
    Deselect,
    /// Select what is not selected (within the canvas).
    InvertSelection,
    /// Grow (`grow: true`) or shrink the selection by `pixels` (1..=100),
    /// like SAI's Dilate/Erode Selection (corners cut at 45°).
    GrowSelection {
        pixels: u32,
        #[serde(default = "yes")]
        grow: bool,
    },
    /// Erode within the canvas. When checked, empty samples beyond the
    /// canvas erode the selection too. Old GrowSelection records keep that behavior.
    ShrinkSelection { pixels: u32, canvas_border: bool },
    /// Soften the selection's edge: a Gaussian blur of how much each pixel
    /// is selected (`radius` 0.1..=100, the standard deviation in pixels).
    /// The canvas edge counts as a continuation of the selection, so a
    /// selection that touches it stays full there. Not in SAI 2, whose
    /// only soft selections come from the selection pen.
    FeatherSelection { radius: f32 },
    /// Select by a layer's opacity: each pixel is selected as much as it is
    /// opaque (SAI: Ctrl+click on the layer).
    SelectFromLayerOpacity {
        layer: LayerId,
        #[serde(default)]
        combine: Combine,
    },

    // ---- moving pixels on one layer (the selected part, or all of it;
    // the layer's mask moves with its pixels) ----
    /// Move by whole pixels.
    MovePixels { layer: LayerId, dx: i32, dy: i32 },
    /// Affine transform. Either give `matrix` (source → result:
    /// `x' = m0·x + m1·y + m2`, `y' = m3·x + m4·y + m5`), or any of the
    /// simple fields: scale, then rotate (positive degrees = clockwise on
    /// screen) around `center`, then translate. `center` defaults to the
    /// middle of the selection's bounds, or of the layer's painted area.
    TransformLayer {
        layer: LayerId,
        #[serde(default)]
        matrix: Option<[f64; 6]>,
        #[serde(default)]
        scale_x: Option<f64>,
        #[serde(default)]
        scale_y: Option<f64>,
        #[serde(default)]
        rotate_degrees: Option<f64>,
        #[serde(default)]
        translate_x: Option<f64>,
        #[serde(default)]
        translate_y: Option<f64>,
        #[serde(default)]
        center: Option<[f64; 2]>,
        /// Vector anchor selection. Empty transforms the whole vector layer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        nodes: Vec<crate::linework::geometry::NodeRef>,
        /// Preserve the original ink width throughout a vector transform.
        #[serde(default)]
        keep_line_width: bool,
        #[serde(default)]
        mode: Mode,
    },
    /// Free deform / perspective (SAI 2017's "Free Deform"): the rectangle
    /// `source_rect` [x0, y0, x1, y1] (default: the selection's bounds, or
    /// the layer's painted area) is mapped onto the quadrilateral `corners`
    /// — where its top-left, top-right, bottom-right and bottom-left
    /// corners go. `perspective` 0 = bilinear (SAI's default), 1 = true
    /// perspective, in between a mix.
    WarpLayer {
        layer: LayerId,
        corners: [[f64; 2]; 4],
        #[serde(default)]
        perspective: f64,
        #[serde(default)]
        source_rect: Option<[f64; 4]>,
        #[serde(default)]
        mode: Mode,
    },
    /// Grid warp (SAI 2's Lattice / Mesh transform).
    GridWarpLayer {
        layer: LayerId,
        grid: GridWarp,
        #[serde(default)]
        mode: Mode,
    },
    /// Mirror the layer (or the selected part, within the selection's
    /// bounds) horizontally or vertically.
    FlipLayer { layer: LayerId, horizontal: bool },
    /// Rotate the layer by 90° around the middle of its painted area (or
    /// the selected part around the middle of the selection's bounds), as
    /// SAI's "Rotate Layer 90deg.".
    #[serde(rename = "rotate_layer_90")]
    RotateLayer90 { layer: LayerId, clockwise: bool },

    // ---- the whole canvas (all layers and masks; the selection is
    // removed) ----
    /// Mirror the whole canvas.
    FlipCanvas { horizontal: bool },
    /// Rotate the whole canvas by 90°; width and height swap.
    #[serde(rename = "rotate_canvas_90")]
    RotateCanvas90 { clockwise: bool },
    /// Crop to the bounding rectangle of the current selection.
    TrimCanvas,
    /// Update print metadata, optionally changing the pixel geometry in the same undo step.
    SetCanvasPrint {
        print: PrintSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<CanvasSizing>,
    },
    /// Change the canvas size without scaling the picture; `anchor` says
    /// which part of the picture stays in place (default: center). What
    /// falls outside the new canvas is cut off.
    ResizeCanvas {
        width: u32,
        height: u32,
        #[serde(default)]
        anchor: Anchor,
    },
    /// Extend (positive) or crop (negative) each edge in whole canvas pixels.
    ExtendCanvas {
        #[serde(default)]
        left: i32,
        #[serde(default)]
        top: i32,
        #[serde(default)]
        right: i32,
        #[serde(default)]
        bottom: i32,
    },
    /// Scale the whole picture to a new canvas size (SAI's Change Canvas
    /// Resolution).
    ResampleCanvas {
        width: u32,
        height: u32,
        #[serde(default)]
        mode: Mode,
    },

    // ---- 形状图层 (shape layers): filled figures ----
    /// Add an empty shape layer (SAI's 形状图层), placed like `add_layer`.
    AddShapeLayer {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
    },
    /// Add a closed filled path to a shape layer in one undo step.
    AddFigurePath {
        layer: LayerId,
        nodes: Vec<crate::linework::PenNode>,
        color: Color,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symmetry: Option<crate::symmetry::Symmetry>,
    },
    /// Add a filled figure (SAI's 形状 tool) in the box `rect` = [x0, y0,
    /// x1, y1] to a shape layer: "rectangle", "ellipse" or "triangle"
    /// (apex at the top). Result: `path_added`. Delete, move and recolor it
    /// with the pen path commands.
    AddFigure {
        layer: LayerId,
        #[serde(default)]
        kind: crate::linework::FigureKind,
        rect: [f64; 4],
        #[serde(default = "black")]
        color: Color,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symmetry: Option<crate::symmetry::Symmetry>,
    },

    /// Add a perspective guide layer. It has no pixels and is not exported.
    AddGridLayer {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
        points: u32,
        /// Boxed to keep `Command` small (every journal entry holds one).
        #[serde(default)]
        grid: Option<Box<crate::persgrid::PerspectiveGrid>>,
    },
    /// Replace the entire guide after validating its finite, convex footprint.
    SetGrid {
        layer: LayerId,
        grid: crate::persgrid::PerspectiveGrid,
    },
    /// Add an editable, non-raster perspective ruler.
    AddPerspectiveRulerLayer {
        name: Option<String>,
        above: Option<LayerId>,
        parent: Option<LayerId>,
        points: u32,
        ruler: Option<Box<crate::persruler::PerspectiveRuler>>,
    },
    SetPerspectiveRuler {
        layer: LayerId,
        ruler: crate::persruler::PerspectiveRuler,
    },
    /// Create and activate a symmetry ruler, deactivating the previous one.
    AddSymmetryRulerLayer {
        name: Option<String>,
        above: Option<LayerId>,
        parent: Option<LayerId>,
        ruler: Option<Box<crate::symmruler::SymmetryRuler>>,
    },
    SetSymmetryRuler {
        layer: LayerId,
        ruler: crate::symmruler::SymmetryRuler,
    },
    /// Turn symmetric figures containing the selected paths into editable copies.
    MaterializeSymmetry { layer: LayerId, paths: Vec<u32> },
    // ---- 文字 (editable text layers) ----
    /// Add editable text at x/y, placed like add_layer. Defaults: Microsoft
    /// YaHei, 24 pixels, black. Brushes require rasterizing first.
    AddTextLayer {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
        x: f64,
        y: f64,
        text: String,
        #[serde(default = "text_font")]
        font: String,
        #[serde(default = "text_size")]
        size: f32,
        #[serde(default = "black")]
        color: Color,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        italic: bool,
        #[serde(default)]
        vertical: bool,
    },
    /// Replace runs, or edit text/attributes as a single run; omitted fields stay.
    /// Runs exclude text/font/size/color/bold/italic, but allow vertical/x/y.
    /// Placement-only edits preserve the original runs. One undo step.
    SetText {
        layer: LayerId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runs: Option<Vec<crate::text::TextRun>>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        font: Option<String>,
        #[serde(default)]
        size: Option<f32>,
        #[serde(default)]
        color: Option<Color>,
        #[serde(default)]
        bold: Option<bool>,
        #[serde(default)]
        italic: Option<bool>,
        #[serde(default)]
        vertical: Option<bool>,
        /// SAI's layer-wide "align outlines to pixel boundaries": hinted
        /// glyph outlines at the rounded size, whole-pixel placement.
        /// Never flattens runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hinted: Option<bool>,
        #[serde(default)]
        x: Option<f64>,
        #[serde(default)]
        y: Option<f64>,
    },
    // ---- 钢笔图层 (pen / linework layers): vector lines, editable later ----
    /// Add an empty pen layer (SAI's 新建钢笔图层), placed like `add_layer`.
    /// Brushes, fills and filters refuse it; draw on it with `pen_stroke`
    /// and `pen_path`.
    AddPenLayer {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        above: Option<LayerId>,
        #[serde(default)]
        parent: Option<LayerId>,
    },
    /// Draw a pen line from a pen stroke: the points (with pressure) are
    /// turned into a smooth curve with few nodes, sharp corners kept, as
    /// SAI does when the pen lifts. A stroke shorter than the tolerance
    /// becomes a dot. Result: `path_added` with the new path's id.
    PenStroke {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symmetry: Option<crate::symmetry::Symmetry>,
        layer: LayerId,
        points: Vec<StrokePoint>,
        #[serde(default)]
        style: crate::linework::PenStyle,
        /// How far (px) the curve may stray from the points (SAI's 矢量化
        /// tolerance), 0.1..=100, default 1.
        #[serde(default = "one")]
        tolerance: f32,
        /// Keep pressure changes between nodes as pressure points (default
        /// true).
        #[serde(default = "yes")]
        pressure_points: bool,
        /// "normal" (default) or "ver1" (SAI 1's curve, the Ver.1 pen tools).
        #[serde(default)]
        curve: crate::linework::PenCurve,
        /// 消除线尾: cut the little hooks at the ends of the stroke
        /// (default true).
        #[serde(default = "yes")]
        trim_hooks: bool,
    },
    /// Draw a pen line through given nodes: a smooth curve through them
    /// (SAI's 曲线), with `sharp` nodes as corners (all sharp = SAI's 折线,
    /// a polyline). Result: `path_added`.
    PenPath {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symmetry: Option<crate::symmetry::Symmetry>,
        layer: LayerId,
        nodes: Vec<crate::linework::PenNode>,
        #[serde(default)]
        closed: bool,
        #[serde(default)]
        style: crate::linework::PenStyle,
        #[serde(default)]
        curve: crate::linework::PenCurve,
    },
    /// Delete pen paths.
    DeletePenPaths { layer: LayerId, paths: Vec<u32> },
    /// SAI's 修正液: the eraser moved along `points` with `radius` (px)
    /// removes from the lines it touches what `extent` says: "touched"
    /// (default: only the part under the eraser, a line can fall apart in
    /// pieces), "intersection" (to the nearest crossings with other lines)
    /// or "whole" (the whole line).
    ErasePenLines {
        layer: LayerId,
        points: Vec<[f64; 2]>,
        radius: f64,
        #[serde(default)]
        extent: crate::linework::EraseExtent,
    },
    /// Erase a set of pen layers with a shared snapshot of the crossing lines.
    ErasePenLayers {
        layer: LayerId,
        points: Vec<[f64; 2]>,
        radius: f64,
        #[serde(default)]
        extent: crate::linework::EraseExtent,
        #[serde(flatten)]
        scopes: crate::linework::PenEraseScopes,
    },
    /// Recolor (改颜色) and/or change the width, density, hardness or
    /// binary look (修改线) of pen lines; omitted fields stay.
    SetPenStyle {
        layer: LayerId,
        paths: Vec<u32>,
        #[serde(default)]
        color: Option<Color>,
        #[serde(default)]
        size: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hardness: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        binary: Option<bool>,
    },
    /// Edit the width or density pressure of a node or a point on its outgoing segment.
    EditPenPressure {
        layer: LayerId,
        changes: Vec<crate::linework::PressureChange>,
    },
    /// Replace the nodes of a pen path (编辑路径, 笔压): node positions,
    /// pressure, sharp corners, pressure points; optionally open/close it.
    SetPenPath {
        layer: LayerId,
        path: u32,
        nodes: Vec<crate::linework::PenNode>,
        #[serde(default)]
        closed: Option<bool>,
    },
    /// Move pen paths by (dx, dy) pixels.
    MovePenPaths {
        layer: LayerId,
        paths: Vec<u32>,
        dx: f64,
        dy: f64,
    },
    /// Turn a text, pen or shape layer into an ordinary raster layer showing the
    /// same pixels (SAI's 栅格化图层).
    RasterizeLayer { layer: LayerId },
    /// Edit raw path geometry while preserving independent pressure channels and file records.
    EditPenGeometry {
        layer: LayerId,
        edit: crate::linework::geometry::GeometryEdit,
    },
}

fn text_font() -> String {
    "Microsoft YaHei".into()
}
fn text_size() -> f32 {
    24.0
}

fn outline_inside() -> crate::outline::Position {
    crate::outline::Position::Inside
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

/// Which pixels the magic wand compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleSource {
    /// One layer's pixels: `{"layer": 2}`.
    Layer(LayerId),
    /// All visible layers merged, without the paper: `"flattened"`.
    Flattened,
    /// Visible marked raster layers merged without paper. No marked layers
    /// yields a fully transparent sample. Folder flags do not mark children.
    Marked,
}

/// Which part of the picture stays in place when the canvas is resized.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// 0, 1 or 2 per axis (left/center/right, top/center/bottom), as
    /// [`crate::canvas_ops::anchor_offset`] takes it.
    pub fn grid(self) -> (u8, u8) {
        match self {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            Anchor::Center => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        }
    }
}

fn black() -> Color {
    Color::BLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse_from_json() {
        let cmd: Command = serde_json::from_str(
            r##"{"op":"stroke","layer":1,"brush":{"size":4,"color":"#ff0000"},"points":[{"x":1,"y":2},{"x":3,"y":4,"pressure":0.5}]}"##,
        )
        .unwrap();
        let Command::Stroke { brush, points, .. } = cmd else {
            panic!()
        };
        assert_eq!(brush.color, Color([255, 0, 0]));
        assert_eq!(points[0].pressure, 1.0);
    }
}
