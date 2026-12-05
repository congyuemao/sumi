//! Canvas editing and display of the document's active symmetry ruler.
use super::rulers::GuideDrag;
use super::*;
use crate::i18n::tr;
use egui::{Painter, pos2};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};
use std::sync::Arc;
use sumi_core::symmruler::SymmetryRuler;

#[derive(Clone, Debug)]
pub struct SymmetryDrag {
    layer: LayerId,
    original: Arc<SymmetryRuler>,
    start: Pos2,
    rotate: bool,
    key: u64,
    changed: bool,
}

fn center(r: &SymmetryRuler) -> Pos2 {
    pos2(r.center[0] as f32, r.center[1] as f32)
}

// The first symmetry ray points along the negative local y axis, as in SAI 2.
fn spokes(r: &SymmetryRuler) -> impl Iterator<Item = Vec2> + '_ {
    let count = if r.divisions <= 2 { 1 } else { r.divisions };
    (0..count).map(move |k| {
        Vec2::angled((r.angle - FRAC_PI_2 + TAU * f64::from(k) / f64::from(count)) as f32)
    })
}

impl App {
    pub(super) fn symmetry_view_center(&self) -> [f64; 2] {
        let scale = self.doc.grids.pixels_per_point.max(f32::EPSILON);
        let c = self.canvas_area.center();
        let view_center = pos2(
            ((c.x * scale).floor() + 0.5) / scale,
            ((c.y * scale).floor() + 0.5) / scale,
        );
        let p = self.view.to_canvas(self.canvas_area, view_center);
        [p.x.into(), p.y.into()]
    }

    pub fn new_symmetry_ruler(&mut self) {
        if self.busy() {
            return;
        }
        let ruler = SymmetryRuler::new(self.symmetry_view_center());
        if let Some(Outcome::LayerAdded { layer }) = self.apply(Command::AddSymmetryRulerLayer {
            name: Some(tr("对称尺").into()),
            above: Some(self.doc.active_layer),
            parent: None,
            ruler: Some(Box::new(ruler)),
        }) {
            self.set_active(layer, false);
        }
    }

    pub fn stroke_symmetry(&self) -> Option<Symmetry> {
        if self.ignore_symmetry {
            return None;
        }
        Some(
            self.doc
                .editor
                .document()
                .active_symmetry_ruler()?
                .symm
                .as_ref()?
                .symmetry(),
        )
    }

    pub(super) fn selected_symmetry_ruler(&self) -> Option<&SymmetryRuler> {
        self.doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()?
            .symm
            .as_deref()
    }

    pub(super) fn paint_symmetry_ruler(&self, p: &Painter, area: Rect, ctrl: bool) {
        let Some(layer) = self.doc.editor.document().active_symmetry_ruler() else {
            return;
        };
        let Some(r) = layer.symm.as_deref() else {
            return;
        };
        let selected = layer.id == self.doc.active_layer;
        let dragging = matches!(
            self.doc.drag.guide_drag(),
            Some(GuideDrag::SymmetryLayer(_))
        );
        let editable =
            !self.ignore_symmetry && (selected || ctrl) && self.ruler_editable(layer.id, false);
        let ink = if dragging {
            Color32::from_rgb(255, 128, 0)
        } else {
            Color32::BLACK
        };
        let stroke = Stroke::new(
            1. / p.ctx().pixels_per_point(),
            ink.gamma_multiply(if editable { 0.75 } else { 0.125 }),
        );
        let c = center(r);
        let screen = |a| self.view.to_screen(area, a);
        for direction in spokes(r) {
            if let Some(points) = super::persruler::clip(
                screen(c),
                screen(c + direction * 64.),
                r.divisions > 2,
                area,
            ) {
                p.line_segment(points, stroke);
            }
        }
        if r.divisions == 2 {
            let d = Vec2::angled(r.angle as f32) * 8.;
            p.line_segment([screen(c - d), screen(c + d)], stroke);
        }
    }

    pub(super) fn grab_symmetry_ruler(&mut self, area: Rect, pos: Pos2, m: Modifiers) -> bool {
        let Some(layer) = self.doc.editor.document().active_symmetry_ruler() else {
            return false;
        };
        let selected = layer.id == self.doc.active_layer;
        // Ctrl drags move the ruler, and Alt drags rotate it.
        let ctrl = m.command || m.ctrl;
        if ctrl == m.alt || self.ignore_symmetry || !self.ruler_editable(layer.id, true) {
            return false;
        }
        let Some(r) = layer.symm.clone() else {
            return false;
        };
        let p = self.view.to_canvas(area, pos);
        let v = p - center(&r);
        let radius = 16. * self.metrics.scale / self.view.zoom;
        let on_axis = spokes(&r).any(|d| {
            (r.divisions <= 2 || d.dot(v) >= 0.) && (v.x * d.y - v.y * d.x).abs() <= radius
        });
        if !on_axis {
            return selected;
        }
        let rotate = m.alt;
        self.symm_sequence += 1;
        self.doc.drag = Some(Drag::Guide(GuideDrag::SymmetryLayer(SymmetryDrag {
            layer: layer.id,
            original: r,
            start: p,
            rotate,
            key: 0x5359_0000_0000_0000 | self.symm_sequence,
            changed: false,
        })));
        true
    }

    pub(super) fn drag_symmetry_ruler(&mut self, p: Pos2, shift: bool) -> bool {
        if !matches!(
            self.doc.drag.guide_drag(),
            Some(GuideDrag::SymmetryLayer(_))
        ) {
            return false;
        }
        let Some(GuideDrag::SymmetryLayer(mut d)) = self.doc.drag.take_guide_drag() else {
            unreachable!()
        };
        if self.ruler_editable(d.layer, true) && !self.ignore_symmetry {
            let mut r = (*d.original).clone();
            if d.rotate {
                let c = center(&r);
                let start = d.start - c;
                let end = p - c;
                if p != d.start && end.length_sq() > 0. && start.length_sq() > 0. {
                    r.angle += f64::from(end.angle() - start.angle());
                    if shift {
                        r.angle = (r.angle / FRAC_PI_4).round() * FRAC_PI_4;
                    }
                    r.angle = r.angle.rem_euclid(TAU);
                }
            } else {
                let mut dx = f64::from(p.x - d.start.x).round_ties_even();
                let mut dy = f64::from(p.y - d.start.y).round_ties_even();
                if shift {
                    if dx.abs() < dy.abs() {
                        dx = 0.;
                    } else {
                        dy = 0.;
                    }
                }
                r.center = r.aligned_center([r.center[0] + dx, r.center[1] + dy]);
            }
            if self
                .doc
                .editor
                .document()
                .layer(d.layer)
                .ok()
                .and_then(|l| l.symm.as_deref())
                != Some(&r)
            {
                d.changed |= self
                    .apply_merging(
                        Command::SetSymmetryRuler {
                            layer: d.layer,
                            ruler: r,
                        },
                        d.key,
                    )
                    .is_some();
            }
        }
        self.doc.drag = Some(Drag::Guide(GuideDrag::SymmetryLayer(d)));
        true
    }

    pub(super) fn cancel_symmetry_drag(&mut self) {
        if matches!(
            self.doc.drag.guide_drag(),
            Some(GuideDrag::SymmetryLayer(_))
        ) && !self.mcp_running()
            && let Some(GuideDrag::SymmetryLayer(d)) = self.doc.drag.take_guide_drag()
            && d.changed
        {
            self.undo();
        }
    }

    pub(super) fn symmetry_context(&mut self, response: &egui::Response) {
        let Some(layer) = self
            .doc
            .editor
            .document()
            .active_symmetry_ruler()
            .filter(|l| l.id == self.doc.active_layer)
        else {
            return;
        };
        let Some(original) = layer.symm.clone() else {
            return;
        };
        if self.ignore_symmetry || !self.ruler_editable(layer.id, true) {
            return;
        }
        let id = layer.id;
        response.context_menu(|ui| {
            for (boundary, label) in [
                (false, tr("将对称尺中心对齐到像素中心")),
                (true, tr("将对称尺中心对齐到像素边界")),
            ] {
                if ui
                    .selectable_label(original.pixel_boundary == boundary, label)
                    .clicked()
                {
                    if original.pixel_boundary != boundary {
                        let mut r = (*original).clone();
                        r.pixel_boundary = boundary;
                        r.center = r
                            .center
                            .map(|v| if boundary { v.floor() } else { v.floor() + 0.5 });
                        self.apply(Command::SetSymmetryRuler {
                            layer: id,
                            ruler: r,
                        });
                    }
                    ui.close();
                }
            }
            // SAI 2 uses the perspective ruler's reset label here as well.
            if ui.button(tr("重置透视尺")).clicked() {
                self.reset_perspective_ruler();
                ui.close();
            }
        });
    }
}

/// Original pixel thumbnail for a symmetry ruler.
pub(crate) fn paint_thumbnail(p: &Painter, rect: Rect) {
    const ICON: [&str; 9] = [
        "....#....",
        "....#....",
        ".#..#..#.",
        ".##.#.##.",
        ".#..#..#.",
        ".##.#.##.",
        ".#..#..#.",
        "....#....",
        "....#....",
    ];
    let px = (rect.width().min(rect.height()) / 11.).floor().max(1.);
    let origin = rect.center() - Vec2::splat(4.5 * px);
    for (y, row) in ICON.iter().enumerate() {
        for (x, bit) in row.bytes().enumerate() {
            if bit == b'#' {
                p.rect_filled(
                    Rect::from_min_size(
                        origin + egui::vec2(x as f32 * px, y as f32 * px),
                        Vec2::splat(px),
                    ),
                    0.,
                    Color32::from_rgb(63, 76, 93),
                );
            }
        }
    }
}
