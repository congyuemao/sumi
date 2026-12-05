//! 渐变: drag a line on the canvas; the gradient shows as a preview and is
//! painted on 确定 (or Enter), dropped on 中止 (or Esc), as in SAI 2. A new
//! drag replaces the pending one.

use std::collections::HashSet;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use sumi_core::tile::TileKey;
use sumi_core::{Command, LayerId, preview_tiles};

use super::App;
use crate::canvas::View;
use crate::xform::{Preview, Throttle};

pub use sumi_core::saitool::GradientSettings;

/// A gradient being dragged or waiting for 确定.
pub struct GradDrag {
    layer: LayerId,
    from: Pos2,
    to: Pos2,
    pub dragging: bool,
    shown: Option<(u64, Command)>,
    preview: Option<Preview>,
    throttle: Throttle,
}

impl GradDrag {
    /// The pending gradient on its layer, as the canvas shows it.
    pub(crate) fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }
}

impl App {
    pub fn begin_gradient(&mut self, c: Pos2) {
        self.finish_gradient(false);
        let layer = self.doc.active_layer;
        // refuse folders, locked and hidden layers up front
        if !self.can_paint(sumi_core::Target::Pixels) {
            return;
        }
        self.doc.grad = Some(GradDrag {
            layer,
            from: c,
            to: c,
            dragging: true,
            shown: None,
            preview: None,
            throttle: Throttle::default(),
        });
    }

    pub fn drag_gradient(&mut self, c: Pos2) -> bool {
        match self.doc.grad.as_mut() {
            Some(g) if g.dragging => {
                g.to = c;
                true
            }
            _ => false,
        }
    }

    pub fn release_gradient(&mut self) {
        if let Some(g) = self.doc.grad.as_mut() {
            g.dragging = false;
            if g.from.distance(g.to) < 0.5 {
                // a click without a drag: nothing to paint
                self.finish_gradient(false);
            }
        }
    }

    fn gradient_command(&self, g: &GradDrag) -> Option<Command> {
        if g.from.distance(g.to) < 0.5 {
            return None;
        }
        let o = self.gradient;
        Some(Command::Gradient {
            layer: g.layer,
            from: [f64::from(g.from.x), f64::from(g.from.y)],
            to: [f64::from(g.to.x), f64::from(g.to.y)],
            start: self.color,
            end: (!o.to_transparent).then_some(self.bg_color),
            reverse: o.reverse,
            circular: o.circular,
            s_curve: o.s_curve,
            opacity: 1.0,
        })
    }

    /// 确定 (`apply`) or 中止 the pending gradient.
    pub fn finish_gradient(&mut self, apply: bool) {
        if let Some(g) = self.doc.take_gradient() {
            self.end_gradient(&g, apply, None);
        }
    }

    /// Paint (`apply`) a gradient taken from the active document (`parked`
    /// `None`) or from the parked document slot `parked`.
    pub(super) fn end_gradient(&mut self, g: &GradDrag, apply: bool, parked: Option<usize>) {
        if apply && let Some(cmd) = self.gradient_command(g) {
            self.note_color_used();
            self.apply_to(parked, cmd);
        }
    }

    /// Keep the preview in step with the drag and the options.
    pub fn update_gradient_preview(&mut self, ctx: &egui::Context) {
        if self.doc.grad.is_some()
            && (self.tool.canvas() != Some(super::CanvasTool::Gradient)
                || self.doc.active_layer
                    != self
                        .doc
                        .grad
                        .as_ref()
                        .map_or(self.doc.active_layer, |g| g.layer))
        {
            self.finish_gradient(false);
            return;
        }
        let Some(mut g) = self.doc.grad.take() else {
            return;
        };
        let cmd = self
            .gradient_command(&g)
            .map(|cmd| (self.doc.editor.state_id(), cmd));
        if cmd != g.shown {
            if g.throttle.ready() || !g.dragging {
                let doc = self.doc.editor.document();
                let layer = g.layer;
                let p = match &cmd {
                    Some((_, cmd)) => g.throttle.run(|| {
                        let next = preview_tiles(doc, cmd).ok()?;
                        let old = &doc.raster(layer).ok()?.tiles;
                        let keys: HashSet<TileKey> = old
                            .keys()
                            .chain(next.keys())
                            .copied()
                            .filter(|k| old.get(k) != next.get(k))
                            .collect();
                        Some(Preview::from_tiles(layer, &next, keys))
                    }),
                    None => None,
                };
                let mut keys: HashSet<TileKey> =
                    g.preview.take().map(|p| p.touched).unwrap_or_default();
                if let Some(p) = &p {
                    keys.extend(p.touched.iter().copied());
                }
                g.preview = p;
                g.shown = cmd;
                super::canvas_view::redraw_preview_tiles(
                    ctx,
                    doc,
                    layer,
                    &mut self.doc.stale_tiles,
                    &mut self.doc.tiles,
                    &mut self.gpu_display,
                    keys,
                );
            } else {
                ctx.request_repaint();
            }
        }
        self.doc.grad = Some(g);
    }

    /// The line of the pending gradient on the canvas.
    pub fn paint_gradient_line(&self, painter: &Painter, area: Rect, view: &View) {
        let Some(g) = &self.doc.grad else {
            return;
        };
        let a = view.to_screen(area, g.from);
        let b = view.to_screen(area, g.to);
        painter.line_segment([a, b], Stroke::new(3.0, Color32::from_white_alpha(160)));
        painter.line_segment([a, b], Stroke::new(1.0, Color32::BLACK));
        for p in [a, b] {
            painter.circle_filled(p, 3.5, Color32::WHITE);
            painter.circle_stroke(p, 3.5, Stroke::new(1.0, Color32::BLACK));
        }
    }
}

impl super::docs::DocState {
    /// Take the pending gradient; its preview tiles need redrawing.
    pub(super) fn take_gradient(&mut self) -> Option<GradDrag> {
        let g = self.grad.take()?;
        if let Some(p) = &g.preview {
            self.stale_tiles.extend(p.touched.iter().copied());
        }
        Some(g)
    }
}
