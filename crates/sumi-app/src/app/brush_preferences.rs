//! Brush circle and size-drag preferences, shared by all canvas viewports.

use super::*;

pub(super) struct BrushSizeDrag {
    start: Pos2,
    anchor: Pos2,
    center: Pos2,
    relative: bool,
}

impl App {
    pub(super) fn begin_brush_size_drag(&mut self, area: Rect, pos: Pos2) {
        let start = self.view.to_canvas(area, pos);
        let relative = self.ui_cfg.relative_brush_size;
        // SAI 2 anchors the relative brush circle diagonally behind the
        // pointer so it keeps its radius when the drag starts.
        let diagonal = self.brush().size * self.view.zoom * 0.5 / 2.0_f32.sqrt();
        let anchor = if relative {
            self.view.to_canvas(area, pos - Vec2::splat(diagonal))
        } else {
            start
        };
        self.brush_size_drag = Some(BrushSizeDrag {
            start,
            anchor,
            center: anchor,
            relative,
        });
        self.drag_brush_size(area, pos);
    }

    pub(super) fn drag_brush_size(&mut self, area: Rect, pos: Pos2) -> bool {
        let point = self.view.to_canvas(area, pos);
        let Some(drag) = self.brush_size_drag.as_mut() else {
            return false;
        };
        // In absolute mode the drag spans a diameter. In relative mode the
        // pointer sets the radius around a fixed center, as in SAI 2.
        let size = if drag.relative {
            drag.center = drag.anchor;
            point.distance(drag.anchor) * 2.0
        } else {
            drag.center = drag.start.lerp(point, 0.5);
            point.distance(drag.start)
        };
        self.brush_mut().size = size.clamp(0.1, self.brush_size_limit());
        true
    }

    pub(crate) fn brush_circle(&self, area: Rect, pointer: Pos2) -> (Pos2, f32) {
        if let Some(drag) = &self.brush_size_drag {
            return (
                self.view.to_screen(area, drag.center),
                self.brush().size * self.view.zoom * 0.5,
            );
        }
        let sample = self.doc.drag.stroke().and_then(|s| s.points.last());
        let position = sample
            .filter(|_| self.ui_cfg.stabilized_brush_circle)
            .map_or(pointer, |p| self.view.to_screen(area, Pos2::new(p.x, p.y)));
        let brush = self
            .doc
            .drag
            .stroke()
            .map_or(self.brush(), |s| s.builder.brush());
        let diameter = if self.ui_cfg.actual_brush_circle
            && let Some(sample) = sample
        {
            brush.diameter_at(sample.pressure)
        } else {
            brush.size
        };
        (position, diameter * self.view.zoom * 0.5)
    }

    pub(crate) fn canvas_scroll_bounds(&self, area: Rect) -> Rect {
        let doc = self.doc.editor.document();
        let (w, h) = (doc.width as f32, doc.height as f32);
        let points = [
            Pos2::ZERO,
            Pos2::new(w, 0.0),
            Pos2::new(0.0, h),
            Pos2::new(w, h),
        ]
        .map(|p| self.view.to_screen(area, p));
        // SAI 2 doubles each scroll margin from half a viewport to a full
        // viewport for Ver.1. Include the current view after unrestricted pan.
        let margin = if self.ui_cfg.legacy_scroll_range {
            1.0
        } else {
            0.5
        };
        Rect::from_points(&points)
            .expand2(area.size() * margin)
            .union(area)
    }
}
