//! The menu bar exactly as SAI 2 (2024-08-14, Chinese build) has it: the
//! same menus, items, order, mnemonics and shortcut texts. Items sumi cannot
//! do yet are shown disabled (grey), as decided with the user.
//!
//! sumi features SAI keeps elsewhere (layer masks, grouping, moving layers,
//! deform / grid warp) are reached from the layer and tool panels.

mod actions;
mod entries;

use sumi_core::persgrid::Axis;
use sumi_core::ruler::Kind as RulerKind;

use super::CanvasTool;
use super::asset_manager;
use super::filters::FilterKind;
use crate::ui::config::{HsvMode, SwatchSize};
use crate::ui::theme::UiScale;
use sumi_core::ToolKind;

/// What a 显示操作面板 item switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    Navigator,
    Layers,
    Color,
    Tools,
    QuickBar,
    ViewTabs,
    StatusBar,
    ScrollBars,
    Wheel,
    Rgb,
    Hsv,
    MidBars,
    Swatches,
    Scratchpad,
    BrushPreview,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Disabled items.
    None,
    Mcp,
    New,
    /// SAI View_New: another view of the canvas, docked in the main window.
    NewDockedView,
    /// SAI View_NewFloating: a floating view window.
    NewView,
    OpenReferenceImage,
    SwitchDoc(usize),
    CloseFile,
    CloseDoc,
    CloseAllViews,
    Open,
    FromClipboard,
    Recent(usize),
    ClearRecent,
    Save,
    SaveAs,
    ToggleFileViewer,
    OpenInViewer,
    SaveInViewer,
    ExportSai2,
    ExportPng,
    ExportJpeg,
    ExportBitmap(sumi_format::BitmapFormat),
    /// `true`: PSB (large canvases).
    ExportPsd(bool),
    Recover,
    Exit,
    Undo,
    Redo,
    UndoBatch,
    RedoBatch,
    Cut,
    Copy,
    Paste,
    PasteKeep,
    SelectAll,
    ImageSize,
    CanvasSize,
    TrimCanvas,
    CanvasBackground(u8),
    EditCanvasColor,
    EffectColor(sumi_core::EffectColor),
    FlipCanvas(bool),
    RotateCanvas(bool),
    NewLayer,
    NewFolder,
    NewPenLayer,
    NewGrid(u32),
    NewPerspectiveRuler(u32),
    GridSnap(u8),
    GridShift(Axis, bool),
    Rasterize,
    DuplicateLayer,
    DeleteLayer,
    ClearLayer,
    TransferDown,
    MergeDown,
    MergeVisible,
    Flatten,
    Fill,
    LuminanceToOpacity,
    ToggleRuler,
    AssetFolder,
    AssetManager,
    About,
    CreateAsset(sumi_core::texture::Kind),
    KeysDialog,
    ImportSaiTools,
    RulerKind(RulerKind),
    IgnoreRuler,
    LockPivot,
    ResetRuler,
    AlignPivot(Axis),
    FitGridPlane(sumi_core::persgrid::RulerPlane),
    ResetPerspective,
    NewSymmetryRuler,
    IgnoreSymmetry,
    MaterializeSymmetry,
    FreeTransform,
    FlipLayer(bool),
    RotateLayer(bool),
    Deselect,
    SelectPen(bool),
    ClearPenSelection,
    InvertSelection,
    ShowSelectionEdge,
    GrowDialog(bool),
    FeatherDialog,
    GrowOne(bool),
    ZoomIn,
    ZoomOut,
    RotateView(bool),
    MirrorView,
    Zoom100,
    Fit,
    ResetPosition,
    ResetAngle,
    Show(Show),
    Scale(UiScale),
    SizeCircle,
    DotCursor,
    CursorInfo,
    SizeNumbersOnly,
    SizeListOnTop,
    AllPanels,
    FullScreen,
    NavLayerRight,
    ColorToolRight,
    HsvMode(HsvMode),
    LayerProps,
    Settings,
    Filter(FilterKind),
    Detach(usize),
    SwatchSize(SwatchSize),
    // Key-table actions without a menu item of their own (the ids are in
    // `App::act_for_id`).
    /// View_ZoomIN / View_ZoomOut (`true` = in): 1.25× about the pointer.
    /// The menu's 放大 / 缩小 are other commands (View_NrmZoomIn, steps).
    ZoomAtCursor(bool),
    /// View_Scroll*: move the view by 40 screen pixels times these.
    ScrollView(i8, i8),
    /// View_Prev / View_Next (`true` = next): the neighbouring view tab.
    StepView(bool),
    /// Brush_SetDens010 … 100, in percent.
    BrushDensity(u32),
    /// Brush_PrevPat / Brush_NextPat (`true` = bigger).
    BrushSize(bool),
    ToolGroup(GroupStep),
    Tool(ToolPick),
    SwapColors,
    ToggleTransparent,
    LineMode,
    ToggleVisibility,
    ShowAlone,
    MarkVisibility,
    ToggleMarkedVisibility,
    ShowMarkedAlone,
    /// Layer_MovOrdPrev / Next (`true` = up one).
    RaiseLayer(bool),
    /// Layer_MovOrdToHead / ToTail (`true` = top).
    LayerToEnd(bool),
    /// Layer_SelectPrev / Next (`true` = the layer above).
    StepActive(bool),
    /// Layer_(Cut)Nudge*: 1 px in this direction, 10 with Shift held.
    Nudge(i8, i8),
}

/// ToolGroup_Prev / _Next / _1 …
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStep {
    Prev,
    Next,
    /// 1-based, as in the key-table ids.
    Index(usize),
}

/// What a Tool_* key picks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToolPick {
    Brush(ToolKind),
    Canvas(CanvasTool),
    /// `true`: 选区擦.
    SelectionPen(bool),
    /// A custom tool cell, by uid.
    Custom(u64),
}

/// Zoom steps of 放大 / 缩小 and the quick bar's −/+ (SAI's list).
pub const ZOOM_STEPS: [f32; 18] = [
    0.0078, 0.0156, 0.0312, 0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0,
    20.0, 26.0, 32.0,
];

impl Act {
    /// What still works while an MCP client drives the document: the view
    /// and the panels.
    pub(crate) fn allowed_during_mcp(&self) -> bool {
        matches!(
            self,
            Self::Mcp
                | Self::ZoomIn
                | Self::ZoomOut
                | Self::ZoomAtCursor(_)
                | Self::ScrollView(..)
                | Self::RotateView(_)
                | Self::MirrorView
                | Self::Zoom100
                | Self::Fit
                | Self::ResetPosition
                | Self::ResetAngle
                | Self::Show(_)
                | Self::AllPanels
                | Self::FullScreen
                | Self::CursorInfo
                | Self::ShowSelectionEdge
        )
    }

    /// What may run while a canvas gesture is in progress. A gesture owns
    /// the top of the history until it ends (its steps merge, and Esc
    /// undoes the newest one), so nothing that adds to the history may land
    /// in the middle of it. Undo and redo refuse by themselves.
    pub(crate) fn safe_during_gesture(&self) -> bool {
        self.allowed_during_mcp()
            || matches!(
                self,
                Self::SwapColors
                    | Self::ToggleTransparent
                    | Self::BrushDensity(_)
                    | Self::BrushSize(_)
                    | Self::LineMode
                    | Self::IgnoreRuler
                    | Self::IgnoreSymmetry
                    | Self::Undo
                    | Self::Redo
                    | Self::UndoBatch
                    | Self::RedoBatch
            )
    }

    /// Keys a floating view passes on: mirroring always; drawing tools,
    /// colors and undo when the view can be drawn in. Document and window
    /// commands stay with the main window.
    pub(crate) fn in_reference_view(&self, editable: bool) -> bool {
        matches!(self, Self::MirrorView)
            || (editable
                && matches!(
                    self,
                    Self::Tool(_)
                        | Self::ToolGroup(_)
                        | Self::SwapColors
                        | Self::ToggleTransparent
                        | Self::LineMode
                        | Self::IgnoreRuler
                        | Self::IgnoreSymmetry
                        | Self::Undo
                        | Self::Redo
                ))
    }
}
