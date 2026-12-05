//! Layer perspective ruler gestures, overlay and per-stroke axis selection.
use super::rulers::GuideDrag;
use super::*;
use crate::i18n::tr;
use crate::ui::{paint, theme, widgets};
use egui::{Id, Painter, pos2};
use std::sync::Arc;
use sumi_core::persgrid::{Axis, Line, Point, project};
use sumi_core::persruler::PerspectiveRuler;

const GREEN: Color32 = Color32::from_rgb(0, 160, 0);
const BLUE: Color32 = Color32::from_rgb(0, 96, 255);
const ORANGE: Color32 = Color32::from_rgb(255, 128, 0);
fn color(axis: Axis) -> Color32 {
    match axis {
        Axis::Green => GREEN,
        Axis::Blue => BLUE,
        Axis::Red => Color32::RED,
    }
}
fn point(p: Pos2) -> Point {
    [p.x.into(), p.y.into()]
}
fn pos([x, y]: Point) -> Pos2 {
    pos2(x as f32, y as f32)
}

#[derive(Default)]
pub(super) struct RulerState {
    sequence: u64,
    stroke: Option<RulerStroke>,
    pub(super) use_grid: bool,
}
struct RulerStroke {
    ruler: Arc<PerspectiveRuler>,
    origin: Point,
    line: Option<(Axis, Line)>,
    chosen: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Control(usize),
    Translate,
    Rotate,
}
#[derive(Clone, Debug)]
pub struct RulerDrag {
    layer: LayerId,
    original: Arc<PerspectiveRuler>,
    grip: Grip,
    from: Point,
    key: u64,
    changed: bool,
}

/// Clip an infinite line or ray before passing its endpoints to egui.
pub(super) fn clip(a: Pos2, b: Pos2, ray: bool, r: Rect) -> Option<[Pos2; 2]> {
    let d = b - a;
    if !d.is_finite() || d.length_sq() == 0. {
        return None;
    }
    let mut lo = if ray { 0. } else { f32::NEG_INFINITY };
    let mut hi = f32::INFINITY;
    for (v, step, min, max) in [
        (a.x, d.x, r.left(), r.right()),
        (a.y, d.y, r.top(), r.bottom()),
    ] {
        if step == 0. {
            if v < min || v > max {
                return None;
            }
        } else {
            let p = (min - v) / step;
            let q = (max - v) / step;
            lo = lo.max(p.min(q));
            hi = hi.min(p.max(q));
        }
    }
    (lo <= hi).then(|| [a + lo * d, a + hi * d])
}

impl App {
    pub(super) fn selected_perspective_ruler(&self) -> Option<&Arc<PerspectiveRuler>> {
        self.doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()?
            .pers
            .as_ref()
    }
    pub(super) fn ruler_editable(&self, id: LayerId, movement: bool) -> bool {
        if self.mcp_running() {
            return false;
        }
        let doc = self.doc.editor.document();
        let mut id = Some(id);
        while let Some(i) = id {
            let Ok(l) = doc.layer(i) else {
                return false;
            };
            let k = l.props.locks;
            if k.all || k.paint || (movement && k.position) {
                return false;
            }
            id = doc.location(i).ok().and_then(|loc| loc.parent);
        }
        true
    }
    /// The perspective ruler, grid and straight ruler use canvas context menus, as in SAI 2.
    pub(super) fn perspective_context(&mut self, response: &egui::Response, area: Rect) -> bool {
        use sumi_core::persgrid::RulerPlane;
        if self.mcp_running()
            || self.doc.ruler.ignore
            || self.selected_symmetry_ruler().is_some()
            || response.ctx.input(|i| i.key_down(egui::Key::Space))
        {
            return false;
        }
        let grid = self.selected_grid().is_some();
        let pers = self.selected_perspective_ruler().is_some();
        let straight = self.doc.ruler.visible
            && self.doc.ruler.kind == sumi_core::ruler::Kind::Straight
            && (response.context_menu_opened()
                || response
                    .hover_pos()
                    .is_some_and(|p| self.grab_guide(area, p).is_some()));
        if !grid && !pers && !straight {
            return false;
        }
        response.context_menu(|ui| {
            let mut picked = None;
            let mut item = |label: &str, enabled, act| {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    picked = Some(act);
                    ui.close();
                }
            };
            if pers {
                let enabled = self.ruler_editable(self.doc.active_layer, true);
                item(tr("重置透视尺"), enabled, Act::ResetPerspective);
            } else if grid {
                let enabled = self.grid_plane_target().is_some();
                for (plane, label) in [
                    (RulerPlane::GreenRed, tr("放置到透视尺的绿红轴平面")),
                    (RulerPlane::BlueRed, tr("放置到透视尺的蓝红轴平面")),
                    (RulerPlane::GreenBlue, tr("放置到透视尺的绿蓝轴平面")),
                ] {
                    item(label, enabled, Act::FitGridPlane(plane));
                }
            } else {
                for (axis, label) in [
                    (Axis::Green, tr("将旋转轴对准透视尺的绿消失点")),
                    (Axis::Blue, tr("将旋转轴对准透视尺的蓝消失点")),
                    (Axis::Red, tr("将旋转轴对准透视尺的红消失点")),
                ] {
                    item(
                        label,
                        self.ruler_alignment(axis).is_some(),
                        Act::AlignPivot(axis),
                    );
                }
            }
            if let Some(act) = picked {
                self.run_act(act, ui.ctx());
            }
        });
        true
    }

    fn default_perspective_ruler(&self, points: u32) -> PerspectiveRuler {
        let scale = self.doc.grids.pixels_per_point.max(f32::EPSILON);
        let center = self.canvas_area.center();
        // Snap the center to a pixel center in the view, then in canvas space, as in SAI 2.
        let screen_center = pos2(
            ((center.x * scale).floor() + 0.5) / scale,
            ((center.y * scale).floor() + 0.5) / scale,
        );
        let center =
            point(self.view.to_canvas(self.canvas_area, screen_center)).map(|x| x.floor() + 0.5);
        PerspectiveRuler::new(points, center, 200. / f64::from(self.view.zoom * scale))
    }

    pub(super) fn reset_perspective_ruler(&mut self) {
        if self.busy() || !self.ruler_editable(self.doc.active_layer, true) {
            return;
        }
        if let Some(original) = self.selected_symmetry_ruler() {
            let mut ruler = original.clone();
            let center = self.symmetry_view_center();
            let defaults = sumi_core::symmruler::SymmetryRuler::new(center);
            ruler.center = ruler.aligned_center(center);
            ruler.angle = defaults.angle;
            ruler.divisions = defaults.divisions;
            ruler.mirror = defaults.mirror;
            self.apply(Command::SetSymmetryRuler {
                layer: self.doc.active_layer,
                ruler,
            });
        } else if let Some(r) = self.selected_perspective_ruler() {
            let mut ruler = self.default_perspective_ruler(r.points);
            ruler.extra.clone_from(&r.extra);
            self.apply(Command::SetPerspectiveRuler {
                layer: self.doc.active_layer,
                ruler,
            });
        }
    }

    pub(super) fn ruler_alignment(&self, axis: Axis) -> Option<([f32; 2], f32)> {
        let r = self
            .doc
            .editor
            .document()
            .active_perspective_ruler()?
            .pers
            .as_ref()?;
        let [x, y, w] = r.vanishing(axis);
        // Align the straight ruler only to a finite axis of a multi-point ruler, as in SAI 2.
        (self.doc.ruler.visible
            && self.doc.ruler.kind == sumi_core::ruler::Kind::Straight
            && r.points >= if axis == Axis::Red { 3 } else { 2 }
            && w != 0.)
            .then_some(([x as f32, y as f32], r.angle as f32))
    }

    pub(super) fn new_perspective_ruler(&mut self, points: u32) {
        if self.busy() {
            return;
        }
        let r = self.default_perspective_ruler(points);
        let name = match points {
            1 => tr("一点透视尺"),
            2 => tr("二点透视尺"),
            _ => tr("三点透视尺"),
        };
        if let Some(Outcome::LayerAdded { layer }) = self.apply(Command::AddPerspectiveRulerLayer {
            name: Some(name.into()),
            above: Some(self.doc.active_layer),
            parent: None,
            points,
            ruler: Some(Box::new(r)),
        }) {
            self.set_active(layer, false);
        }
    }
    pub(super) fn paint_perspective_ruler(&self, p: &Painter, area: Rect) {
        let Some(l) = self.doc.editor.document().active_perspective_ruler() else {
            return;
        };
        let Some(r) = l.pers.as_ref() else {
            return;
        };
        let selected = l.id == self.doc.active_layer
            && !self.doc.ruler.ignore
            && self.ruler_editable(l.id, false);
        let drag = match self.doc.drag.guide_drag() {
            Some(GuideDrag::PerspectiveLayer(d)) => Some(d.grip),
            _ => None,
        };
        let grid = self.acting_grid().is_some();
        let strength = if selected {
            0.75
        } else if grid {
            0.0625
        } else {
            0.25
        };
        let pixel = 1. / p.ctx().pixels_per_point();
        let screen = |a| self.view.to_screen(area, pos(a));
        for line in r.lines() {
            if let Some(seg) = clip(screen(line.a), screen(line.b), line.ray, area) {
                let col = if line.axis.is_none()
                    && matches!(drag, Some(Grip::Translate | Grip::Rotate))
                {
                    ORANGE
                } else {
                    line.axis.map_or(Color32::BLACK, color)
                };
                p.line_segment(seg, Stroke::new(pixel, col.gamma_multiply(strength)));
            }
        }
        if selected && r.points > 1 {
            for (i, anchor, col) in [
                (0, 2, GREEN),
                (1, 2, BLUE),
                (3, 0, Color32::RED),
                (4, 1, Color32::RED),
            ] {
                if r.handle_visible(i) {
                    let (a, b) = (r.controls[i], r.controls[anchor]);
                    p.line_segment(
                        [screen(r.to_canvas(a)), screen(r.to_canvas(b))],
                        Stroke::new(2. * pixel, col.gamma_multiply(strength)),
                    );
                }
            }
            for (i, local) in r
                .controls
                .iter()
                .enumerate()
                .filter(|(i, _)| r.handle_visible(*i))
            {
                let c = screen(r.to_canvas(*local));
                let col = if drag == Some(Grip::Control(i)) {
                    ORANGE
                } else {
                    [
                        GREEN,
                        BLUE,
                        Color32::from_rgb(0, 160, 255),
                        Color32::RED,
                        Color32::RED,
                    ][i]
                };
                p.circle_filled(c, 4.5 * self.metrics.scale, col.gamma_multiply(strength));
            }
        }
        // Dynamic guides follow the pointer and show disabled axes in grey, as in SAI 2.
        if !grid
            && !self.doc.ruler.active()
            && !self.doc.ruler.ignore
            && drag.is_none()
            && let Some(cursor) = p.ctx().pointer_hover_pos().filter(|c| area.contains(*c))
        {
            let origin = point(self.view.to_canvas(area, cursor));
            for (i, axis) in [Axis::Green, Axis::Blue, Axis::Red].into_iter().enumerate() {
                let [x, y, w] = r.vanishing(axis);
                let target = if w == 0. {
                    [origin[0] + x, origin[1] + y]
                } else {
                    [x, y]
                };
                if self.doc.drag.stroke().is_some()
                    && let Some(st) = &self.doc.pers_rulers.stroke
                    && st.line.is_some_and(|(locked, _)| locked == axis)
                {
                    continue;
                }
                if let Some(seg) = clip(screen(target), cursor, w != 0., area) {
                    let col = if r.detect[0] & (1 << i) != 0 {
                        color(axis)
                    } else {
                        Color32::from_gray(192)
                    };
                    p.line_segment(seg, Stroke::new(pixel, col.gamma_multiply(0.375)));
                }
            }
        }
    }
    pub(super) fn grab_perspective_ruler(&mut self, area: Rect, at: Pos2, rotate: bool) {
        if self.doc.ruler.ignore || !self.ruler_editable(self.doc.active_layer, true) {
            return;
        }
        let Some(l) = self
            .doc
            .editor
            .document()
            .active_perspective_ruler()
            .filter(|l| l.id == self.doc.active_layer)
        else {
            return;
        };
        let Some(r) = l.pers.clone() else {
            return;
        };
        let from = point(self.view.to_canvas(area, at));
        let radius = 16. * self.metrics.scale;
        let control = (!rotate)
            .then(|| {
                r.controls
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| r.handle_visible(*i) && (*i < 3 || !r.fixed[2]))
                    .map(|(i, p)| {
                        (
                            i,
                            self.view.to_screen(area, pos(r.to_canvas(*p))).distance(at),
                        )
                    })
                    .filter(|(_, d)| *d < radius)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
            })
            .flatten();
        let grip = if let Some((i, _)) = control {
            Grip::Control(i)
        } else {
            let hit = [[1., 0.], [0., 1.]].into_iter().any(|axis| {
                let foot = project((r.offset, r.to_canvas(axis)), from);
                self.view.to_screen(area, pos(foot)).distance(at) < radius
            });
            if !hit {
                return;
            }
            if rotate {
                Grip::Rotate
            } else {
                Grip::Translate
            }
        };
        self.doc.pers_rulers.sequence += 1;
        self.doc.drag = Some(Drag::Guide(GuideDrag::PerspectiveLayer(Box::new(
            RulerDrag {
                layer: l.id,
                original: r,
                grip,
                from,
                key: 0x5052_0000_0000_0000 | self.doc.pers_rulers.sequence,
                changed: false,
            },
        ))));
    }
    pub(super) fn drag_perspective_ruler(&mut self, at: Pos2, shift: bool) -> bool {
        if !matches!(
            self.doc.drag.guide_drag(),
            Some(GuideDrag::PerspectiveLayer(_))
        ) {
            return false;
        }
        let Some(GuideDrag::PerspectiveLayer(mut d)) = self.doc.drag.take_guide_drag() else {
            unreachable!()
        };
        if self.ruler_editable(d.layer, true) {
            let now = point(at);
            let delta = [now[0] - d.from[0], now[1] - d.from[1]];
            let next = match d.grip {
                Grip::Control(i) => {
                    let p = d.original.to_canvas(d.original.controls[i]);
                    d.original
                        .with_control(i, [p[0] + delta[0], p[1] + delta[1]])
                }
                Grip::Translate => Some(d.original.translated(delta, shift)),
                Grip::Rotate => Some(d.original.rotated(d.from, now, shift)),
            };
            if let Some(ruler) = next
                && self.selected_perspective_ruler().map(AsRef::as_ref) != Some(&ruler)
            {
                d.changed |= self
                    .apply_merging(
                        Command::SetPerspectiveRuler {
                            layer: d.layer,
                            ruler,
                        },
                        d.key,
                    )
                    .is_some();
            }
        }
        self.doc.drag = Some(Drag::Guide(GuideDrag::PerspectiveLayer(d)));
        true
    }
    pub(super) fn cancel_perspective_drag(&mut self) {
        if !self.mcp_running()
            && matches!(
                self.doc.drag.guide_drag(),
                Some(GuideDrag::PerspectiveLayer(_))
            )
            && let Some(GuideDrag::PerspectiveLayer(d)) = self.doc.drag.take_guide_drag()
            && d.changed
        {
            self.undo();
        }
    }
    pub(super) fn perspective_ruler_options(&mut self, ui: &mut egui::Ui, area: Rect) -> f32 {
        let Some(r) = self.selected_perspective_ruler().cloned() else {
            return area.top();
        };
        let mut next = (*r).clone();
        let m = self.metrics;
        let x = area.left() + 6. * m.scale;
        let mut y = area.top() + 4. * m.scale;
        let enabled = !self.busy() && self.ruler_editable(self.doc.active_layer, false);
        for (locks, label) in [(false, tr("检测消失点")), (true, tr("固定消失点"))] {
            paint::text_at(
                ui.painter(),
                x,
                y + m.font * 0.5,
                label,
                m.font,
                theme::TEXT,
            );
            y += 24. * m.scale;
            for (i, name) in [tr("绿"), tr("蓝"), tr("红")].into_iter().enumerate() {
                let on = if locks {
                    r.fixed[i]
                } else {
                    r.detect[0] & (1 << i) != 0
                };
                let response = widgets::check_box(
                    ui,
                    pos2(x + i as f32 * (area.width() - 12. * m.scale) / 3., y),
                    name,
                    on,
                    enabled && (!locks || r.lock_available(i)),
                    Id::unique(("pers-options", locks, i)),
                    &m,
                )
                .0;
                if response.clicked() {
                    if locks {
                        next.toggle_lock(i);
                    } else {
                        next.toggle_detection(i, false);
                    }
                }
                if !locks && response.secondary_clicked() {
                    next.toggle_detection(i, true);
                }
            }
            y += 27. * m.scale;
        }
        if next != *r {
            self.apply(Command::SetPerspectiveRuler {
                layer: self.doc.active_layer,
                ruler: next,
            });
        }
        y
    }
    pub(super) fn snap_to_perspective_ruler(&mut self, p: StrokePoint, first: bool) -> StrokePoint {
        let raw = [f64::from(p.x), f64::from(p.y)];
        if first {
            self.doc.pers_rulers.stroke = self
                .doc
                .editor
                .document()
                .active_perspective_ruler()
                .and_then(|l| l.pers.clone())
                .filter(|r| r.detect[0] & 7 != 0)
                .map(|ruler| RulerStroke {
                    ruler,
                    origin: raw,
                    line: None,
                    chosen: false,
                });
        }
        let Some(st) = self.doc.pers_rulers.stroke.as_mut() else {
            return p;
        };
        // Sumi follows the grid input path: measure ten physical screen pixels from pen-down.
        if !st.chosen
            && (raw[0] - st.origin[0]).hypot(raw[1] - st.origin[1])
                * f64::from(self.view.zoom * self.doc.grids.pixels_per_point)
                >= 10.
        {
            st.line = st.ruler.lock_axis(st.origin, raw);
            st.chosen = true;
        }
        let [x, y] = if !st.chosen {
            st.origin
        } else {
            st.line.map_or(raw, |(_, line)| project(line, raw))
        };
        StrokePoint {
            x: x as f32,
            y: y as f32,
            ..p
        }
    }
}
pub(crate) fn paint_thumbnail(p: &Painter, r: Rect) {
    let r = r.shrink(4.);
    for f in [0., 0.5, 1.] {
        let tip = pos2(r.left() + r.width() * f, r.bottom());
        p.line_segment([r.left_top(), tip], Stroke::new(1., GREEN));
        p.line_segment([r.right_top(), tip], Stroke::new(1., BLUE));
    }
}
