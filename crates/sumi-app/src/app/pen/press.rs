use eframe::egui::{self, Modifiers, Pos2, Rect};
use sumi_core::linework::geometry::{GeometryEdit, HandleMode, NodeRef};
use sumi_core::linework::{self, Linework, PenNode};
use sumi_core::{Command, LayerId};

use super::{BoxMode, Drag, PathDrag, PathEditMode, PathGesture, PenTool, REACH, SelectedNode};
use crate::app::App;

impl App {
    /// A press on the canvas with a pen tool; true when a stroke preview
    /// started. Ctrl gives 编辑路径 for the moment (SAI).
    pub fn pen_press(&mut self, area: Rect, pos: Pos2, m: Modifiers) -> bool {
        let Some(w) = self.pen_layer() else {
            return false;
        };
        let layer = self.doc.active_layer;
        if !self.pen_editable(layer) {
            return false;
        }
        let c = self.view.to_canvas(area, pos);
        let reach = f64::from(REACH / self.view.zoom);
        let at = [f64::from(c.x), f64::from(c.y)];
        let pressure = self.path_tool() == PenTool::Pressure;
        // Shift+Ctrl on empty canvas boxes pressure knots exclusively for this tool.
        let box_pressure = (m.shift && (m.command || m.ctrl))
            || (m.alt && !self.pen.gestures.pressure_selection.is_empty());
        if pressure && box_pressure && w.hit_path(at, reach).is_none() {
            self.pen.gestures.drag = Some(Drag::PressureBox {
                layer,
                start: c,
                end: c,
                subtract: m.alt,
            });
            return false;
        }
        if pressure && !m.shift && self.pressure_press(&w, c, pos, m) {
            return false;
        }
        let tool = if m.command || m.ctrl || (m.shift && m.alt) {
            PenTool::Edit
        } else {
            self.path_tool()
        };
        match tool {
            PenTool::Pen if self.shape_layer() => {
                self.pen.gestures.drag = Some(Drag::Outline {
                    layer,
                    symmetry: self.stroke_symmetry(),
                    points: vec![c],
                });
                false
            }
            PenTool::Pen => self.begin_pen_stroke(area, pos),
            PenTool::Eraser | PenTool::Weight | PenTool::Recolor => {
                let key = self.pen_key();
                self.pen.gestures.drag = Some(Drag::Touch {
                    layer,
                    last: c,
                    done: Vec::new(),
                    key,
                });
                self.pen_touch(c);
                false
            }
            PenTool::Edit => {
                let key = self.pen_key();
                if self.begin_path_geometry(&w, c, m, reach) {
                    return false;
                }
                if let Some((path, node)) = w.hit_node(at, reach) {
                    let Some(info) = w.path_info(path) else {
                        return false;
                    };
                    self.pen.gestures.selected =
                        SelectedNode::from_index(&w, NodeRef { path, node }).map(|n| (layer, n));
                    self.pen.gestures.figure_selection = vec![(layer, path)];
                    let nodes = info.nodes;
                    if m.alt || (!m.any() && self.pen.edit_mode == PathEditMode::DeleteNode) {
                        // Alt+click: delete the node (the line when it is the last)
                        self.pen.gestures.selected = None;
                        self.apply(Command::EditPenGeometry {
                            layer,
                            edit: GeometryEdit::DeleteNode {
                                target: NodeRef { path, node },
                            },
                        });
                    } else {
                        self.pen.gestures.drag = Some(Drag::Node {
                            layer,
                            path,
                            node,
                            nodes,
                            key,
                        });
                    }
                } else if let Some(path) = w.hit_path(at, reach) {
                    if m.shift && !m.alt {
                        // Sumi extends the shape selection with Shift+click on an outline.
                        self.toggle_figure(layer, path);
                        return false;
                    }
                    self.pen.gestures.figure_selection = vec![(layer, path)];
                    self.pen.gestures.selected =
                        SelectedNode::from_index(&w, NodeRef { path, node: 0 }).map(|n| (layer, n));
                    if m.alt || (!m.any() && self.pen.edit_mode == PathEditMode::DeleteNode) {
                        self.apply(Command::DeletePenPaths {
                            layer,
                            paths: vec![path],
                        });
                    } else if (m.command || m.ctrl || self.pen.edit_mode == PathEditMode::MoveNode)
                        && !m.shift
                        && self.pen.tool == PenTool::Edit
                    {
                        // Ctrl+click on a line (with 编辑路径 chosen): a new node there
                        self.pen_insert_node(&w, layer, path, at);
                    } else {
                        self.pen.gestures.drag = Some(Drag::Line {
                            layer,
                            path,
                            from: c,
                            applied: egui::Vec2::ZERO,
                            snap: w.find_path(path).is_some_and(|(s, _)| {
                                linework::geometry::snaps_translation(&w.shapes[s].style)
                            }),
                            key,
                        });
                    }
                } else {
                    self.pen.gestures.figure_selection.clear();
                    self.pen.gestures.selected = None;
                }
                false
            }
            PenTool::Pressure => false,
            PenTool::Curve | PenTool::Polyline => {
                let mut node = PenNode::at(f64::from(c.x), f64::from(c.y));
                node.sharp = tool == PenTool::Polyline || (self.shape_layer() && m.shift);
                match &mut self.pen.gestures.clicks {
                    Some((l, pts, _)) if *l == layer => pts.push(node),
                    _ => {
                        self.pen.gestures.clicks = Some((layer, vec![node], self.stroke_symmetry()))
                    }
                }
                false
            }
        }
    }

    fn begin_path_geometry(&mut self, w: &Linework, c: Pos2, m: Modifiers, reach: f64) -> bool {
        use PathEditMode as Mode;
        let layer = self.doc.active_layer;
        let at = [f64::from(c.x), f64::from(c.y)];
        let ctrl = m.ctrl || m.command;
        let mode = if self.pen.tool == PenTool::Edit && !m.any() {
            self.pen.edit_mode
        } else {
            Mode::Edit
        };
        if self.pen.gestures.group_layer != Some(layer) {
            self.pen.gestures.group.clear();
            self.pen.gestures.group_layer = Some(layer);
        }
        let node = w
            .hit_node(at, reach)
            .map(|(path, node)| NodeRef { path, node });
        let path = node.map(|n| n.path).or_else(|| w.hit_path(at, reach));
        // The outline clicked last is what 对称实像转换为实体图形 acts on;
        // the gestures below may take the click before the plain hit test.
        if !m.shift {
            self.pen.gestures.figure_selection = path.map(|p| (layer, p)).into_iter().collect();
        }
        if (ctrl && m.shift && m.alt) || mode == Mode::DeletePath {
            if let Some(path) = path {
                self.apply(Command::DeletePenPaths {
                    layer,
                    paths: vec![path],
                });
            }
            self.pen.gestures.group.clear();
            return true;
        }
        let mut gesture = None;
        // Handles take precedence over curves, but never over the anchor they coincide with.
        if mode == Mode::Edit
            && (ctrl || (m.shift && m.alt))
            && let Some((l, selected)) = self.pen.gestures.selected
            && l == layer
            && let Some(NodeRef { path, node: i }) = selected.resolve(w)
            && let Some((si, pi)) = w.find_path(path)
        {
            let p = &w.shapes[si].paths[pi];
            if p.curve == linework::CurveType::Bezier
                && let Some(cp) = p.points.get(i)
            {
                let world = |v: [f64; 2]| [v[0] + p.offset[0], v[1] + p.offset[1]];
                let near = |v: [f64; 2]| (v[0] - at[0]).hypot(v[1] - at[1]) <= reach;
                if !near(world(cp.point)) {
                    for (incoming, h) in [(true, cp.handle_in), (false, cp.handle_out)] {
                        if near(world(h)) {
                            let mode = if ctrl && m.shift {
                                HandleMode::Stretch
                            } else if ctrl && m.alt {
                                HandleMode::Redraw
                            } else if m.alt {
                                HandleMode::Bend
                            } else {
                                HandleMode::Rotate
                            };
                            gesture = Some(PathGesture::Handle {
                                target: NodeRef { path, node: i },
                                incoming,
                                mode,
                                initial: world(h),
                            });
                            break;
                        }
                    }
                }
            }
        }
        if gesture.is_none() {
            if let Some(target) = node
                && ((ctrl && m.alt)
                    || (m.shift && m.alt)
                    || matches!(mode, Mode::Anchor | Mode::Corner))
            {
                self.pen.gestures.selected =
                    SelectedNode::from_index(w, target).map(|n| (layer, n));
                if mode == Mode::Anchor || (m.shift && m.alt) {
                    self.apply(Command::EditPenGeometry {
                        layer,
                        edit: GeometryEdit::DeformAnchor { target },
                    });
                    return true;
                }
                let Some((si, pi)) = w.find_path(target.path) else {
                    return true;
                };
                let p = &w.shapes[si].paths[pi];
                if p.curve != linework::CurveType::Bezier {
                    self.apply(Command::EditPenGeometry {
                        layer,
                        edit: GeometryEdit::Corner { target },
                    });
                    return true;
                }
                let cp = &p.points[target.node];
                gesture = Some(PathGesture::Handle {
                    target,
                    incoming: false,
                    mode: HandleMode::Redraw,
                    initial: [p.offset[0] + cp.point[0], p.offset[1] + cp.point[1]],
                });
            } else if path.is_none() && (m.shift || ctrl || m.alt) {
                let mode = if m.alt {
                    BoxMode::Subtract
                } else if m.shift {
                    BoxMode::Segments
                } else {
                    BoxMode::Nodes
                };
                gesture = Some(PathGesture::Box { mode });
            } else if let Some(target) = node
                && ((ctrl && m.shift) || mode == Mode::Connect)
            {
                gesture = Some(PathGesture::Connect(target));
            } else if let Some(path) = path
                && ((ctrl && m.shift) || mode == Mode::Duplicate)
            {
                gesture = Some(PathGesture::Duplicate(path));
            } else if let Some(path) = path
                && (mode == Mode::Deform || (m.shift && !ctrl && !m.alt))
            {
                if let Some(target) = node {
                    gesture = Some(PathGesture::Deform {
                        pending_shift_click: m.shift && !ctrl && !m.alt,
                        target,
                        fraction: None,
                    });
                } else {
                    let Some((s, p)) = w.find_path(path) else {
                        return true;
                    };
                    let p = &w.shapes[s].paths[p];
                    if let Some((d, seg, t)) =
                        linework::curve::nearest(&linework::abs_nodes(p), p.closed, at)
                        && d <= reach
                    {
                        gesture = Some(PathGesture::Deform {
                            pending_shift_click: m.shift && !ctrl && !m.alt,
                            target: NodeRef { path, node: seg },
                            fraction: Some(t),
                        });
                    }
                }
            } else if ((ctrl && m.alt) || mode == Mode::MoveShape)
                && let Some(path) = path
            {
                gesture = Some(PathGesture::MoveShape(path));
            } else if ((m.shift && m.alt) || mode == Mode::MovePath)
                && let Some(path) = path
            {
                let key = self.pen_key();
                self.pen.gestures.drag = Some(Drag::Line {
                    layer,
                    path,
                    from: c,
                    applied: egui::Vec2::ZERO,
                    snap: w.find_path(path).is_some_and(|(s, _)| {
                        linework::geometry::snaps_translation(&w.shapes[s].style)
                    }),
                    key,
                });
                return true;
            }
        }
        if let Some(gesture) = gesture {
            self.pen.gestures.drag = Some(Drag::Geometry(PathDrag {
                layer,
                start: c,
                end: c,
                gesture,
                edit: None,
                preview: None,
            }));
            return true;
        }
        if matches!(
            mode,
            Mode::Connect
                | Mode::Anchor
                | Mode::Duplicate
                | Mode::Deform
                | Mode::MoveShape
                | Mode::MovePath
                | Mode::Corner
        ) {
            return true;
        }
        self.pen.gestures.group.clear();
        if !ctrl && !m.alt && !m.shift && mode == Mode::Edit {
            let selected = node.and_then(|n| SelectedNode::from_index(w, n));
            self.pen.gestures.selected = selected.map(|n| (layer, n));
            if let Some(n) = selected {
                self.pen.gestures.group.push(n);
            } else if let Some(path) = path {
                let Some((s, p)) = w.find_path(path) else {
                    return true;
                };
                self.pen.gestures.group.extend(
                    w.shapes[s].paths[p]
                        .points
                        .iter()
                        .map(|n| SelectedNode { path, id: n.id }),
                );
                self.pen.gestures.group.sort_unstable();
            } else {
                self.pen.gestures.drag = Some(Drag::Geometry(PathDrag {
                    layer,
                    start: c,
                    end: c,
                    gesture: PathGesture::Box {
                        mode: BoxMode::Paths,
                    },
                    edit: None,
                    preview: None,
                }));
            }
            return true;
        }
        false
    }

    fn pen_insert_node(&mut self, w: &Linework, layer: LayerId, path: u32, at: [f64; 2]) {
        let Some((si, pi)) = w.find_path(path) else {
            return;
        };
        let p = &w.shapes[si].paths[pi];
        let nodes = linework::abs_nodes(p);
        let Some((_, seg, t)) = linework::curve::nearest(&nodes, p.closed, at) else {
            return;
        };
        self.apply(Command::EditPenGeometry {
            layer,
            edit: GeometryEdit::InsertNode {
                target: NodeRef { path, node: seg },
                t,
            },
        });
    }
}
