use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use sumi_core::linework;

use super::{App, Drag, PathGesture, PenTool, PressureTarget, SelectedNode};

impl App {
    /// Paths and nodes over the canvas for 编辑路径 / 笔压 (and Ctrl), the
    /// clicks of 曲线 / 折线.
    pub fn paint_pen_overlay(&self, painter: &Painter, area: Rect, ctrl: bool) {
        if !self.pen_active() || !self.doc.layer_shown(self.doc.active_layer) {
            return;
        }
        let to = |x: f64, y: f64| self.view.to_screen(area, Pos2::new(x as f32, y as f32));
        let blue = Color32::from_rgb(0x30, 0x60, 0xff);
        if let Some(Drag::Outline { points, .. }) = &self.pen.gestures.drag {
            painter.add(egui::Shape::line(
                points
                    .iter()
                    .map(|p| self.view.to_screen(area, *p))
                    .collect(),
                Stroke::new(1.0, blue),
            ));
        }
        if let Some((_, pts, _)) = &self.pen.gestures.clicks {
            let mut nodes: Vec<Pos2> = pts
                .iter()
                .map(|p| Pos2::new(p.x as f32, p.y as f32))
                .collect();
            if let Some(h) = painter.ctx().pointer_hover_pos() {
                nodes.push(self.view.to_canvas(area, h));
            }
            let line: Vec<Pos2> = if self.shape_layer() && nodes.len() > 2 {
                let positions: Vec<_> = nodes
                    .iter()
                    .map(|p| [f64::from(p.x), f64::from(p.y)])
                    .collect();
                let sharp: Vec<_> = (0..nodes.len())
                    .map(|i| pts.get(i).is_some_and(|p| p.sharp))
                    .collect();
                let handles = linework::curve::normal_handles(&positions, &sharp, true);
                let curve: Vec<_> = positions
                    .into_iter()
                    .zip(handles)
                    .map(|(point, (handle_in, handle_out))| linework::curve::Node {
                        point,
                        handle_in,
                        handle_out,
                    })
                    .collect();
                linework::curve::flatten(&curve, true, 12)
                    .into_iter()
                    .map(|q| to(q[0], q[1]))
                    .collect()
            } else if self.pen.tool == PenTool::Curve && nodes.len() > 2 {
                let pts: Vec<[f64; 2]> = nodes
                    .iter()
                    .map(|p| [f64::from(p.x), f64::from(p.y)])
                    .collect();
                let path = linework::vectorize::through_points(&pts, true, false);
                let curve: Vec<linework::curve::Node> = path.iter().map(|n| n.node).collect();
                linework::curve::flatten(&curve, false, 12)
                    .into_iter()
                    .map(|q| to(q[0], q[1]))
                    .collect()
            } else {
                nodes
                    .iter()
                    .map(|p| self.view.to_screen(area, *p))
                    .collect()
            };
            painter.add(egui::Shape::line(line, Stroke::new(1.0, blue)));
            for p in pts {
                let s = to(p.x, p.y);
                painter.rect_filled(Rect::from_center_size(s, egui::vec2(5.0, 5.0)), 0.0, blue);
            }
        }
        let show = ctrl || matches!(self.path_tool(), PenTool::Edit | PenTool::Pressure);
        if !show {
            return;
        }
        let Some(w) = self.pen_layer() else {
            return;
        };
        let w = match &self.pen.gestures.drag {
            Some(Drag::PressureBox { start, end, .. }) => {
                let a = self.view.to_screen(area, *start);
                let b = self.view.to_screen(area, *end);
                painter.rect_stroke(
                    Rect::from_two_pos(a, b),
                    0.0,
                    Stroke::new(1.0, blue),
                    egui::StrokeKind::Inside,
                );
                w
            }
            Some(Drag::Geometry(d)) => {
                let a = self.view.to_screen(area, d.start);
                let b = self.view.to_screen(area, d.end);
                if matches!(d.gesture, PathGesture::Box { .. }) {
                    painter.rect_stroke(
                        Rect::from_two_pos(a, b),
                        0.0,
                        Stroke::new(1.0, blue),
                        egui::StrokeKind::Inside,
                    );
                } else if matches!(d.gesture, PathGesture::Connect(_)) {
                    painter.line_segment([a, b], Stroke::new(1.0, blue));
                }
                d.preview.clone().unwrap_or(w)
            }
            _ => w,
        };
        // only the lines on screen
        let corners = [
            area.left_top(),
            area.right_top(),
            area.left_bottom(),
            area.right_bottom(),
        ]
        .map(|q| self.view.to_canvas(area, q));
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for q in corners {
            lo = [lo[0].min(f64::from(q.x)), lo[1].min(f64::from(q.y))];
            hi = [hi[0].max(f64::from(q.x)), hi[1].max(f64::from(q.y))];
        }
        for s in &w.shapes {
            for p in &s.paths {
                let off = linework::path_box(p)
                    .is_none_or(|b| b[0] > hi[0] || b[2] < lo[0] || b[1] > hi[1] || b[3] < lo[1]);
                if off {
                    continue;
                }
                let nodes = linework::abs_nodes(p);
                let line: Vec<Pos2> = linework::curve::flatten(&nodes, p.closed, 12)
                    .into_iter()
                    .map(|q| to(q[0], q[1]))
                    .collect();
                let color = if self
                    .pen
                    .gestures
                    .figure_selection
                    .contains(&(self.doc.active_layer, p.id))
                {
                    Color32::from_rgb(255, 128, 0)
                } else {
                    blue
                };
                painter.add(egui::Shape::line(line, Stroke::new(1.0, color)));
                if self.path_tool() == PenTool::Pressure {
                    // Sumi's point glyphs; the archive confirms distinct point targets
                    // but does not establish the exact color or radius.
                    for (i, mark, xy) in p.pressure_handles() {
                        let at = to(xy[0], xy[1]);
                        let value = self
                            .pen
                            .pressure_channel
                            .value(mark.weight, mark.second)
                            .clamp(0.0, 5.0);
                        let selected =
                            self.pen
                                .gestures
                                .pressure_selection
                                .contains(&PressureTarget {
                                    layer: self.doc.active_layer,
                                    path: p.id,
                                    node: p.points[i].id,
                                    point: Some(mark.id),
                                });
                        painter.circle_filled(
                            at,
                            if selected { 4.5 } else { 3.0 },
                            if selected {
                                blue
                            } else {
                                Color32::from_rgb(0xff, 0x90, 0x30)
                            },
                        );
                        painter.circle_stroke(at, 3.0, Stroke::new(1.0, Color32::BLACK));
                        painter.circle_stroke(at, 4.0 + 8.0 * value.sqrt(), Stroke::new(1.0, blue));
                    }
                }
                for (index, (n, cp)) in nodes.iter().zip(&p.points).enumerate() {
                    if p.curve == linework::CurveType::Bezier
                        && (ctrl || self.pen.tool == PenTool::Edit)
                        && self.pen.gestures.selected
                            == Some((
                                self.doc.active_layer,
                                SelectedNode {
                                    path: p.id,
                                    id: cp.id,
                                },
                            ))
                    {
                        let at = to(n.point[0], n.point[1]);
                        for h in [n.handle_in, n.handle_out] {
                            let h = to(h[0], h[1]);
                            painter.line_segment([at, h], Stroke::new(1.0, blue));
                            painter.circle_filled(h, 3.0, blue);
                        }
                    }
                    let at = to(n.point[0], n.point[1]);
                    let selected = self.pen.gestures.group_layer == Some(self.doc.active_layer)
                        && self
                            .pen
                            .gestures
                            .group
                            .binary_search(&SelectedNode {
                                path: p.id,
                                id: cp.id,
                            })
                            .is_ok();
                    // Mark open endpoints and deformation anchors with diamonds, as in SAI 2.
                    // The two passes draw an outer selection color and a smaller filled marker.
                    let scale = self.metrics.scale;
                    let border = if selected {
                        Color32::from_rgb(192, 0, 0)
                    } else {
                        Color32::from_rgb(0, 96, 255)
                    };
                    if cp.deform_anchor() || (!p.closed && (index == 0 || index + 1 == nodes.len()))
                    {
                        for (radius, color) in [
                            (if selected { 4.75 } else { 3.75 }, border),
                            (3.0, Color32::from_rgb(255, 224, 0)),
                        ] {
                            let r = radius * scale;
                            painter.add(egui::Shape::convex_polygon(
                                vec![
                                    at + egui::vec2(r, 0.0),
                                    at + egui::vec2(0.0, r),
                                    at - egui::vec2(r, 0.0),
                                    at - egui::vec2(0.0, r),
                                ],
                                color,
                                Stroke::NONE,
                            ));
                        }
                    } else {
                        painter.circle_filled(at, scale * if selected { 3.5 } else { 2.9 }, border);
                        painter.circle_filled(at, scale * 2.25, Color32::GREEN);
                    }
                    if self.path_tool() == PenTool::Pressure {
                        // the pressure as a ring
                        let value = self.pen.pressure_channel.value(cp.weight, cp.second);
                        let rr = 4.0 + 8.0 * value.clamp(0.0, 5.0).sqrt();
                        painter.circle_stroke(
                            at,
                            rr,
                            Stroke::new(1.0, Color32::from_rgb(0xff, 0x60, 0x30)),
                        );
                    }
                }
            }
        }
    }
}
