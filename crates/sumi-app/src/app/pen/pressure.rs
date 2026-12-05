use eframe::egui::{self, Modifiers, Pos2};
use sumi_core::Command;
use sumi_core::linework::{self, Linework, PressureEdit};

use super::{App, Drag, PressureTarget};

impl App {
    fn selected_pressure_marks<'a>(
        &mut self,
        w: &'a Linework,
        target: PressureTarget,
    ) -> Vec<(PressureTarget, &'a linework::PressurePoint)> {
        let selection = &mut self.pen.gestures.pressure_selection;
        if !selection.contains(&target) {
            selection.clear();
            if target.point.is_some() {
                selection.push(target);
            }
        }
        selection
            .iter()
            .filter_map(|&item| {
                let (si, pi) = w.find_path(item.path)?;
                let n = w.shapes[si].paths[pi]
                    .points
                    .iter()
                    .find(|n| n.id == item.node)?;
                let q = n.pressure.iter().find(|q| Some(q.id) == item.point)?;
                Some((item, q))
            })
            .collect()
    }

    pub(super) fn pressure_press(
        &mut self,
        w: &Linework,
        canvas: Pos2,
        screen: Pos2,
        mods: Modifiers,
    ) -> bool {
        let at = [f64::from(canvas.x), f64::from(canvas.y)];
        // Use SAI 2's hit radii of 9 for knots and 8 for curves, scaled to canvas units.
        let unit = f64::from(self.metrics.scale / self.view.zoom);
        let channel = self.pen.pressure_channel;
        let ctrl = mods.command || mods.ctrl;
        let mut hit = None;
        let mut distance = 9.0 * unit;
        for shape in w.shapes.iter().rev() {
            for p in shape.paths.iter().rev() {
                if !linework::near_box(p, at, distance) {
                    continue;
                }
                for (i, q, xy) in p.pressure_handles() {
                    let d = (xy[0] - at[0]).hypot(xy[1] - at[1]);
                    if d < distance {
                        distance = d;
                        hit = Some((p, i, Some(q)));
                    }
                }
                for (i, n) in p.points.iter().enumerate() {
                    let d =
                        (n.point[0] + p.offset[0] - at[0]).hypot(n.point[1] + p.offset[1] - at[1]);
                    if d < distance {
                        distance = d;
                        hit = Some((p, i, None));
                    }
                }
            }
        }
        let layer = self.doc.active_layer;
        let key = self.pen_key();
        let targets = if let Some((p, i, mark)) = hit {
            let n = &p.points[i];
            let target = PressureTarget {
                layer,
                path: p.id,
                node: n.id,
                point: mark.map(|q| q.id),
            };
            let marks = self.selected_pressure_marks(w, target);
            if mark.is_some() {
                // The shared CP operations are labeled Ctrl (move) and Alt (delete).
                // Their pressure-mark modifier table itself is unconfirmed.
                if mods.alt && !ctrl {
                    let changes = marks
                        .into_iter()
                        .map(|(t, q)| t.change(PressureEdit::Delete { point: q.id }))
                        .collect();
                    self.apply(Command::EditPenPressure { layer, changes });
                    self.pen.gestures.pressure_selection.clear();
                    return true;
                }
                if ctrl && !mods.alt {
                    let next = &p.points[(i + 1) % p.points.len()];
                    let chord = egui::vec2(
                        (next.point[0] - n.point[0]) as f32,
                        (next.point[1] - n.point[1]) as f32,
                    );
                    self.pen.gestures.drag = Some(Drag::SlidePressure {
                        layer,
                        targets: marks.into_iter().map(|(t, q)| (t, q.id, q.pos)).collect(),
                        from: canvas,
                        chord,
                        last_delta: 0.0,
                        key,
                    });
                    return true;
                }
            }
            if ctrl || mods.alt {
                return false;
            }
            if mark.is_some() {
                marks
                    .into_iter()
                    .map(|(t, q)| (t, channel.value(q.weight, q.second)))
                    .collect()
            } else {
                vec![(target, channel.value(n.weight, n.second))]
            }
        } else {
            if ctrl || mods.alt {
                return false;
            }
            let mut segment = None;
            'shapes: for s in w.shapes.iter().rev() {
                for p in s.paths.iter().rev() {
                    if !linework::near_box(p, at, 8.0 * unit) {
                        continue;
                    }
                    let nodes = linework::abs_nodes(p);
                    if let Some((d, i, t)) = linework::curve::nearest(&nodes, p.closed, at)
                        && d < 8.0 * unit
                        && let Some(cubic) = linework::curve::segments(&nodes, p.closed).get(i)
                        && let Some(f) = linework::curve::arc_fraction(cubic, t)
                    {
                        segment = Some((p.id, p.points[i].id, f));
                        break 'shapes;
                    }
                }
            }
            let Some((path, node, at)) = segment else {
                return false;
            };
            let mut target = PressureTarget {
                layer,
                path,
                node,
                point: None,
            };
            self.apply_merging(target.command(PressureEdit::Insert { at }), key);
            let Some(work) = self.pen_layer() else {
                return false;
            };
            let Some((si, pi)) = work.find_path(path) else {
                return false;
            };
            let Some(mark) = work.shapes[si].paths[pi]
                .points
                .iter()
                .find(|n| n.id == node)
                .and_then(|n| n.pressure.iter().find(|q| q.pos == at))
            else {
                return false;
            };
            target.point = Some(mark.id);
            self.pen.gestures.pressure_selection = vec![target];
            vec![(target, channel.value(mark.weight, mark.second))]
        };
        self.pen.gestures.drag = Some(Drag::Pressure {
            layer,
            targets,
            channel,
            start_x: screen.x,
            last_delta: 0.0,
            key,
        });
        true
    }
}
