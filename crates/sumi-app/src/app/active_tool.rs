//! Which tool is in use.
//!
//! The choice used to be four separate `App` fields that every tool switch
//! set by hand, and some switches set only part of them. Now the fields are
//! private here: they change only through the methods below, and the `App`
//! methods that call them (`set_brush_tool`, `set_canvas_tool`,
//! `select_selection_pen`, `select_pen_tool`, `select_custom`,
//! `restore_tool`) do the work that goes with a switch.

use super::CanvasTool;
use super::pen::PenKind;
use super::tools_store::ToolCategory;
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

/// Everything that has to come back when the pen is turned to its tip again.
/// A pen layer's tool lives beside [`ActiveTool`], so it is kept with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TailChoice {
    pub tool: SavedTool,
    pub pen: PenKind,
}

/// The tool put aside while the pen's eraser end is used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TailTool {
    aside: Option<TailChoice>,
}

/// What a press with one end of the pen asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum TailStep {
    /// The eraser end came down: put the tool aside and take the eraser.
    Erase,
    /// The tip is back: take this tool again.
    Restore(TailChoice),
    Keep,
}

impl TailTool {
    pub(super) fn press(&mut self, tail: bool) -> TailStep {
        match (tail, self.aside) {
            (true, None) => TailStep::Erase,
            (false, Some(choice)) => {
                self.aside = None;
                TailStep::Restore(choice)
            }
            _ => TailStep::Keep,
        }
    }

    pub(super) fn hold(&mut self, choice: TailChoice) {
        self.aside = Some(choice);
    }

    /// The user picked a tool: that is the one the tip uses from now on.
    /// Without this the next stroke of the tip would undo the choice.
    pub(super) fn forget(&mut self) {
        self.aside = None;
    }

    pub(super) fn take(&mut self) -> Option<TailChoice> {
        self.aside.take()
    }
}

/// Raster, pen and shape layers have their own custom tools. Going to a layer
/// of another type takes the custom tool out of the hand. It is remembered
/// here by its uid and comes back with the next layer of its own type.
#[derive(Clone, Copy, Debug)]
pub struct LayerTools {
    /// The layer type the tool in hand was last matched to.
    layer: ToolCategory,
    aside: [Option<u64>; 3],
}

impl Default for LayerTools {
    fn default() -> Self {
        Self {
            layer: ToolCategory::Raster,
            aside: [None; 3],
        }
    }
}

impl LayerTools {
    pub(super) fn layer(&self) -> ToolCategory {
        self.layer
    }

    /// Custom tool `uid` of `category` cannot be used on the new layer.
    pub(super) fn put_aside(&mut self, category: ToolCategory, uid: u64) {
        self.aside[category as usize] = Some(uid);
    }

    /// The user picked a tool for this layer type: it replaces the one put
    /// aside.
    pub(super) fn chosen(&mut self, category: ToolCategory) {
        self.aside[category as usize] = None;
    }

    /// The active layer is now of type `layer`. Returns the custom tool to
    /// take up again. With a tool in hand that works on every layer
    /// (`shared`: move, zoom, selection) that one stays and the custom tool
    /// waits.
    pub(super) fn arrive(&mut self, layer: ToolCategory, shared: bool) -> Option<u64> {
        self.layer = layer;
        if shared {
            return None;
        }
        self.aside[layer as usize].take()
    }
}

/// The options panel of the bucket and the gradient edits one set of
/// settings. A custom tool of that kind lends it its own; this keeps the
/// basic tool's settings meanwhile, so that they are neither lost nor saved
/// with the custom tool's values.
#[derive(Clone, Copy, Debug, Default)]
pub struct BasicSettings<T> {
    own: Option<T>,
}

impl<T: Copy> BasicSettings<T> {
    pub(super) fn lend(&mut self, shown: &mut T, custom: T) {
        self.own.get_or_insert(*shown);
        *shown = custom;
    }

    pub(super) fn give_back(&mut self, shown: &mut T) {
        if let Some(own) = self.own.take() {
            *shown = own;
        }
    }

    /// The basic tool's settings, whatever is shown.
    pub(super) fn basic(&self, shown: T) -> T {
        self.own.unwrap_or(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(brush: ToolKind) -> TailChoice {
        use crate::app::pen::{PenMode, PenTool};
        TailChoice {
            tool: ActiveTool::new(brush).save(None),
            pen: PenKind {
                tool: PenTool::Pen,
                mode: PenMode::Basic,
            },
        }
    }

    #[test]
    fn the_tip_brings_back_the_tool_the_eraser_end_replaced() {
        let mut tail = TailTool::default();
        assert_eq!(tail.press(false), TailStep::Keep);
        assert_eq!(tail.press(true), TailStep::Erase);
        tail.hold(choice(ToolKind::Pencil));
        assert_eq!(tail.press(true), TailStep::Keep, "still erasing");
        assert_eq!(
            tail.press(false),
            TailStep::Restore(choice(ToolKind::Pencil))
        );
        assert_eq!(tail.press(false), TailStep::Keep);
    }

    #[test]
    fn a_tool_picked_after_erasing_stays_and_the_eraser_end_still_erases() {
        let mut tail = TailTool::default();
        tail.hold(choice(ToolKind::Pencil));
        tail.forget();
        assert_eq!(tail.press(false), TailStep::Keep);
        assert_eq!(tail.press(true), TailStep::Erase);
    }

    #[test]
    fn a_custom_tool_returns_with_its_layer_type() {
        use ToolCategory::{Pen, Raster};
        let mut tools = LayerTools::default();
        tools.put_aside(Raster, 7);
        assert_eq!(tools.arrive(Pen, false), None);
        tools.put_aside(Pen, 9);
        assert_eq!(tools.arrive(Raster, false), Some(7));
        assert_eq!(tools.arrive(Pen, false), Some(9));
        assert_eq!(tools.arrive(Raster, false), None, "taken up only once");
    }

    #[test]
    fn a_later_choice_replaces_the_custom_tool_put_aside() {
        use ToolCategory::{Pen, Raster};
        let mut tools = LayerTools::default();
        tools.put_aside(Raster, 7);
        tools.arrive(Pen, false);
        tools.chosen(Pen); // a pen tool says nothing about raster layers
        assert_eq!(tools.arrive(Raster, true), None, "the move tool stays");
        tools.arrive(Pen, false);
        assert_eq!(tools.arrive(Raster, false), Some(7));
        tools.put_aside(Raster, 7);
        tools.arrive(Pen, false);
        tools.chosen(Raster);
        assert_eq!(tools.arrive(Raster, false), None);
    }

    #[test]
    fn a_custom_bucket_does_not_change_the_basic_one() {
        let mut basic = BasicSettings::default();
        let mut shown = 10;
        basic.lend(&mut shown, 60);
        basic.lend(&mut shown, 80);
        assert_eq!((shown, basic.basic(shown)), (80, 10));
        basic.give_back(&mut shown);
        assert_eq!((shown, basic.basic(shown)), (10, 10));
        shown = 20;
        basic.give_back(&mut shown);
        assert_eq!(shown, 20, "nothing was lent");
    }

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
