//! Command labels, selection classification, and results.

use super::Command;
use crate::layer::{LayerId, Target};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

impl Command {
    pub fn label(&self) -> &'static str {
        match self {
            Command::SetEffectColor { .. } => "layer effect color",
            Command::SetCanvasBackground { .. } => "canvas background",
            Command::AddLayer { .. } => "add layer",
            Command::AddFolder { .. } => "add folder",
            Command::DeleteLayer { .. } => "delete layer",
            Command::SetLayer { .. } => "layer properties",
            Command::SetPaper { .. } => "paper texture",
            Command::SetLayerEffect { .. } => "layer effect",
            Command::MoveLayer { .. } => "move layer",
            Command::GroupLayers { .. } => "group layers",
            Command::Ungroup { .. } => "ungroup",
            Command::MergeFolder { .. } => "merge folder",
            Command::Stroke {
                target: Target::Mask,
                ..
            } => "mask stroke",
            Command::Stroke { .. } => "stroke",
            Command::Fill {
                target: Target::Mask,
                ..
            } => "fill mask",
            Command::Fill { .. } => "fill",
            Command::AdjustHueSaturation { .. } => "hue/saturation",
            Command::AdjustBrightnessContrast { .. } => "brightness/contrast",
            Command::GaussianBlur { .. } => "gaussian blur",
            Command::LuminanceToOpacity { .. } => "luminance to opacity",
            Command::Outline { .. } => "outline",
            Command::Gradient { .. } => "gradient",
            Command::Clear {
                target: Target::Mask,
                ..
            } => "clear mask",
            Command::Clear { .. } => "clear layer",
            Command::AddMask { .. } => "add mask",
            Command::DeleteMask { .. } => "delete mask",
            Command::ApplyMask { .. } => "apply mask",
            Command::InvertMask { .. } => "invert mask",
            Command::SetMaskEnabled { .. } => "mask on/off",
            Command::SelectRect { .. } => "select rectangle",
            Command::SelectEllipse { .. } => "select ellipse",
            Command::SelectPolygon { .. } => "select polygon",
            Command::SelectWand { .. } => "magic wand",
            Command::SelectAll => "select all",
            Command::Deselect => "deselect",
            Command::InvertSelection => "invert selection",
            Command::GrowSelection { grow: true, .. } => "grow selection",
            Command::GrowSelection { grow: false, .. } | Command::ShrinkSelection { .. } => {
                "shrink selection"
            }
            Command::FeatherSelection { .. } => "feather selection",
            Command::SelectFromLayerOpacity { .. } => "select by opacity",
            Command::MovePixels { .. } => "move",
            Command::TransformLayer { .. } => "transform",
            Command::WarpLayer { .. } => "free deform",
            Command::GridWarpLayer { .. } => "grid warp",
            Command::FlipLayer { .. } => "flip layer",
            Command::DuplicateLayer { .. } => "duplicate layer",
            Command::InsertLayerData { .. } => "copy layer from another canvas",
            Command::MergeClippingGroup { .. } => "merge clipping group",
            Command::MergeDown {
                keep_upper: false, ..
            } => "merge down",
            Command::MergeDown {
                keep_upper: true, ..
            } => "transfer down",
            Command::MergeVisible => "merge visible",
            Command::PasteImage { .. } => "paste",
            Command::Flatten => "flatten",
            Command::BucketFill { .. } => "bucket fill",
            Command::RotateLayer90 { .. } => "rotate layer",
            Command::FlipCanvas { .. } => "flip canvas",
            Command::RotateCanvas90 { .. } => "rotate canvas",
            Command::SetCanvasPrint { .. } => "canvas print settings",
            Command::TrimCanvas => "trim canvas",
            Command::ResizeCanvas { .. } | Command::ExtendCanvas { .. } => "canvas size",
            Command::ResampleCanvas { .. } => "canvas resolution",
            Command::AddSymmetryRulerLayer { .. } => "add symmetry ruler",
            Command::SetSymmetryRuler { .. } => "edit symmetry ruler",
            Command::MaterializeSymmetry { .. } => "materialize symmetry",
            Command::AddPerspectiveRulerLayer { .. } => "add perspective ruler",
            Command::SetPerspectiveRuler { .. } => "edit perspective ruler",
            Command::AddGridLayer { .. } => "add perspective grid",
            Command::SetGrid { .. } => "edit perspective grid",
            Command::AddTextLayer { .. } => "add text",
            Command::SetText { .. } => "edit text",
            Command::AddPenLayer { .. } => "add pen layer",
            Command::AddShapeLayer { .. } => "add shape layer",
            Command::AddFigurePath { .. } | Command::AddFigure { .. } => "figure",
            Command::PenStroke { .. } | Command::PenPath { .. } => "pen line",
            Command::DeletePenPaths { .. }
            | Command::ErasePenLines { .. }
            | Command::ErasePenLayers { .. } => "delete pen lines",
            Command::SetPenStyle { .. } => "pen line style",
            Command::EditPenPressure { .. } => "edit pen pressure",
            Command::SetPenPath { .. } => "edit pen path",
            Command::EditPenGeometry { .. } => "edit pen geometry",
            Command::MovePenPaths { .. } => "move pen lines",
            Command::RasterizeLayer { .. } => "rasterize layer",
        }
    }

    /// True for commands that only change the selection.
    pub fn is_selection(&self) -> bool {
        matches!(
            self,
            Command::Stroke {
                target: Target::Selection,
                ..
            } | Command::SelectRect { .. }
                | Command::SelectEllipse { .. }
                | Command::SelectPolygon { .. }
                | Command::SelectWand { .. }
                | Command::SelectAll
                | Command::Deselect
                | Command::InvertSelection
                | Command::GrowSelection { .. }
                | Command::ShrinkSelection { .. }
                | Command::FeatherSelection { .. }
                | Command::SelectFromLayerOpacity { .. }
        )
    }
}

/// What a successful command produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    /// A layer or folder was created (`add_layer`, `add_folder`,
    /// `group_layers`).
    LayerAdded {
        layer: LayerId,
    },
    /// A pen line was drawn (`pen_stroke`, `pen_path`).
    PathAdded {
        layer: LayerId,
        path: u32,
    },
    Done,
}
