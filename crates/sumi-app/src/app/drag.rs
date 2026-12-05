//! The drag in progress on the canvas, from button press to release.
//!
//! A press starts at most one of these, so they share one field
//! (`App::drag`) instead of one `Option` each. Selections, free transforms
//! and gradients are not here: they stay open after the button is let go
//! (an unfinished polygon lasso, a transform box waiting for Enter, a
//! gradient line whose ends can still move), so each keeps its own field
//! and its own "button held" flag.

use super::persgrid::GridDrag;
use super::rulers::GuideDrag;
use super::shape::ShapeDrag;
use super::text::TextDrag;
use super::{ActiveStroke, MoveDrag};

// One per document, so the size of the stroke variant does not matter.
#[allow(clippy::large_enum_variant)]
pub(super) enum Drag {
    /// A brush, eraser or selection-pen stroke.
    Stroke(ActiveStroke),
    /// Moving pixels or a layer.
    Move(MoveDrag),
    Shape(ShapeDrag),
    /// Drawing a new text frame.
    Text(TextDrag),
    /// Ctrl+drag on a ruler, or editing a perspective or symmetry ruler.
    Guide(GuideDrag),
    /// Editing a perspective grid.
    Grid(GridDrag),
    /// Picking colors while the button is held.
    Pick,
}

/// Typed access to [`App::drag`](super::App). It is a trait on the field,
/// not methods on `App`, so a caller borrows only the drag and can still
/// use the other fields while it holds one.
pub(super) trait DragSlot {
    fn stroke(&self) -> Option<&ActiveStroke>;
    fn stroke_mut(&mut self) -> Option<&mut ActiveStroke>;
    fn take_stroke(&mut self) -> Option<ActiveStroke>;
    fn move_drag(&self) -> Option<&MoveDrag>;
    fn move_drag_mut(&mut self) -> Option<&mut MoveDrag>;
    fn take_move_drag(&mut self) -> Option<MoveDrag>;
    fn shape_drag(&self) -> Option<&ShapeDrag>;
    fn shape_drag_mut(&mut self) -> Option<&mut ShapeDrag>;
    fn take_shape_drag(&mut self) -> Option<ShapeDrag>;
    fn text_drag(&self) -> Option<&TextDrag>;
    fn take_text_drag(&mut self) -> Option<TextDrag>;
    fn guide_drag(&self) -> Option<&GuideDrag>;
    fn take_guide_drag(&mut self) -> Option<GuideDrag>;
    fn grid_drag(&self) -> Option<&GridDrag>;
    fn take_grid_drag(&mut self) -> Option<GridDrag>;
    fn picking(&self) -> bool;
    /// End color picking (a no-op during any other drag).
    fn stop_picking(&mut self);
}

macro_rules! access {
    ($variant:ident, $ty:ty, $get:ident, $take:ident) => {
        fn $get(&self) -> Option<&$ty> {
            match self {
                Some(Drag::$variant(d)) => Some(d),
                _ => None,
            }
        }
        fn $take(&mut self) -> Option<$ty> {
            match self.take() {
                Some(Drag::$variant(d)) => Some(d),
                other => {
                    *self = other;
                    None
                }
            }
        }
    };
    ($variant:ident, $ty:ty, $get:ident, $get_mut:ident, $take:ident) => {
        access!($variant, $ty, $get, $take);
        fn $get_mut(&mut self) -> Option<&mut $ty> {
            match self {
                Some(Drag::$variant(d)) => Some(d),
                _ => None,
            }
        }
    };
}

impl DragSlot for Option<Drag> {
    access!(Stroke, ActiveStroke, stroke, stroke_mut, take_stroke);
    access!(Move, MoveDrag, move_drag, move_drag_mut, take_move_drag);
    access!(
        Shape,
        ShapeDrag,
        shape_drag,
        shape_drag_mut,
        take_shape_drag
    );
    access!(Text, TextDrag, text_drag, take_text_drag);
    access!(Guide, GuideDrag, guide_drag, take_guide_drag);
    access!(Grid, GridDrag, grid_drag, take_grid_drag);

    fn picking(&self) -> bool {
        matches!(self, Some(Drag::Pick))
    }

    fn stop_picking(&mut self) {
        if self.picking() {
            *self = None;
        }
    }
}

impl super::App {
    /// A shape is being dragged out (for the self-test).
    pub(crate) fn dragging_shape(&self) -> bool {
        self.doc.drag.shape_drag().is_some()
    }
}
