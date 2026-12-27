//! Shape gestures and their canvas-space preview.
use super::*;
use eframe::egui::pos2;
use sumi_core::linework::{FigureKind, LineworkKind};

pub struct ShapeDrag {
    layer: LayerId,
    from: Pos2,
    to: Pos2,
    rect: Rect,
    kind: FigureKind,
    symmetry: Option<Symmetry>,
    hit: Option<u32>,
    moving: bool,
    alt_click: bool,
    travelled: bool,
    changed: bool,
    key: u64,
}

fn shape_rect(from: Pos2, to: Pos2, m: Modifiers) -> Rect {
    let mut d = to - from;
    if m.shift {
        let size = d.x.abs().max(d.y.abs());
        d = egui::vec2(
            if d.x < 0.0 { -size } else { size },
            if d.y < 0.0 { -size } else { size },
        );
    }
    Rect::from_two_pos(if m.alt { from - d } else { from }, from + d)
}

impl App {
    pub fn begin_shape(&mut self, c: Pos2, m: Modifiers) {
        let hit = self
            .doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()
            .and_then(|l| l.linework.as_ref())
            .filter(|w| w.kind == LineworkKind::Shape)
            .and_then(|w| {
                w.hit_path(
                    [f64::from(c.x), f64::from(c.y)],
                    5.0 / f64::from(self.view.zoom),
                )
            });
        if (m.ctrl || m.command) && hit.is_none() {
            return;
        }
        // Say it now rather than after the shape has been drawn. On another
        // kind of layer the shape goes to a new layer; in a hidden or locked
        // folder that layer would be made and then stay empty.
        let shapes = (self.doc.editor.document().layer(self.doc.active_layer))
            .is_ok_and(|l| (l.linework.as_ref()).is_some_and(|w| w.kind == LineworkKind::Shape));
        let why = if shapes {
            self.doc
                .layer_edit_problem(self.doc.active_layer, false, false, false)
        } else {
            self.doc.new_layer_problem(self.doc.active_layer)
        };
        if let Some(why) = why {
            self.status = why.into();
            return;
        }
        self.doc.shape_seq += 1;
        self.doc.drag = Some(Drag::Shape(ShapeDrag {
            layer: self.doc.active_layer,
            from: c,
            to: c,
            rect: Rect::from_two_pos(c, c),
            kind: self.shape_kind,
            symmetry: self.stroke_symmetry(),
            hit,
            moving: m.ctrl || m.command,
            alt_click: m.alt,
            travelled: false,
            changed: false,
            key: 0x5348_0000_0000_0000 | self.doc.shape_seq,
        }));
    }

    pub fn drag_shape(&mut self, c: Pos2, m: Modifiers) -> bool {
        let Some(mut d) = self.doc.drag.take_shape_drag() else {
            return false;
        };
        d.travelled |= c.distance(d.from) * self.view.zoom > 3.0;
        if d.moving {
            let delta = c - d.to;
            if delta != Vec2::ZERO {
                d.changed |= self
                    .apply_merging(
                        Command::MovePenPaths {
                            layer: d.layer,
                            paths: vec![d.hit.unwrap()],
                            dx: f64::from(delta.x),
                            dy: f64::from(delta.y),
                        },
                        d.key,
                    )
                    .is_some();
            }
        } else {
            d.rect = shape_rect(d.from, c, m);
        }
        d.to = c;
        self.doc.drag = Some(Drag::Shape(d));
        true
    }

    pub fn shape_modifiers(&mut self, m: Modifiers) {
        if let Some(d) = self.doc.drag.shape_drag_mut()
            && !d.moving
        {
            d.rect = shape_rect(d.from, d.to, m);
        }
    }

    pub fn cancel_shape(&mut self) {
        if let Some(d) = self.doc.drag.take_shape_drag()
            && d.moving
            && d.changed
        {
            self.undo();
        }
    }

    pub fn finish_shape(&mut self) {
        let Some(d) = self.doc.drag.take_shape_drag() else {
            return;
        };
        if d.moving {
            return;
        }
        if d.alt_click
            && !d.travelled
            && let Some(path) = d.hit
        {
            self.apply(Command::DeletePenPaths {
                layer: d.layer,
                paths: vec![path],
            });
            return;
        }
        if d.rect.width() < 1.0 || d.rect.height() < 1.0 {
            return;
        }
        let mut layer = d.layer;
        let shape = self.doc.editor.document().layer(layer).is_ok_and(|l| {
            l.linework
                .as_ref()
                .is_some_and(|w| w.kind == LineworkKind::Shape)
        });
        if !shape {
            // the new layer and its first shape are one undo step
            let add = Command::AddShapeLayer {
                name: None,
                above: Some(layer),
                parent: None,
            };
            let Some(Outcome::LayerAdded { layer: added }) = self.apply_merging(add, d.key) else {
                return;
            };
            layer = added;
            self.set_active(layer, false);
        }
        self.note_color_used();
        let add = Command::AddFigure {
            layer,
            kind: d.kind,
            symmetry: d.symmetry,
            rect: [
                f64::from(d.rect.min.x),
                f64::from(d.rect.min.y),
                f64::from(d.rect.max.x),
                f64::from(d.rect.max.y),
            ],
            color: self.color,
        };
        self.apply_merging(add, d.key);
    }

    pub fn paint_shape(&self, painter: &egui::Painter, area: Rect) {
        let Some(d) = self.doc.drag.shape_drag() else {
            return;
        };
        if d.moving {
            return;
        }
        let r = d.rect;
        let points = match d.kind {
            FigureKind::Rectangle => vec![
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ],
            FigureKind::Triangle => vec![
                pos2(r.center().x, r.top()),
                r.right_bottom(),
                r.left_bottom(),
            ],
            FigureKind::Ellipse => (0..96)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 96.0;
                    r.center() + egui::vec2(a.cos() * r.width() / 2.0, a.sin() * r.height() / 2.0)
                })
                .collect(),
        };
        let symmetry = d.symmetry.map(sumi_core::linework::LineSymmetry::from);
        for copy in 0..symmetry.as_ref().map_or(1, |s| s.copies()) {
            let screen: Vec<_> = points
                .iter()
                .map(|p| {
                    let raw = [f64::from(p.x), f64::from(p.y)];
                    let [x, y] = symmetry.as_ref().map_or(raw, |s| s.transform(raw, copy));
                    self.view.to_screen(area, pos2(x as f32, y as f32))
                })
                .collect();
            for (width, color) in [(3., Color32::from_white_alpha(160)), (1., Color32::BLACK)] {
                painter.add(egui::Shape::closed_line(
                    screen.clone(),
                    Stroke::new(width, color),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn constrained_boxes_keep_direction_and_centre() {
        let from = pos2(100.0, 100.0);
        for to in [
            pos2(120.0, 110.0),
            pos2(80.0, 110.0),
            pos2(80.0, 90.0),
            pos2(120.0, 90.0),
        ] {
            let square = shape_rect(from, to, Modifiers::SHIFT);
            assert_eq!(square.size(), egui::vec2(20.0, 20.0));
            assert!(square.contains(from));
            assert!(square.contains(to));
            let centred = shape_rect(
                from,
                to,
                Modifiers {
                    shift: true,
                    alt: true,
                    ..Modifiers::NONE
                },
            );
            assert_eq!(centred.center(), from);
            assert_eq!(centred.size(), egui::vec2(40.0, 40.0));
        }
        let rect = shape_rect(from, pos2(120.0, 110.0), Modifiers::ALT);
        assert_eq!(rect.center(), from);
        assert_eq!(rect.size(), egui::vec2(40.0, 20.0));
    }
}
