//! Which tool is in use.
//!
//! The choice used to be four separate `App` fields that every tool switch
//! set by hand, and some switches set only part of them. Now the fields are
//! private here: they change only through the methods below, and the `App`
//! methods that call them (`set_brush_tool`, `set_canvas_tool`,
//! `select_selection_pen`, `select_pen_tool`, `select_custom`,
//! `restore_tool`) do the work that goes with a switch.

use super::CanvasTool;
use sumi_core::ToolKind;

/// The tool in use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveTool {
    /// The brush tool. Kept while another tool is in use, so it comes back
    /// when a brush is picked again.
    brush: ToolKind,
    /// A move, selection or other canvas tool, used instead of the brush.
    canvas: Option<CanvasTool>,
    /// 选区笔 (`Some(false)`) or 选区擦 (`Some(true)`): strokes paint the
    /// selection. Never set together with a canvas tool: there is one
    /// current tool, so picking the move tool leaves the selection pen.
    selection_pen: Option<bool>,
    /// The custom tool (an index into `App::custom_tools`) the choice came
    /// from.
    custom: Option<usize>,
}

/// A tool choice put aside while a held shortcut or the pen's eraser end
/// takes over. The custom tool is kept by its uid, since the list may
/// change in between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedTool {
    pub brush: ToolKind,
    pub custom_uid: Option<u64>,
    pub canvas: Option<CanvasTool>,
    pub selection_pen: Option<bool>,
}

impl ActiveTool {
    pub fn new(brush: ToolKind) -> Self {
        Self {
            brush,
            canvas: None,
            selection_pen: None,
            custom: None,
        }
    }

    pub fn brush(&self) -> ToolKind {
        self.brush
    }

    pub fn canvas(&self) -> Option<CanvasTool> {
        self.canvas
    }

    pub fn selection_pen(&self) -> Option<bool> {
        self.selection_pen
    }

    pub fn custom(&self) -> Option<usize> {
        self.custom
    }

    /// A brush tool, nothing else.
    pub(super) fn pick_brush(&mut self, brush: ToolKind) {
        *self = Self::new(brush);
    }

    /// A canvas tool; the brush stays for when a brush is picked again.
    pub(super) fn pick_canvas(&mut self, canvas: CanvasTool) {
        self.canvas = Some(canvas);
        self.selection_pen = None;
        self.custom = None;
    }

    pub(super) fn pick_selection_pen(&mut self, eraser: bool) {
        self.selection_pen = Some(eraser);
        self.canvas = None;
        self.custom = None;
    }

    /// A path tool of a pen or shape layer (those live in `PenState`).
    pub(super) fn pick_path_tool(&mut self) {
        self.selection_pen = None;
        self.canvas = None;
        self.custom = None;
    }

    /// A raster custom tool: its brush, painting the selection when it is
    /// a selection pen.
    pub(super) fn pick_custom(
        &mut self,
        index: usize,
        brush: ToolKind,
        selection_pen: Option<bool>,
    ) {
        *self = Self {
            brush,
            canvas: None,
            selection_pen,
            custom: Some(index),
        };
    }

    /// Point at another custom tool (or none) without changing the rest.
    pub(super) fn set_custom(&mut self, custom: Option<usize>) {
        self.custom = custom;
    }

    /// Custom tool `index` was removed from the list.
    pub(super) fn custom_removed(&mut self, index: usize) {
        self.custom = match self.custom {
            Some(a) if a == index => None,
            Some(a) if a > index => Some(a - 1),
            other => other,
        };
    }

    /// The brush and custom tool read back from the tool settings file.
    pub(super) fn load(&mut self, brush: ToolKind, custom: Option<usize>) {
        self.brush = brush;
        self.custom = custom;
    }

    pub(super) fn save(&self, custom_uid: Option<u64>) -> SavedTool {
        SavedTool {
            brush: self.brush,
            custom_uid,
            canvas: self.canvas,
            selection_pen: self.selection_pen,
        }
    }

    /// Put a saved choice back; `custom` is where its custom tool is now.
    pub(super) fn restore(&mut self, saved: SavedTool, custom: Option<usize>) {
        *self = Self {
            brush: saved.brush,
            canvas: saved.canvas,
            selection_pen: saved.selection_pen,
            custom,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_a_brush_clears_the_other_tools() {
        let mut t = ActiveTool::new(ToolKind::Pencil);
        t.pick_custom(3, ToolKind::Brush, Some(true));
        t.pick_canvas(CanvasTool::Bucket);
        t.pick_brush(ToolKind::Eraser);
        assert_eq!(t, ActiveTool::new(ToolKind::Eraser));
    }

    #[test]
    fn a_canvas_tool_keeps_the_brush_and_leaves_the_selection_pen() {
        let mut t = ActiveTool::new(ToolKind::Marker);
        t.pick_selection_pen(false);
        t.pick_canvas(CanvasTool::Move);
        assert_eq!(t.brush(), ToolKind::Marker);
        assert_eq!(t.canvas(), Some(CanvasTool::Move));
        assert_eq!(t.selection_pen(), None);
        assert_eq!(t.custom(), None);
    }

    #[test]
    fn the_selection_pen_leaves_canvas_and_custom_tools() {
        let mut t = ActiveTool::new(ToolKind::Pencil);
        t.pick_custom(1, ToolKind::Brush, None);
        t.pick_canvas(CanvasTool::Lasso);
        t.set_custom(Some(1));
        t.pick_selection_pen(true);
        assert_eq!(t.canvas(), None);
        assert_eq!(t.custom(), None);
        assert_eq!(t.selection_pen(), Some(true));
        assert_eq!(t.brush(), ToolKind::Brush);
    }

    #[test]
    fn removing_a_custom_tool_shifts_or_drops_the_index() {
        let mut t = ActiveTool::new(ToolKind::Pencil);
        t.set_custom(Some(4));
        t.custom_removed(2);
        assert_eq!(t.custom(), Some(3));
        t.custom_removed(3);
        assert_eq!(t.custom(), None);
        t.set_custom(Some(1));
        t.custom_removed(5);
        assert_eq!(t.custom(), Some(1));
    }

    #[test]
    fn save_and_restore_round_trip() {
        let mut t = ActiveTool::new(ToolKind::Airbrush);
        t.pick_selection_pen(true);
        let saved = t.save(Some(42));
        assert_eq!(saved.custom_uid, Some(42));
        let mut other = ActiveTool::new(ToolKind::Eraser);
        other.pick_canvas(CanvasTool::Wand);
        other.restore(saved, Some(7));
        assert_eq!(other.brush(), ToolKind::Airbrush);
        assert_eq!(other.canvas(), None);
        assert_eq!(other.selection_pen(), Some(true));
        assert_eq!(other.custom(), Some(7));
    }
}
