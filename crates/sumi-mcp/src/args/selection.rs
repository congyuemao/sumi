//! Arguments for selections, transforms, canvas views, and files.

use schemars::JsonSchema;

use super::{BrushMap, CommandInput, Look, OnError, UndoMode};
use serde::Deserialize;
use sumi_core::command::{CanvasSizing, DensityUnit, LengthUnit, PrintSettings};
use sumi_core::gridwarp::GridKind;
use sumi_core::resample::Mode;
use sumi_core::selection::{Combine, FillMode};
use sumi_core::{Anchor, LayerId, SampleSource};
use sumi_core::{Command, Document};

/// The shape of a new selection area.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectShape {
    /// Rectangle `rect` = [x0, y0, x1, y1].
    Rect,
    /// Ellipse inscribed in `rect` = [x0, y0, x1, y1].
    Ellipse,
    /// Polygon / lasso through `points`.
    Polygon,
    /// Magic wand at (`x`, `y`).
    Wand,
    /// By the opacity of `layer` (each pixel as much as it is opaque).
    LayerOpacity,
    /// The whole canvas.
    All,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SelectArgs {
    pub shape: SelectShape,
    /// How the new area combines with the current selection: "replace"
    /// (default), "add", "subtract" or "intersect" (window keys: none, Shift, Alt,
    /// Shift+Alt).
    #[serde(default)]
    pub combine: Combine,
    /// shape "rect" or "ellipse": [x0, y0, x1, y1] in canvas pixels (corners in any
    /// order; x1/y1 are the far edges, so [0, 0, 10, 10] is 10x10 px).
    #[serde(default)]
    pub rect: Option<[f64; 4]>,
    /// shape "polygon": at least 3 [x, y] corners; closed automatically.
    #[serde(default)]
    pub points: Option<Vec<[f64; 2]>>,
    /// shape "polygon" or "ellipse": area coverage for a smooth edge (default true). Wand: smooth region edges (default false).
    #[serde(default)]
    pub antialias: Option<bool>,
    /// shape "wand": the pixel to start from.
    #[serde(default)]
    pub x: Option<f64>,
    /// shape "wand": the pixel to start from.
    #[serde(default)]
    pub y: Option<f64>,
    /// shape "wand": compare this layer's pixels (omit to use all visible
    /// layers merged, without the paper); shape "layer_opacity": the layer
    /// (required).
    #[serde(default)]
    pub layer: Option<LayerId>,
    /// shape "wand": 0..=255 color difference allowed (default 0 = the same
    /// color only); in enclosed mode, the maximum allowed alpha.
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
    /// shape "wand": treat gaps in outlines up to 2*gap px as closed
    /// (0..=20, default 0).
    #[serde(default)]
    pub gap: Option<u32>,
    /// shape "wand": grow the area by this many px under the line (0..=10).
    #[serde(default)]
    pub expand: Option<u32>,
    /// shape "wand": also take semi-transparent specks at line tips.
    #[serde(default)]
    pub omissions: Option<bool>,
    /// Wand: exclude existing selection from the region search.
    #[serde(default)]
    pub ignore_selected: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SelectionAction {
    /// Remove the selection.
    Deselect,
    /// Select everything that is not selected.
    Invert,
    /// Grow by `pixels`.
    Grow,
    /// Shrink by `pixels`.
    Shrink,
    /// Soften the edge by `radius`.
    Feather,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ModifySelectionArgs {
    pub action: SelectionAction,
    /// For grow / shrink: 1..=100 px.
    #[serde(default)]
    pub pixels: Option<u32>,
    /// For feather: 0.1..=100 px (the Gaussian's standard deviation; the
    /// soft band is about three times as wide on each side of the edge).
    #[serde(default)]
    pub radius: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetSelectionArgs {
    /// Also return a grayscale PNG of the mask (white = selected).
    #[serde(default)]
    pub image: bool,
    /// Longest side of that image (16..=1024, default 256).
    #[serde(default)]
    pub max_size: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MovePixelsArgs {
    pub layer: LayerId,
    /// Pixels to the right (negative = left).
    pub dx: i32,
    /// Pixels down (negative = up).
    pub dy: i32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TransformArgs {
    pub layer: LayerId,
    /// Optional raw affine matrix [a, b, c, d, e, f] mapping a source point
    /// to its new place: x' = a*x + b*y + c, y' = d*x + e*y + f. Do not
    /// combine with the fields below.
    #[serde(default)]
    pub matrix: Option<[f64; 6]>,
    /// Horizontal scale factor (default 1; negative mirrors).
    #[serde(default)]
    pub scale_x: Option<f64>,
    /// Vertical scale factor (default 1).
    #[serde(default)]
    pub scale_y: Option<f64>,
    /// Rotation in degrees, positive = clockwise on screen (default 0).
    #[serde(default)]
    pub rotate_degrees: Option<f64>,
    /// Move right by this many px after scaling/rotating (default 0).
    #[serde(default)]
    pub translate_x: Option<f64>,
    /// Move down by this many px (default 0).
    #[serde(default)]
    pub translate_y: Option<f64>,
    /// [x, y] that scaling and rotation keep fixed. Default: the middle of
    /// the selection's bounds, or of the layer's painted area.
    #[serde(default)]
    pub center: Option<[f64; 2]>,
    /// Optional vector anchors as {path, node}. An empty list transforms the entire vector layer.
    #[serde(default)]
    pub nodes: Vec<sumi_core::linework::geometry::NodeRef>,
    /// Keep the ink width and its pressure profile while transforming vector paths.
    #[serde(default)]
    pub keep_line_width: bool,
    /// Resampling: nearest, bilinear, bicubic (default), lanczos2, lanczos3.
    #[serde(default)]
    pub mode: Mode,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WarpArgs {
    pub layer: LayerId,
    /// Where the source rectangle's corners go, as [x, y]: top-left,
    /// top-right, bottom-right, bottom-left.
    pub corners: [[f64; 2]; 4],
    /// 0 = free deform (bilinear, default), 1 = true perspective, or
    /// a mix in between.
    #[serde(default)]
    pub perspective: f64,
    /// The source rectangle [x0, y0, x1, y1]; default: the selection's
    /// bounds, or the layer's painted area.
    #[serde(default)]
    pub source_rect: Option<[f64; 4]>,
    /// Resampling: nearest, bilinear, bicubic (default), lanczos2, lanczos3.
    #[serde(default)]
    pub mode: Mode,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GridNodeMove {
    /// Node column, 0..=cols (0 = left edge).
    pub col: usize,
    /// Node row, 0..=rows (0 = top edge).
    pub row: usize,
    /// Shift right in px.
    #[serde(default)]
    pub dx: f64,
    /// Shift down in px.
    #[serde(default)]
    pub dy: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GridWarpArgs {
    pub layer: LayerId,
    /// Grid cells across (1..=32).
    pub cols: usize,
    /// Grid cells down (1..=32).
    pub rows: usize,
    /// "lattice" (default: the nodes pull the image softly) or "mesh" (the
    /// image passes through the nodes).
    #[serde(default)]
    pub kind: GridKind,
    /// Where the image folds over itself: blend instead of overwrite.
    #[serde(default)]
    pub blend: bool,
    /// The rectangle the grid covers [x0, y0, x1, y1]; default: the
    /// selection's bounds, or the layer's painted area.
    #[serde(default)]
    pub source_rect: Option<[f64; 4]>,
    /// Nodes to move; the others stay where they are.
    pub nodes: Vec<GridNodeMove>,
    /// Resampling: nearest, bilinear, bicubic (default), lanczos2, lanczos3.
    #[serde(default)]
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlipRotate {
    FlipHorizontal,
    FlipVertical,
    /// 90 degrees clockwise.
    RotateCw,
    /// 90 degrees counter-clockwise.
    RotateCcw,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FlipRotateLayerArgs {
    pub layer: LayerId,
    pub action: FlipRotate,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CanvasAction {
    FlipHorizontal,
    FlipVertical,
    /// 90 degrees clockwise (width and height swap).
    RotateCw,
    /// 90 degrees counter-clockwise (width and height swap).
    RotateCcw,
    /// Crop all layers to the current selection bounds.
    Trim,
    /// Change print metadata while keeping the existing pixels.
    SetPrint,
    SetEffectColor,
    /// New canvas size, picture not scaled (uses width, height, anchor).
    Resize,
    /// Extend or crop individual canvas edges in signed whole pixels.
    Extend,
    /// Scale the picture to a new size (uses width, height, mode).
    Resample,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ChangeCanvasArgs {
    pub action: CanvasAction,
    pub color: Option<sumi_core::EffectColor>,
    /// resize / resample: new width in unit (default pixels).
    #[serde(default)]
    pub width: Option<f64>,
    /// resize / resample: new height in unit (default pixels).
    #[serde(default)]
    pub height: Option<f64>,
    /// Print resolution in pixels per inch (up to 25400).
    pub dpi: Option<f64>,
    /// Width/height input and document display unit. Omit for pixel input and unchanged display.
    pub unit: Option<LengthUnit>,
    /// Document print resolution display unit. The dpi argument is always pixels per inch.
    pub dpi_unit: Option<DensityUnit>,
    /// resize: which part stays in place: top_left, top, top_right, left,
    /// center (default), right, bottom_left, bottom, bottom_right.
    #[serde(default)]
    pub anchor: Option<Anchor>,
    /// Signed pixel changes on the individual edges (positive extends, negative crops).
    /// Use with extend, or instead of width and height with resize. Omitted edges stay fixed.
    pub left: Option<i32>,
    pub top: Option<i32>,
    pub right: Option<i32>,
    pub bottom: Option<i32>,
    /// resample: nearest, bilinear, bicubic (default), lanczos2, lanczos3.
    #[serde(default)]
    pub mode: Mode,
}

impl ChangeCanvasArgs {
    pub(crate) fn command(self, doc: &Document) -> Result<Command, &'static str> {
        let print = PrintSettings {
            dpi: self.dpi,
            unit: self.unit,
            dpi_unit: self.dpi_unit,
        };
        let has_print = print != PrintSettings::default();
        let edges = [self.left, self.top, self.right, self.bottom];
        if edges.iter().any(Option::is_some) {
            if !matches!(self.action, CanvasAction::Extend | CanvasAction::Resize)
                || self.width.is_some()
                || self.height.is_some()
                || self.anchor.is_some()
                || has_print
            {
                return Err(
                    "edge amounts use signed pixels with extend or resize; omit width, height, anchor and print settings",
                );
            }
            let [left, top, right, bottom] = edges.map(Option::unwrap_or_default);
            return Ok(Command::ExtendCanvas {
                left,
                top,
                right,
                bottom,
            });
        }
        if !matches!(
            self.action,
            CanvasAction::SetPrint | CanvasAction::Resize | CanvasAction::Resample
        ) && has_print
        {
            return Err("print settings need set_print, resize or resample");
        }
        match self.action {
            CanvasAction::FlipHorizontal => Ok(Command::FlipCanvas { horizontal: true }),
            CanvasAction::FlipVertical => Ok(Command::FlipCanvas { horizontal: false }),
            CanvasAction::RotateCw => Ok(Command::RotateCanvas90 { clockwise: true }),
            CanvasAction::RotateCcw => Ok(Command::RotateCanvas90 { clockwise: false }),
            CanvasAction::Extend => Err("extend needs at least one of left, top, right or bottom"),
            CanvasAction::SetEffectColor => Ok(Command::SetEffectColor {
                color: self.color.ok_or("set_effect_color needs color")?,
            }),
            CanvasAction::Trim => Ok(Command::TrimCanvas),
            CanvasAction::SetPrint if has_print => {
                Ok(Command::SetCanvasPrint { print, size: None })
            }
            CanvasAction::SetPrint => Err("set_print needs dpi, unit or dpi_unit"),
            CanvasAction::Resize | CanvasAction::Resample => {
                let (w, h) = self
                    .width
                    .zip(self.height)
                    .ok_or("resize and resample need `width` and `height`")?;
                let unit = self.unit.unwrap_or(LengthUnit::Pixels);
                let dpi = self
                    .dpi
                    .unwrap_or(f64::from(doc.resolution) * 2.54 / 65536.0);
                let pixels = |v: f64, limit_message: &'static str| {
                    let px = (v * unit.pixels_per_unit(dpi)).round();
                    if px > f64::from(sumi_core::document::MAX_SIDE) {
                        return Err(limit_message);
                    }
                    if !(1.0..=f64::from(sumi_core::document::MAX_SIDE)).contains(&px)
                        || (unit == LengthUnit::Pixels && v.fract() != 0.0)
                    {
                        Err("canvas size must be 1..=100000 on each side in whole pixels")
                    } else {
                        Ok(px as u32)
                    }
                };
                let width = pixels(w, "The canvas is wider than the 100000-pixel limit.")?;
                let height = pixels(h, "The canvas is taller than the 100000-pixel limit.")?;
                let size = if self.action == CanvasAction::Resize {
                    CanvasSizing::Resize {
                        width,
                        height,
                        anchor: self.anchor.unwrap_or_default(),
                    }
                } else {
                    CanvasSizing::Resample {
                        width,
                        height,
                        mode: self.mode,
                    }
                };
                Ok(size.command(print))
            }
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ApplyCommandsArgs {
    /// Commands applied in order. Stops at the first failing command.
    pub commands: Vec<CommandInput>,
    /// Named brushes for stroke `brush.base`, searched before saved presets;
    /// sibling fields override, with nested objects replaced as a whole.
    #[serde(default)]
    pub brushes: BrushMap,
    /// "group" (default): the whole call is one undo step — one `undo`
    /// takes all of it back, one `redo` brings it back. "each": every
    /// command is its own undo step.
    #[serde(default)]
    pub undo: UndoMode,
    /// When a command fails: "keep" (default) keeps the commands before it;
    /// "rollback" undoes them again, so the call changes nothing.
    #[serde(default)]
    pub on_error: OnError,
    /// Check the commands without keeping anything: they run, the reply
    /// (and `preview`, if asked) shows what they would do, then the
    /// document is put back exactly as it was, with nothing to undo or
    /// redo.
    #[serde(default)]
    pub dry_run: bool,
    /// Picture of the result in the same reply (see `preview`); one picture
    /// for the whole call.
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetCanvasArgs {
    /// Longest side of the returned image in pixels (16..=2048, default 768).
    #[serde(default)]
    pub max_size: Option<u32>,
    /// Only show this canvas area, [x0, y0, x1, y1] in canvas pixels (x1/y1
    /// exclusive, clamped to the canvas). A small area is enlarged by a
    /// whole-number factor (2x, 3x, up to 8x) using nearest neighbour only
    /// while the result fits max_size; `scale` reports the factor used.
    #[serde(default)]
    pub region: Option<[u32; 4]>,
    /// Overlay grid lines every this many canvas pixels, labeled with their
    /// canvas x (top edge) and y (left edge) so positions can be read off the
    /// image. Widened automatically if lines would be too dense.
    #[serde(default)]
    pub grid: Option<u32>,
    /// Show only these layers (folders with their contents, over the
    /// paper), without changing their visibility in the document.
    #[serde(default)]
    pub layers: Option<Vec<sumi_core::LayerId>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportBitmapArgs {
    /// Absolute path ending in the requested bitmap format's extension.
    pub path: String,
    /// Write 32-bit BGRA (true) or 24-bit BGR (false). Defaults to the canvas transparency.
    pub alpha: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportPngArgs {
    /// Absolute path of the PNG file to write (full resolution).
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportJpegArgs {
    /// Absolute path ending in .jpg or .jpeg.
    pub path: String,
    /// Quality from 1 to 100 (default 90).
    pub quality: Option<u8>,
    /// Chroma sampling: "4:4:4" (default), "4:2:2" (horizontal), "4:4:0" (vertical) or "4:2:0" (both).
    pub subsampling: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FileArgs {
    /// Absolute path of a PaintTool SAI 2 (.sai2), Photoshop, BMP or TGA file.
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveFileArgs {
    /// Absolute output path ending in .sai2, .psd or .psb.
    pub path: String,
    /// .sai2 only: reopen and compare layer metadata, layer pixels and the
    /// composite in native 15-bit and display 8-bit RGBA (default false).
    #[serde(default)]
    pub verify: bool,
}

#[cfg(test)]
mod canvas_tests {
    use super::*;
    use serde_json::{Value, json};
    use sumi_core::Editor;

    #[test]
    fn change_canvas_accepts_physical_sizes_print_settings_and_trim() {
        let mut ed = Editor::new(Document::new(60, 40, None).unwrap());
        let apply = |ed: &mut Editor, args: Value| {
            let args: ChangeCanvasArgs = serde_json::from_value(args).unwrap();
            ed.apply(args.command(ed.document()).unwrap()).unwrap();
        };
        apply(
            &mut ed,
            json!({"action":"resample","width":2.54,"height":1.27,"unit":"cm","dpi":100}),
        );
        assert_eq!((ed.document().width, ed.document().height), (100, 50));
        apply(
            &mut ed,
            json!({"action":"set_print","dpi":254,"unit":"mm","dpi_unit":"ppcm"}),
        );
        assert_eq!(ed.document().file_extra.flags, [3, 1]);
        assert_eq!(
            (ed.document().width, ed.document().resolution),
            (100, 6553600)
        );
        ed.apply(
            serde_json::from_value(json!({"op":"select_rect","x0":2,"y0":3,"x1":12,"y1":9}))
                .unwrap(),
        )
        .unwrap();
        apply(&mut ed, json!({"action":"trim"}));
        assert_eq!((ed.document().width, ed.document().height), (10, 6));
    }
}

#[cfg(test)]
mod canvas_edge_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_signed_edges_and_rejects_ambiguous_resize_arguments() {
        let doc = Document::new(12, 34, None).unwrap();
        let parse = |v| {
            serde_json::from_value::<ChangeCanvasArgs>(v)
                .unwrap()
                .command(&doc)
        };
        for action in ["extend", "resize"] {
            assert_eq!(
                parse(json!({"action":action, "left":3, "bottom":-2})).unwrap(),
                Command::ExtendCanvas {
                    left: 3,
                    top: 0,
                    right: 0,
                    bottom: -2
                }
            );
        }
        for args in [
            json!({"action":"extend"}),
            json!({"action":"resize","left":3,"width":12,"height":34}),
            json!({"action":"resize","left":3,"anchor":"right"}),
            json!({"action":"resample","bottom":3}),
        ] {
            assert!(parse(args).is_err());
        }
    }
}
