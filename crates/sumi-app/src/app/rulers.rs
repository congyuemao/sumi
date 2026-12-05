//! Ordinary ruler snapping and display. The canvas also draws the active
//! symmetry ruler layer through the overlay in app/symmruler.rs.
//!
//! Drawing ported from GrazySAI (`crates/paint-app/src/main.rs`,
//! `draw_ruler`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping);
//! see THIRD-PARTY-NOTICES.md. Its colors were measured on SAI: on white the
//! band is (164, 230, 220) and its edge (210, 243, 238).
//!

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, Vec2};
use sumi_core::StrokePoint;
use sumi_core::ruler::{self, Grip, Kind};

use super::{App, Drag, DragSlot};

/// What a Ctrl+drag on the canvas has taken hold of.
#[derive(Clone, Debug)]
pub enum GuideDrag {
    Ruler(Grip, [f32; 2]),
    PerspectiveLayer(Box<super::persruler::RulerDrag>),
    SymmetryLayer(super::symmruler::SymmetryDrag),
}

impl App {
    /// The middle of the view and its smaller side, in canvas pixels.
    fn view_frame(&self) -> ([f32; 2], f32) {
        let area = self.canvas_area;
        let c = self.view.to_canvas(area, area.center());
        (
            [c.x, c.y],
            area.width().min(area.height()).max(100.0) / self.view.zoom,
        )
    }

    pub fn toggle_ruler(&mut self) {
        self.doc.ruler.visible = !self.doc.ruler.visible;
        if self.doc.ruler.visible && !self.doc.ruler.placed {
            self.reset_ruler();
        }
    }

    pub fn set_ruler_kind(&mut self, kind: Kind) {
        let changed = self.doc.ruler.kind != kind;
        self.doc.ruler.kind = kind;
        if !self.doc.ruler.placed {
            self.reset_ruler();
        } else if changed && kind == Kind::Radial {
            self.doc.ruler.radial_center = self.view_frame().0;
        }
        self.doc.ruler.visible = true;
    }

    pub fn reset_ruler(&mut self) {
        let (c, min) = self.view_frame();
        self.doc.ruler.reset(c, min);
    }

    /// A stroke point moved onto the ruler (before the stabilizer, as in
    /// SAI). `first` is the stroke's first point: rulers that start from the
    /// stroke (parallel, concentric, radial) take it as origin.
    pub(super) fn snap_to_ruler(&mut self, p: StrokePoint, first: bool) -> StrokePoint {
        // Classic and symmetry rulers suppress both perspective guides, as in SAI 2.
        // When perspective snapping is available, the active grid takes priority for the stroke.
        if !self.doc.ruler.active() {
            // Temporarily disabling symmetry keeps grid and perspective ruler snapping off.
            if self.doc.ruler.ignore || self.doc.editor.document().active_symmetry_ruler().is_some()
            {
                return p;
            }
            if first {
                self.doc.pers_rulers.use_grid = self.acting_grid().is_some();
            }
            if self.doc.pers_rulers.use_grid {
                return self.snap_to_grid(p, first).unwrap_or(p);
            }
            return self.snap_to_perspective_ruler(p, first);
        }
        let [x, y] = if self.doc.ruler.starts_from_stroke() {
            self.doc.ruler.snap_from([p.x, p.y], first)
        } else {
            self.doc.ruler.snap([p.x, p.y])
        };
        StrokePoint { x, y, ..p }
    }

    /// Hit-test the ordinary ruler in canvas coordinates.
    pub(super) fn grab_guide(&self, area: Rect, pos: Pos2) -> Option<GuideDrag> {
        let c = self.view.to_canvas(area, pos);
        let zoom = self.view.zoom;
        if self.doc.ruler.ignore {
            return None; // SAI: a temporarily disabled ruler cannot be edited
        }
        self.doc
            .ruler
            .hit([c.x, c.y], zoom)
            .map(|g| GuideDrag::Ruler(g, [c.x, c.y]))
    }

    /// Follow a Ctrl+drag that holds a guide.
    pub(super) fn drag_guide(&mut self, area: Rect, pos: Pos2) {
        let c = self.view.to_canvas(area, pos);
        let now = [c.x, c.y];
        if let Some(GuideDrag::Ruler(g, last)) = self.doc.drag.guide_drag().cloned()
            && now != last
        {
            self.doc.ruler.drag(g, last, now);
            self.doc.drag = Some(Drag::Guide(GuideDrag::Ruler(g, now)));
        }
    }

    /// The rulers and the symmetry guides over the canvas. `ctrl`: Ctrl is
    /// held (the ellipse shows its frame and handles).
    pub(super) fn paint_guides(&self, painter: &Painter, area: Rect, ctrl: bool) {
        let s = |p: [f32; 2]| self.view.to_screen(area, Pos2::new(p[0], p[1]));
        let to_canvas = |p: Pos2| {
            let c = self.view.to_canvas(area, p);
            [c.x, c.y]
        };
        let hover = painter
            .ctx()
            .input(|i| i.pointer.hover_pos())
            .filter(|m| area.contains(*m));
        self.paint_symmetry_ruler(painter, area, ctrl);
        paint_ruler(
            painter,
            &self.doc.ruler,
            &s,
            &to_canvas,
            hover,
            self.view.zoom,
            ctrl,
        );
    }
}

fn paint_ruler(
    painter: &Painter,
    r: &ruler::Ruler,
    s: &dyn Fn([f32; 2]) -> Pos2,
    to_canvas: &dyn Fn(Pos2) -> [f32; 2],
    hover: Option<Pos2>,
    zoom: f32,
    ctrl: bool,
) {
    if !r.visible || !r.placed {
        return;
    }
    // premultiplied, as egui blends them
    let (band, edge) = if r.ignore {
        (
            Color32::from_rgba_premultiplied(12, 45, 40, 60),
            Color32::from_rgba_premultiplied(6, 22, 20, 30),
        )
    } else {
        (
            Color32::from_rgba_premultiplied(24, 90, 80, 115),
            Color32::from_rgba_premultiplied(10, 43, 38, 55),
        )
    };
    let ink = Color32::from_rgb(40, 190, 165);
    let cross = |c: Pos2| {
        for d in [Vec2::new(8.0, 0.0), Vec2::new(0.0, 8.0)] {
            painter.line_segment([c - d, c + d], Stroke::new(1.0, ink));
        }
    };
    let alpha = if r.ignore { 0.4 } else { 1.0 };
    let guide = Color32::from_rgba_premultiplied(30, 120, 105, 160).gamma_multiply(alpha);
    let far = painter.clip_rect().size().length() * 2.0;
    // the line the stroke will follow, through the pointer
    match r.kind {
        Kind::Parallel | Kind::Radial => {
            if let Some(m) = hover {
                let mc = to_canvas(m);
                let to = if r.kind == Kind::Parallel {
                    [mc[0] + r.angle.cos() * 10.0, mc[1] + r.angle.sin() * 10.0]
                } else {
                    r.radial_center
                };
                let d = (s(to) - m).normalized();
                painter.line_segment([m - d * far, m + d * far], Stroke::new(1.0, guide));
            }
        }
        Kind::Concentric => {
            if let Some(m) = hover {
                let k = r.ellipse_scale(to_canvas(m));
                let (sn, cs) = r.tilt.sin_cos();
                let pts: Vec<Pos2> = (0..96)
                    .map(|i| {
                        let (st, ct) = (i as f32 / 96.0 * std::f32::consts::TAU).sin_cos();
                        let l = [r.rx * k * ct, r.ry * k * st];
                        s([
                            r.center[0] + cs * l[0] - sn * l[1],
                            r.center[1] + sn * l[0] + cs * l[1],
                        ])
                    })
                    .collect();
                painter.add(egui::Shape::closed_line(pts, Stroke::new(1.0, guide)));
            }
        }
        _ => {}
    }
    match r.kind {
        Kind::Radial => {
            let c = s(r.radial_center);
            let faint = Color32::from_rgba_premultiplied(16, 60, 54, 60);
            for k in 0..36 {
                let t = k as f32 / 36.0 * std::f32::consts::TAU;
                painter.line_segment([c, c + Vec2::angled(t) * far], Stroke::new(1.0, faint));
            }
            painter.circle_filled(c, 4.0, ink);
            painter.circle_stroke(c, 8.0, Stroke::new(1.5, ink));
        }
        Kind::Straight | Kind::Parallel => {
            let (sn, cs) = r.angle.sin_cos();
            let a = s(r.pivot);
            let b = s([r.pivot[0] + cs * 100.0, r.pivot[1] + sn * 100.0]);
            let n0 = s([r.pivot[0] - sn * 100.0, r.pivot[1] + cs * 100.0]);
            let dir = (b - a).normalized();
            let nrm = (n0 - a).normalized();
            let far = painter.clip_rect().size().length();
            let quad = |d0: f32, d1: f32, col: Color32| {
                let pts = vec![
                    a - dir * far + nrm * d0,
                    a + dir * far + nrm * d0,
                    a + dir * far + nrm * d1,
                    a - dir * far + nrm * d1,
                ];
                painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
            };
            quad(0.0, 8.0, edge);
            quad(8.0, ruler::BAND, band);
            cross(a);
            if r.lock_pivot {
                painter.circle_stroke(a, 5.0, Stroke::new(1.0, ink));
            }
        }
        Kind::Ellipse | Kind::Concentric => {
            let inset = ruler::RING / 2.0 / zoom;
            let (sn, cs) = r.tilt.sin_cos();
            let pts: Vec<Pos2> = (0..96)
                .map(|i| {
                    let t = i as f32 / 96.0 * std::f32::consts::TAU;
                    let (st, ct) = t.sin_cos();
                    let l = [(r.rx - inset).max(0.0) * ct, (r.ry - inset).max(0.0) * st];
                    s([
                        r.center[0] + cs * l[0] - sn * l[1],
                        r.center[1] + sn * l[0] + cs * l[1],
                    ])
                })
                .collect();
            painter.add(egui::Shape::closed_line(
                pts,
                Stroke::new(ruler::RING, band),
            ));
            let c = s(r.center);
            cross(c);
            if ctrl {
                let corner = |x: f32, y: f32| {
                    s([r.center[0] + cs * x - sn * y, r.center[1] + sn * x + cs * y])
                };
                let box_pts = [
                    corner(-r.rx, -r.ry),
                    corner(r.rx, -r.ry),
                    corner(r.rx, r.ry),
                    corner(-r.rx, r.ry),
                ];
                painter.add(egui::Shape::closed_line(
                    box_pts.to_vec(),
                    Stroke::new(1.0, ink),
                ));
                for p in box_pts {
                    painter.circle_filled(p, 3.5, ink);
                }
                painter.rect_filled(
                    Rect::from_center_size(c, Vec2::splat(7.0)),
                    0.0,
                    Color32::from_rgb(240, 150, 40),
                );
            }
        }
    }
}
