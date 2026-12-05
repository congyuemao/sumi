use std::sync::Arc;

use crate::i18n::trf;
use eframe::egui::Pos2;
use sumi_core::BrushParams;
use sumi_core::brush::HARDNESS_STEPS;
use sumi_core::linework::{self, Linework, LineworkKind, PenCurve, PenStyle};

use super::{App, PenMode, PenTool, REACH, hardness_step};

impl App {
    /// The active pen or shape layer's vector objects.
    pub fn pen_layer(&self) -> Option<Arc<Linework>> {
        self.doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()?
            .linework
            .clone()
    }

    /// Path tools are in use: a pen or shape layer is active and no selection,
    /// move or other canvas tool is chosen.
    pub fn pen_active(&self) -> bool {
        self.tool.canvas().is_none()
            && self.tool.selection_pen().is_none()
            && self
                .doc
                .editor
                .document()
                .layer(self.doc.active_layer)
                .is_ok_and(|l| l.linework.is_some())
    }

    pub fn shape_layer(&self) -> bool {
        self.pen_layer()
            .is_some_and(|w| w.kind == LineworkKind::Shape)
    }

    /// Shared tools use filled semantics on shape layers; ink-only tools fall back to freehand.
    pub fn path_tool(&self) -> PenTool {
        if self.shape_layer()
            && !matches!(
                self.pen.tool,
                PenTool::Pen | PenTool::Curve | PenTool::Edit | PenTool::Recolor
            )
        {
            PenTool::Pen
        } else {
            self.pen.tool
        }
    }

    /// The active custom tool when it is a pen tool.
    pub fn pen_custom(&self) -> Option<usize> {
        self.active_source()
            .filter(|&i| self.custom_tools.get(i).is_some_and(|c| c.pen.is_some()))
    }

    pub fn pen_brush(&self) -> &BrushParams {
        match self.pen_custom() {
            Some(i) => &self.custom_tools[i].params,
            None => &self.pen.brushes[self.pen.tool.slot()],
        }
    }

    pub fn pen_brush_mut(&mut self) -> &mut BrushParams {
        match self.pen_custom() {
            Some(i) => &mut self.custom_tools[i].params,
            None => &mut self.pen.brushes[self.pen.tool.slot()],
        }
    }

    /// The settings new lines are drawn with: the line tool's (or the
    /// active custom line tool's).
    fn line_brush(&self) -> &BrushParams {
        match self.pen_custom() {
            Some(i) => &self.custom_tools[i].params,
            None => &self.pen.brushes[0],
        }
    }

    /// The look of a new line: the line settings in the current color.
    pub fn pen_style(&self) -> PenStyle {
        let b = self.line_brush();
        PenStyle {
            color: self.color,
            size: b.size.clamp(0.1, 1000.0),
            density: b.density,
            min_size: if b.size_by_pressure { b.min_size } else { 1.0 },
            min_density: if b.density_by_pressure {
                b.min_density
            } else {
                1.0
            },
            hardness: hardness_step(b),
            paper: self.pen.paper,
            binary: self.pen.mode == PenMode::Binary,
        }
    }

    /// The curve new lines get (the Ver.1 group: SAI 1's).
    pub fn pen_curve(&self) -> PenCurve {
        if self.pen.mode == PenMode::Ver1 {
            PenCurve::Ver1
        } else {
            self.pen.curve
        }
    }

    pub fn select_pen_tool(&mut self, t: PenTool, mode: PenMode) {
        self.pen.gestures.pressure_selection.clear();
        self.finish_text(true);
        self.pen.gestures.drag = None;
        self.pen.tool = t;
        self.pen.mode = mode;
        self.tool.pick_path_tool();
        if !matches!(t, PenTool::Curve | PenTool::Polyline) {
            self.pen.gestures.clicks = None;
        }
    }

    /// 修改线, right button: take over a line's width, density and hardness
    /// (SAI: 右键读取笔画信息). True when a line was there.
    pub fn pen_read_line(&mut self, c: Pos2) -> bool {
        let Some(w) = self.pen_layer() else {
            return false;
        };
        let at = [f64::from(c.x), f64::from(c.y)];
        let reach = f64::from(REACH / self.view.zoom);
        let Some((si, _)) = w.hit_path(at, reach).and_then(|id| w.find_path(id)) else {
            return false;
        };
        let linework::Style::Ink(st) = &w.shapes[si].style else {
            return false;
        };
        let (size, density, hard) = (st.size, st.density, st.hardness as usize);
        let b = self.pen_brush_mut();
        b.size = size.clamp(0.1, 1000.0);
        b.density = density.clamp(0.0, 1.0);
        b.hardness = HARDNESS_STEPS[hard.min(4)];
        self.status = trf(
            "已读取线条：大小 {size}，浓度 {density}",
            &[
                ("size", &format_args!("{size:.1}")),
                ("density", &format_args!("{:.0}", density * 100.0)),
            ],
        );
        true
    }

    /// The pen's eraser end picks 修正液 on a pen layer.
    pub fn pen_follow_tail(&mut self, tail: bool) {
        match (tail, self.pen.tail_saved) {
            (true, None) => {
                self.pen.tail_saved = Some(self.pen.tool);
                self.pen.tool = PenTool::Eraser;
            }
            (false, Some(t)) => {
                self.pen.tail_saved = None;
                self.pen.tool = t;
            }
            _ => {}
        }
    }
}
