use std::sync::Arc;

use eframe::egui::{self, Modifiers, Pos2, Rect};
use sumi_core::Command;
use sumi_core::linework::PressureEdit;
use sumi_core::linework::geometry::{GeometryEdit, NodeRef};

use super::{App, Drag, PathGesture, REACH};

impl App {
    pub(in crate::app) fn update_path_geometry(&mut self, c: Pos2) {
        if !matches!(self.pen.gestures.drag, Some(Drag::Geometry(_))) {
            return;
        }
        let Some(w) = self.pen_layer() else {
            self.pen.gestures.drag = None;
            return;
        };
        let reach = f64::from(REACH / self.view.zoom);
        let Some(Drag::Geometry(d)) = &mut self.pen.gestures.drag else {
            return;
        };
        if d.layer != self.doc.active_layer {
            self.pen.gestures.drag = None;
            return;
        }
        if d.end == c {
            return;
        }
        d.end = c;
        let delta = [f64::from(c.x - d.start.x), f64::from(c.y - d.start.y)];
        let at = [f64::from(c.x), f64::from(c.y)];
        if let PathGesture::Deform {
            pending_shift_click,
            ..
        } = &mut d.gesture
            && *pending_shift_click
        {
            let travel = (c - d.start).abs().max_elem() * self.view.zoom;
            if travel <= f32::from(self.ui_cfg.move_distance) {
                return;
            }
            *pending_shift_click = false;
        }
        let edit = match &d.gesture {
            PathGesture::Box { .. } => return,
            PathGesture::Duplicate(path) => GeometryEdit::Duplicate { path: *path, delta },
            PathGesture::MoveShape(path) => GeometryEdit::MoveShape { path: *path, delta },
            PathGesture::Connect(from) => {
                d.edit = None;
                d.preview = None;
                let Some((path, node)) = w.hit_node(at, reach) else {
                    return;
                };
                if path == from.path {
                    return;
                }
                GeometryEdit::Connect {
                    from: *from,
                    to: NodeRef { path, node },
                }
            }
            PathGesture::Deform {
                target, fraction, ..
            } => GeometryEdit::Deform {
                target: *target,
                fraction: *fraction,
                delta,
            },
            PathGesture::Handle {
                target,
                incoming,
                mode,
                initial,
            } => GeometryEdit::Handle {
                target: *target,
                incoming: *incoming,
                mode: *mode,
                at: [initial[0] + delta[0], initial[1] + delta[1]],
            },
        };
        let mut preview = (*w).clone();
        match edit.apply_to(&mut preview) {
            Ok(_) => {
                d.edit = Some(edit);
                d.preview = Some(Arc::new(preview));
            }
            Err(_) => {
                d.edit = None;
                d.preview = None;
            }
        }
    }

    /// The pointer moved while a pen tool drags.
    pub fn pen_moved(&mut self, area: Rect, pos: Pos2, _modifiers: Modifiers) -> bool {
        let c = self.view.to_canvas(area, pos);
        match &mut self.pen.gestures.drag {
            None => return false,
            Some(Drag::Outline { points, .. }) => {
                points.push(c);
            }
            Some(Drag::Touch { .. }) => self.pen_touch(c),
            Some(Drag::Geometry(_)) => self.update_path_geometry(c),
            Some(Drag::Node {
                layer,
                path,
                node,
                nodes,
                key,
            }) => {
                let n = &mut nodes[*node];
                let delta = [f64::from(c.x) - n.x, f64::from(c.y) - n.y];
                for h in [&mut n.handle_in, &mut n.handle_out].into_iter().flatten() {
                    h[0] += delta[0];
                    h[1] += delta[1];
                }
                nodes[*node].x = f64::from(c.x);
                nodes[*node].y = f64::from(c.y);
                let cmd = Command::SetPenPath {
                    layer: *layer,
                    path: *path,
                    nodes: nodes.clone(),
                    closed: None,
                };
                let key = *key;
                self.apply_merging(cmd, key);
            }
            Some(Drag::Line {
                layer,
                path,
                from,
                applied,
                snap,
                key,
            }) => {
                let mut total = c - *from;
                if *snap {
                    total = egui::vec2(total.x.round_ties_even(), total.y.round_ties_even());
                }
                let d = total - *applied;
                if d.length() > 0.0 {
                    *applied = total;
                    let cmd = Command::MovePenPaths {
                        layer: *layer,
                        paths: vec![*path],
                        dx: f64::from(d.x),
                        dy: f64::from(d.y),
                    };
                    let key = *key;
                    self.apply_merging(cmd, key);
                }
            }
            Some(Drag::PressureBox { end, .. }) => *end = c,
            Some(Drag::Pressure {
                layer,
                targets,
                channel,
                start_x,
                last_delta,
                key,
            }) => {
                // SAI 2 adjusts pressure by the horizontal distance dragged on screen.
                // The original device-to-screen scale is unconfirmed at non-default DPI.
                let delta = ((pos.x - *start_x) / 100.0).clamp(-5.0, 5.0);
                if delta != *last_delta {
                    *last_delta = delta;
                    let changes = targets
                        .iter()
                        .map(|(target, start)| {
                            target.change(PressureEdit::Set {
                                point: target.point,
                                channel: *channel,
                                value: (*start + delta).clamp(0.0, channel.maximum()),
                            })
                        })
                        .collect();
                    let cmd = Command::EditPenPressure {
                        layer: *layer,
                        changes,
                    };
                    let key = *key;
                    self.apply_merging(cmd, key);
                }
            }
            Some(Drag::SlidePressure {
                layer,
                targets,
                from,
                chord,
                last_delta,
                key,
            }) => {
                let length_sq = chord.length_sq();
                if length_sq > 0.0 {
                    // As in SAI 2, project the drag onto the chord between the nodes
                    // and add the result as a fraction of the chord's length.
                    let delta = f64::from((c - *from).dot(*chord) / length_sq);
                    if delta == *last_delta {
                        return false;
                    }
                    // Move the leading mark first so the following selected marks can
                    // use its old position without crossing an unselected neighbor.
                    let increasing = delta > *last_delta;
                    targets.sort_by(|a, b| {
                        if increasing {
                            b.2.total_cmp(&a.2)
                        } else {
                            a.2.total_cmp(&b.2)
                        }
                    });
                    *last_delta = delta;
                    let changes = targets
                        .iter()
                        .map(|(target, point, start)| {
                            target.change(PressureEdit::Move {
                                point: *point,
                                at: start + delta,
                            })
                        })
                        .collect();
                    let cmd = Command::EditPenPressure {
                        layer: *layer,
                        changes,
                    };
                    let key = *key;
                    self.apply_merging(cmd, key);
                }
            }
        }
        false
    }

    pub fn pen_dragging(&self) -> bool {
        self.pen.gestures.drag.is_some()
    }
}
