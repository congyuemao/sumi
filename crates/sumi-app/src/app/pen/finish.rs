use eframe::egui::{self, Modifiers, Pos2, Rect};
use sumi_core::Command;
use sumi_core::linework::geometry::GeometryEdit;
use sumi_core::linework::{self, PenNode};

use super::{App, BoxMode, Drag, PathGesture, PenTool, PressureTarget, SelectedNode};

impl App {
    fn finish_path_geometry(&mut self) {
        let Some(Drag::Geometry(d)) = self.pen.gestures.drag.take() else {
            return;
        };
        if d.layer != self.doc.active_layer {
            return;
        }
        if let PathGesture::Deform {
            target,
            pending_shift_click: true,
            ..
        } = d.gesture
        {
            self.toggle_figure(d.layer, target.path);
            return;
        }
        if let PathGesture::Box { mode } = d.gesture {
            let Some(w) = self.pen_layer() else {
                return;
            };
            let rect = Rect::from_two_pos(d.start, d.end);
            let mut selected = Vec::new();
            let mut paths = Vec::new();
            for shape in &w.shapes {
                for p in &shape.paths {
                    let inside: Vec<_> = p
                        .points
                        .iter()
                        .map(|cp| {
                            let [x, y] = [cp.point[0] + p.offset[0], cp.point[1] + p.offset[1]];
                            f64::from(rect.min.x) < x
                                && x < f64::from(rect.max.x)
                                && f64::from(rect.min.y) < y
                                && y < f64::from(rect.max.y)
                        })
                        .collect();
                    // Segment selection needs both endpoints inside the box. For a
                    // whole path, any node inside the box is enough.
                    let whole = matches!(mode, BoxMode::Paths) && inside.contains(&true);
                    if whole {
                        paths.push((d.layer, p.id));
                    }
                    for (node, &hit) in inside.iter().enumerate() {
                        let one = if matches!(mode, BoxMode::Segments) {
                            let prev = (node + inside.len() - 1) % inside.len();
                            let next = (node + 1) % inside.len();
                            hit && ((node > 0 || p.closed) && inside[prev]
                                || (node + 1 < inside.len() || p.closed) && inside[next])
                        } else {
                            hit
                        };
                        if whole || one {
                            selected.push(SelectedNode {
                                path: p.id,
                                id: p.points[node].id,
                            });
                        }
                    }
                }
            }
            if matches!(mode, BoxMode::Paths) {
                self.pen.gestures.figure_selection = paths;
            }
            selected.sort_unstable();
            if matches!(mode, BoxMode::Subtract) {
                self.pen
                    .gestures
                    .group
                    .retain(|n| selected.binary_search(n).is_err());
            } else {
                self.pen.gestures.group = selected;
            }
            self.pen.gestures.group_layer = Some(d.layer);
        } else if let Some(edit) = d.edit {
            if matches!(edit, GeometryEdit::Connect { .. }) {
                self.pen.gestures.selected = None;
                self.pen.gestures.group.clear();
            }
            self.apply(Command::EditPenGeometry {
                layer: d.layer,
                edit,
            });
        }
    }

    pub fn pen_release(&mut self) {
        if matches!(self.pen.gestures.drag, Some(Drag::PressureBox { .. })) {
            let Some(Drag::PressureBox {
                layer,
                start,
                end,
                subtract,
            }) = self.pen.gestures.drag.take()
            else {
                unreachable!()
            };
            if layer != self.doc.active_layer {
                return;
            }
            if let Some(w) = self.pen_layer() {
                let rect = Rect::from_two_pos(start, end);
                let selected = &mut self.pen.gestures.pressure_selection;
                if !subtract {
                    selected.clear();
                }
                for shape in &w.shapes {
                    for path in &shape.paths {
                        for (i, q, xy) in path.pressure_handles() {
                            if rect.contains(Pos2::new(xy[0] as f32, xy[1] as f32)) {
                                let t = PressureTarget {
                                    layer,
                                    path: path.id,
                                    node: path.points[i].id,
                                    point: Some(q.id),
                                };
                                if subtract {
                                    selected.retain(|x| *x != t);
                                } else {
                                    selected.push(t);
                                }
                            }
                        }
                    }
                }
            }
            return;
        }
        if matches!(self.pen.gestures.drag, Some(Drag::Geometry(_))) {
            self.finish_path_geometry();
            return;
        }
        if let Some(Drag::Outline {
            layer,
            points,
            symmetry,
        }) = self.pen.gestures.drag.take()
        {
            let mut samples: Vec<_> = points
                .iter()
                .map(|p| linework::vectorize::StrokeSample {
                    at: [f64::from(p.x), f64::from(p.y)],
                    pressure: 1.0,
                })
                .collect();
            if samples.len() < 3 {
                return;
            }
            samples.push(samples[0]);
            if let Some((fit, _)) = linework::vectorize::vectorize_with(
                &samples,
                f64::from(self.pen.tolerance.clamp(0.1, 100.0)),
                linework::vectorize::Fit::Normal,
                false,
                false,
            ) {
                let nodes: Vec<_> = fit
                    .into_iter()
                    .map(|n| {
                        let mut node = PenNode::at(n.node.point[0], n.node.point[1]);
                        node.sharp = n.pointed;
                        node
                    })
                    .collect();
                if nodes.len() >= 3 && self.pen_editable(layer) {
                    self.apply(Command::AddFigurePath {
                        layer,
                        symmetry,
                        nodes,
                        color: self.color,
                    });
                }
            }
        }
    }

    /// 曲线 / 折线: Enter or a double click finishes, Esc throws the clicks
    /// away, Backspace takes the last one back.
    pub fn pen_keys(&mut self, ctx: &egui::Context, double_click: bool) {
        if self.pen.gestures.clicks.is_none() {
            return;
        }
        let (enter, esc, back) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, egui::Key::Enter),
                i.consume_key(Modifiers::NONE, egui::Key::Escape),
                i.consume_key(Modifiers::NONE, egui::Key::Backspace),
            )
        });
        let still = self.pen_active()
            && matches!(self.path_tool(), PenTool::Curve | PenTool::Polyline)
            && self
                .pen
                .gestures
                .clicks
                .as_ref()
                .is_some_and(|(layer, _, _)| *layer == self.doc.active_layer);
        if esc || !still {
            self.pen.gestures.clicks = None;
            return;
        }
        if back {
            self.undo_pen_click();
        }
        if enter || double_click {
            self.finish_clicks();
        }
    }

    /// A 曲线 or 折线 on the active layer waits for its next click.
    pub(in crate::app) fn pen_clicks_pending(&self) -> bool {
        (self.pen.gestures.clicks.as_ref())
            .is_some_and(|(layer, _, _)| *layer == self.doc.active_layer)
    }

    /// Take back the last click of a 曲线 or 折线; false when there is none.
    pub(in crate::app) fn undo_pen_click(&mut self) -> bool {
        if !self.pen_clicks_pending() {
            return false;
        }
        if let Some((_, pts, _)) = &mut self.pen.gestures.clicks {
            pts.pop();
            if pts.is_empty() {
                self.pen.gestures.clicks = None;
            }
        }
        true
    }

    fn finish_clicks(&mut self) {
        let Some((layer, pts, symmetry)) = self.pen.gestures.clicks.take() else {
            return;
        };
        // a double click adds the same point twice
        let mut nodes: Vec<PenNode> = Vec::new();
        for p in pts {
            let q = (p.x, p.y);
            if nodes
                .last()
                .is_some_and(|n| (n.x - q.0).hypot(n.y - q.1) < 1.0)
            {
                continue;
            }
            nodes.push(p);
        }
        if nodes.len() < 2 {
            return;
        }
        if layer != self.doc.active_layer || !self.pen_editable(layer) {
            return;
        }
        if self.shape_layer() {
            if nodes.len() >= 3 {
                self.apply(Command::AddFigurePath {
                    layer,
                    symmetry,
                    nodes,
                    color: self.color,
                });
            }
            return;
        }
        let style = self.pen_style();
        let curve = self.pen_curve();
        self.apply(Command::PenPath {
            symmetry,
            layer,
            nodes,
            closed: false,
            style,
            curve,
        });
    }
}
