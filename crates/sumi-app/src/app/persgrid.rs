//! Perspective grid overlays, editing and simplified stroke constraints.

use super::*;
use crate::i18n::tr;
use crate::ui::{paint, theme, widgets};
use egui::{Id, Painter, pos2};
use sumi_core::persgrid::{Axis, Line, PerspectiveGrid, Point, project};

#[derive(Default)]
pub(super) struct GridState {
    stroke: Option<GridStroke>,
    sequence: u64,
    pub pixels_per_point: f32,
}

pub(super) struct GridDrag {
    layer: LayerId,
    original: PerspectiveGrid,
    from: Point,
    action: GridAction,
    key: u64,
    changed: bool,
}

struct GridStroke {
    grid: PerspectiveGrid,
    origin: Point,
    line: Option<Line>,
    attempted: bool,
}

#[derive(Clone, Copy)]
enum GridAction {
    Translate,
    Corner(usize, bool),
    Edge(usize, bool),
    Rotate,
    Shift(usize, Axis),
    Resize(usize, bool),
    Red,
    Anchor,
    RotateRed,
    Depth(usize),
}

impl GridDrag {
    fn sample(&self, to: Point, shift: bool) -> Option<PerspectiveGrid> {
        let g = &self.original;
        let from = self.from;
        match self.action {
            GridAction::Translate => {
                let [mut x, mut y] = [to[0] - from[0], to[1] - from[1]];
                if shift {
                    if x.abs() >= y.abs() {
                        y = 0.;
                    } else {
                        x = 0.;
                    }
                }
                g.translated(x, y)
            }
            GridAction::Corner(i, fixed) => g.edited_corner(i, from, to, fixed, shift),
            GridAction::Edge(i, fixed) => g.edited_edge(i, from, to, fixed, shift),
            GridAction::Rotate => g.rotated(from, to, shift),
            GridAction::Red => g.moved_red(from, to),
            GridAction::Anchor => g.moved_anchor(from, to, shift),
            GridAction::RotateRed => g.rotated_red(from, to),
            GridAction::Depth(i) => g.dragged_depth(i, from, to),
            GridAction::Shift(i, axis) => {
                let red = axis == Axis::Red;
                let delta = g.edge_parameter(i, red, to)? - g.edge_parameter(i, red, from)?;
                let n = if red {
                    g.divisions[2]
                } else {
                    g.divisions[i % 2]
                };
                // Unconfirmed: SAI's half-cell tie rule. Sumi rounds away from zero.
                g.shifted(axis, (delta * f64::from(n)).round() as i32)
            }
            GridAction::Resize(i, corner) => {
                let a = g.inverse(g.to_local(from))?;
                let b = g.inverse(g.to_local(to))?;
                g.resized_cells(
                    i,
                    corner,
                    std::array::from_fn(|k| {
                        ((b[k] - a[k]) * f64::from(g.divisions[k])).round() as i32
                    }),
                )
            }
        }
    }
}

// Sumi handles for the ambiguous red/depth gestures (SAI §7.3).
// Use the same clipped position for painting and picking the finite red VP.
fn red_handle(g: &PerspectiveGrid, view: View, area: Rect, inset: f32) -> Option<(Pos2, bool)> {
    // Limit the ray in local f64 coordinates before casting to egui's f32.
    let center = g.to_local(point(view.to_canvas(area, area.center())));
    let delta = [g.red[0] - center[0], g.red[1] - center[1]];
    let span = delta[0].abs().max(delta[1].abs());
    let limit = f64::from(area.size().length() / view.zoom);
    let target = if span > limit {
        [
            center[0] + delta[0] / span * limit,
            center[1] + delta[1] / span * limit,
        ]
    } else {
        g.red
    };
    let screen = view.to_screen(area, pos(g.to_canvas(target)));
    let area = area.shrink(inset);
    if !area.is_positive() || !screen.is_finite() {
        return None;
    }
    if area.contains(screen) {
        return Some((screen, false));
    }
    let d = screen - area.center();
    let t = (area.width() * 0.5 / d.x.abs()).min(area.height() * 0.5 / d.y.abs());
    Some((area.center() + d * t, true))
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let edge = b - a;
    let t = (p - a).dot(edge) / edge.length_sq();
    if (0.0..=1.0).contains(&t) {
        p.distance(a + t * edge)
    } else {
        f32::INFINITY
    }
}

fn point(p: Pos2) -> Point {
    [f64::from(p.x), f64::from(p.y)]
}

fn pos(p: Point) -> Pos2 {
    pos2(p[0] as f32, p[1] as f32)
}

/// Topmost first, including children of visible folders only.
fn visible_grids(layers: &[Layer]) -> Vec<&Layer> {
    fn visit<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
        for l in layers.iter().rev().filter(|l| l.props.visible) {
            if let Some(children) = &l.children {
                visit(children, out);
            }
            if l.grid.as_ref().is_some_and(|g| g.is_valid()) {
                out.push(l);
            }
        }
    }
    let mut out = Vec::new();
    visit(layers, &mut out);
    out
}

/// Liang-Barsky clipping keeps offscreen segments out of the tessellator.
fn clip_segment(a: Pos2, b: Pos2, rect: Rect) -> Option<[Pos2; 2]> {
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    let d = b - a;
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for (p, q) in [
        (-d.x, a.x - rect.left()),
        (d.x, rect.right() - a.x),
        (-d.y, a.y - rect.top()),
        (d.y, rect.bottom() - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            lo = lo.max(q / p);
        } else {
            hi = hi.min(q / p);
        }
        if lo > hi {
            return None;
        }
    }
    Some([a + d * lo, a + d * hi])
}

impl App {
    pub(super) fn selected_grid(&self) -> Option<&PerspectiveGrid> {
        self.doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()?
            .grid
            .as_deref()
    }

    /// Sumi chooses the topmost effectively visible grid. SAI's separately
    /// persisted active-grid reference is not currently decoded.
    pub(crate) fn acting_grid(&self) -> Option<(LayerId, &PerspectiveGrid)> {
        let l = visible_grids(&self.doc.editor.document().layers)
            .into_iter()
            .next()?;
        Some((l.id, l.grid.as_deref()?))
    }

    pub(super) fn grid_editable(&self, layer: LayerId) -> bool {
        if self.mcp_running() {
            return false;
        }
        let doc = self.doc.editor.document();
        let mut next = Some(layer);
        while let Some(id) = next {
            let Ok(l) = doc.layer(id) else { return false };
            // Match SetGrid's lock validation, including parent locks.
            if l.props.locks.all || l.props.locks.paint {
                return false;
            }
            next = doc.location(id).ok().and_then(|loc| loc.parent);
        }
        true
    }

    pub(super) fn new_grid_layer(&mut self, points: u32) {
        if self.busy() {
            return;
        }
        // Like SAI: a square, 400 screen pixels wide, around the canvas point
        // in the middle of the view (snapped to a pixel center).
        let c = self
            .view
            .to_canvas(self.canvas_area, self.canvas_area.center());
        let center = [f64::from(c.x).floor() + 0.5, f64::from(c.y).floor() + 0.5];
        let half = 200.0 / f64::from(self.view.zoom.max(1e-3));
        let grid = PerspectiveGrid::square(points, center, half);
        if let Some(Outcome::LayerAdded { layer }) = self.apply(Command::AddGridLayer {
            name: Some(
                if points == 3 {
                    tr("三点透视网格")
                } else {
                    tr("二点透视网格")
                }
                .into(),
            ),
            above: Some(self.doc.active_layer),
            parent: None,
            points,
            grid: Some(Box::new(grid)),
        }) {
            self.set_active(layer, false);
        }
    }

    pub(super) fn paint_grids(&self, painter: &Painter, area: Rect) {
        let pixel = 1.0 / painter.ctx().pixels_per_point();
        for l in visible_grids(&self.doc.editor.document().layers)
            .into_iter()
            .rev()
        {
            let Some(g) = l.grid.as_deref() else { continue };
            let active = l.id == self.doc.active_layer;
            let mut lines = g.lines();
            if active {
                lines.extend(g.red_divisions());
            }
            for line in lines {
                let a = self.view.to_screen(area, pos(line.a));
                let b = self.view.to_screen(area, pos(line.b));
                let Some(segment) = clip_segment(a, b, area) else {
                    continue;
                };
                let rgb = match line.axis {
                    Axis::Green => [0, 160, 0],
                    Axis::Blue => [0, 96, 255],
                    Axis::Red => [255, 0, 0],
                };
                let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2])
                    .gamma_multiply(if active && line.border { 0.75 } else { 0.375 });
                // egui's feathered strokes provide screen-space antialiasing.
                painter.line_segment(segment, Stroke::new(pixel, color));
            }
            if active {
                for c in g.corners {
                    let c = self.view.to_screen(area, pos(g.to_canvas(c)));
                    if area.expand(4.5 * pixel).contains(c) {
                        painter.circle_filled(c, 4.5 * pixel, Color32::from_rgb(0, 192, 160));
                    }
                }
                if let Some(far) = g.opposite() {
                    let screen = |p| self.view.to_screen(area, pos(g.to_canvas(p)));
                    let s = self.metrics.scale;
                    let red = Color32::from_rgb(215, 60, 58);
                    for p in far {
                        painter.circle_stroke(screen(p), 3.5 * s, Stroke::new(1.3 * s, red));
                    }
                    let anchor = screen(g.anchor);
                    painter.rect_stroke(
                        Rect::from_center_size(anchor, egui::Vec2::splat(12. * s)),
                        0.,
                        Stroke::new(1.5 * s, Color32::from_rgb(141, 73, 61)),
                        egui::StrokeKind::Middle,
                    );
                    if g.red_finite
                        && let Some((p, clipped)) = red_handle(g, self.view, area, 10. * s)
                    {
                        if clipped {
                            let dir = (p - area.center()).normalized();
                            painter.arrow(
                                p - dir * 14. * s,
                                dir * 14. * s,
                                Stroke::new(2. * s, red),
                            );
                        }
                        painter.circle_filled(p, 4.5 * s, red);
                        painter.circle_stroke(p, 5. * s, Stroke::new(pixel, Color32::WHITE));
                    }
                }
            }
        }
    }

    pub(super) fn grab_grid(&mut self, area: Rect, at: Pos2, m: Modifiers) -> bool {
        if !self.grid_editable(self.doc.active_layer) {
            return false;
        }
        let Some(g) = visible_grids(&self.doc.editor.document().layers)
            .into_iter()
            .find(|l| l.id == self.doc.active_layer)
            .and_then(|l| l.grid.as_deref())
        else {
            return false;
        };
        let ctrl = m.ctrl || m.command;
        let fixed = g.fixed || !ctrl;
        let corner_action = |i| match (ctrl, m.alt) {
            (true, true) => GridAction::Resize(i, true),
            (_, true) => GridAction::Rotate,
            _ => GridAction::Corner(i, fixed),
        };
        let edge_action = |i: usize| match (ctrl, m.alt) {
            (true, true) => GridAction::Resize(i, false),
            (_, true) => GridAction::Shift(
                i,
                if i.is_multiple_of(2) {
                    Axis::Green
                } else {
                    Axis::Blue
                },
            ),
            _ => GridAction::Edge(i, fixed),
        };
        let radius = 20.0 * self.metrics.scale;
        let screen = |p| self.view.to_screen(area, pos(g.to_canvas(p)));
        let corners = g.corners.map(screen);
        let far = g.opposite().map(|q| q.map(screen));
        let mut best = radius;
        let mut hit = None;
        // Look for the closest point or midpoint before testing segments, as in SAI 2.
        // Strict comparison retains the first candidate on a distance tie.
        let mut handle = |p: Pos2, action| {
            let dist = at.distance(p);
            if dist < best {
                best = dist;
                hit = Some(action);
            }
        };
        for (i, p) in corners.into_iter().enumerate() {
            handle(p, corner_action(i));
        }
        for i in 0..4 {
            handle(corners[i].lerp(corners[(i + 1) % 4], 0.5), edge_action(i));
        }
        if let Some(q) = far {
            if ctrl != m.alt
                && g.red_finite
                && let Some((p, _)) = red_handle(g, self.view, area, 10. * self.metrics.scale)
            {
                handle(
                    p,
                    if m.alt {
                        GridAction::RotateRed
                    } else {
                        GridAction::Red
                    },
                );
            }
            if ctrl && !m.alt {
                handle(screen(g.anchor), GridAction::Anchor);
                for (i, p) in q.into_iter().enumerate() {
                    handle(p, GridAction::Depth(i));
                }
            } else if m.alt && !ctrl {
                for i in 0..4 {
                    handle(corners[i].lerp(q[i], 0.5), GridAction::Shift(i, Axis::Red));
                }
            }
        }
        if hit.is_none() {
            best = if m.alt && !ctrl { 2. * radius } else { radius };
            let mut segment = |a, b, action| {
                let d = segment_distance(at, a, b);
                if d < best {
                    best = d;
                    hit = Some(action);
                }
            };
            for i in [0, 2, 1, 3] {
                segment(corners[i], corners[(i + 1) % 4], edge_action(i));
            }
            if m.alt
                && !ctrl
                && let Some(q) = far
            {
                for i in 0..4 {
                    segment(corners[i], q[i], GridAction::Shift(i, Axis::Red));
                }
            }
        }
        let from = point(self.view.to_canvas(area, at));
        let inside = || {
            g.inverse(g.to_local(from))
                .is_some_and(|uv| uv.iter().all(|v| (0.0..=1.0).contains(v)))
        };
        let Some(action) = hit.or_else(|| inside().then_some(GridAction::Translate)) else {
            return false;
        };
        self.doc.grids.sequence += 1;
        self.doc.drag = Some(Drag::Grid(GridDrag {
            layer: self.doc.active_layer,
            original: g.clone(),
            from,
            action,
            key: 0x4752_0000_0000_0000 | self.doc.grids.sequence,
            changed: false,
        }));
        true
    }

    pub(super) fn drag_grid(&mut self, c: Pos2, shift: bool) -> bool {
        let Some(mut d) = self.doc.drag.take_grid_drag() else {
            return false;
        };
        if self.grid_editable(d.layer) {
            let grid = if point(c) == d.from {
                Some(d.original.clone())
            } else {
                d.sample(point(c), shift)
            };
            if let Some(grid) = grid
                && self
                    .doc
                    .editor
                    .document()
                    .layer(d.layer)
                    .ok()
                    .and_then(|l| l.grid.as_deref())
                    != Some(&grid)
            {
                d.changed |= self
                    .apply_merging(
                        Command::SetGrid {
                            layer: d.layer,
                            grid,
                        },
                        d.key,
                    )
                    .is_some();
            }
        }
        self.doc.drag = Some(Drag::Grid(d));
        true
    }

    pub(super) fn cancel_grid_drag(&mut self) {
        if self.mcp_running() {
            return;
        }
        if let Some(d) = self.doc.drag.take_grid_drag()
            && d.changed
        {
            self.undo();
        }
    }

    pub(super) fn grid_plane_target(
        &self,
    ) -> Option<(&PerspectiveGrid, &sumi_core::persruler::PerspectiveRuler)> {
        let (id, grid) = self.acting_grid()?;
        let ruler = self
            .doc
            .editor
            .document()
            .active_perspective_ruler()?
            .pers
            .as_deref()?;
        (id == self.doc.active_layer && self.grid_editable(id) && ruler.points >= 2 && !self.busy())
            .then_some((grid, ruler))
    }

    pub(super) fn fit_grid_plane(&mut self, plane: sumi_core::persgrid::RulerPlane) {
        if let Some((grid, ruler)) = self.grid_plane_target()
            && let Some(grid) = grid.on_ruler_plane(ruler, plane)
        {
            self.apply(Command::SetGrid {
                layer: self.doc.active_layer,
                grid,
            });
        }
    }
    pub(super) fn set_grid_snap(&mut self, mode: u8) {
        if self.busy() {
            return;
        }
        if let Some((layer, g)) = self.acting_grid()
            && self.grid_editable(layer)
            && g.snap[0] != mode
            && let Some(grid) = g.with_snap(mode)
        {
            self.apply(Command::SetGrid { layer, grid });
        }
    }

    pub(super) fn shift_grid(&mut self, axis: Axis, far: bool) {
        if self.busy() {
            return;
        }
        if let Some((layer, g)) = self.acting_grid()
            && self.grid_editable(layer)
        {
            // Sumi menu step: one cell. Unconfirmed in SAI. For a finite VP
            // choose the parameter sign pointing toward it for the far command.
            let sign = match axis {
                Axis::Green | Axis::Blue => {
                    let end = g.corners[if axis == Axis::Green { 1 } else { 3 }];
                    let start = g.corners[0];
                    g.vanishing(axis).filter(|v| v[2] != 0.).map_or(1, |v| {
                        let p = g.to_local([v[0], v[1]]);
                        if (end[0] - start[0]) * (p[0] - start[0])
                            + (end[1] - start[1]) * (p[1] - start[1])
                            < 0.
                        {
                            -1
                        } else {
                            1
                        }
                    })
                }
                Axis::Red => {
                    let depth = if g.red_finite {
                        g.depth_ratio
                    } else {
                        g.depth_distance
                    };
                    if depth < 0. { -1 } else { 1 }
                }
            };
            if let Some(grid) = g.shifted(axis, if far { sign } else { -sign }) {
                self.apply(Command::SetGrid { layer, grid });
            }
        }
    }

    pub(super) fn grid_options(&mut self, ui: &mut egui::Ui, area: Rect) -> f32 {
        let Some(mut g) = self.selected_grid().cloned() else {
            return area.top();
        };
        let layer = self.doc.active_layer;
        let enabled = self.grid_editable(layer) && !self.busy();
        let m = self.metrics;
        let s = m.scale;
        let x = area.left() + 6.0 * s;
        let w = area.width() - 12.0 * s;
        let mut y = area.top() + 4.0 * s;
        for (i, (name, id)) in [
            (tr("绿轴分割数"), "sumi-grid-green"),
            (tr("蓝轴分割数"), "sumi-grid-blue"),
            (tr("红轴分割数"), "sumi-grid-red"),
        ]
        .into_iter()
        .enumerate()
        .take(g.points as usize)
        {
            let id = Id::unique(id);
            let value = widgets::value_bar(
                ui,
                paint::r(x, y, w, m.bar_h),
                id,
                (g.divisions[i] - 1) as f32 / 99.0,
                &format!("{name}  {}", g.divisions[i]),
                enabled,
                &m,
            );
            if let Some(resp) = ui.ctx().read_response(id)
                && (resp.clicked()
                    || (resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed())))
            {
                self.doc.grids.sequence += 1;
            }
            if let Some(v) = value {
                let mut divisions = g.divisions;
                divisions[i] = (1.0 + 99.0 * v).round() as u32;
                if divisions != g.divisions
                    && let Some(grid) = g.with_divisions(divisions)
                {
                    self.apply_merging(
                        Command::SetGrid {
                            layer,
                            grid: grid.clone(),
                        },
                        0x4753_0000_0000_0000 | self.doc.grids.sequence,
                    );
                    g = grid;
                }
            }
            y += m.bar_h + 7.0 * s;
        }
        paint::text_at(
            ui.painter(),
            x,
            y + m.combo_h / 2.0,
            tr("吸附"),
            m.font,
            theme::TEXT,
        );
        let modes = [tr("无"), tr("格线"), tr("交点")];
        if let Some(mode) = widgets::combo(
            ui,
            paint::r(x + 40.0 * s, y, w - 40.0 * s, m.combo_h),
            Id::unique("sumi-grid-snap"),
            modes[usize::from(g.snap[0].min(2))],
            &modes.map(|s| widgets::DropItem::Text(s.into())),
            Some(usize::from(g.snap[0])),
            enabled,
            &m,
        ) && mode as u8 != g.snap[0]
            && let Some(grid) = g.with_snap(mode as u8)
        {
            self.apply(Command::SetGrid {
                layer,
                grid: grid.clone(),
            });
            g = grid;
        }
        y += m.combo_h + 10.0 * s;
        paint::text_at(
            ui.painter(),
            x,
            y + m.font / 2.0,
            tr("检测消失点"),
            m.font,
            theme::TEXT,
        );
        y += 23.0 * s;
        for (i, (label, id)) in [
            (tr("绿"), "sumi-grid-detect-green"),
            (tr("蓝"), "sumi-grid-detect-blue"),
            (tr("红"), "sumi-grid-detect-red"),
        ]
        .into_iter()
        .enumerate()
        {
            let mask = 1 << i;
            // each label ends before the next box
            let response = widgets::check_box_lines(
                ui,
                pos2(x + i as f32 * 60.0 * s, y),
                label,
                g.detect[0] & mask != 0,
                enabled && (i != 2 || g.points == 3),
                Id::unique(id),
                &m,
                ((60.0 - 15.0 - 4.0 - 4.0) * s).round(),
                1,
            )
            .0;
            if enabled
                && (i != 2 || g.points == 3)
                && (response.clicked() || response.secondary_clicked())
            {
                let [current, backup] = g.detect;
                g.detect = if response.secondary_clicked() && (backup == 0 || current != mask) {
                    [mask, if backup == 0 { current | 0x80 } else { backup }]
                } else if backup != 0 {
                    [backup & 0x7f, 0]
                } else {
                    [current ^ mask, 0]
                };
                self.apply(Command::SetGrid {
                    layer,
                    grid: g.clone(),
                });
            }
        }
        y += 26.0 * s;
        // the label wraps before 暂停吸附 rather than running under it
        if widgets::check_box_lines(
            ui,
            pos2(x, y),
            tr("固定消失点"),
            g.fixed,
            enabled,
            Id::unique("sumi-grid-fixed"),
            &m,
            ((100.0 - 15.0 - 4.0 - 4.0) * s).round(),
            2,
        )
        .0
        .clicked()
        {
            g.fixed = !g.fixed;
            self.apply(Command::SetGrid {
                layer,
                grid: g.clone(),
            });
        }
        if widgets::check_box(
            ui,
            pos2(x + 100. * s, y),
            tr("暂停吸附"),
            g.snap[1] != 0,
            enabled && g.snap != [0, 0],
            Id::unique("sumi-grid-pause-snap"),
            &m,
        )
        .0
        .clicked()
        {
            // Pausing grid snapping saves its mode. Restoring it clears the backup, as in SAI 2.
            g.snap = if g.snap[1] == 0 {
                [0, g.snap[0]]
            } else {
                [g.snap[1], 0]
            };
            self.apply(Command::SetGrid {
                layer,
                grid: g.clone(),
            });
        }
        y += 23. * s;
        if g.points == 3 {
            let labels = [
                tr("当前面"),
                tr("对面"),
                tr("绿轴起始面"),
                tr("绿轴末端面"),
                tr("蓝轴起始面"),
                tr("蓝轴末端面"),
            ];
            if let Some(selection) = widgets::combo(
                ui,
                paint::r(x, y, w, m.combo_h),
                Id::unique("sumi-grid-surface"),
                tr("切换网格表面"),
                &labels.map(|s| widgets::DropItem::Text(s.into())),
                None,
                enabled,
                &m,
            ) && selection != 0
                && let Some(grid) = g.with_surface(selection as u8)
            {
                self.apply(Command::SetGrid { layer, grid });
            }
            y += m.combo_h + 4. * s;
        }
        y
    }

    pub(super) fn snap_to_grid(&mut self, p: StrokePoint, first: bool) -> Option<StrokePoint> {
        if first {
            self.doc.grids.stroke = None;
            if !self.doc.ruler.ignore
                && let Some((_, g)) = self.acting_grid()
                && g.detect[0] & 7 != 0
            {
                self.doc.grids.stroke = Some(GridStroke {
                    grid: g.clone(),
                    origin: [p.x.into(), p.y.into()],
                    line: None,
                    attempted: false,
                });
            }
        }
        if self.doc.ruler.ignore {
            return None;
        }
        let st = self.doc.grids.stroke.as_mut()?;
        let raw = [f64::from(p.x), f64::from(p.y)];
        // Simplified SAI §§6.2-6.4: hold the origin for ten screen pixels,
        // choose an axis once, project, then optionally quantize to knots.
        // This omits SAI's secondary threshold and full surface mapping.
        if !st.attempted
            && (raw[0] - st.origin[0]).hypot(raw[1] - st.origin[1])
                * f64::from(self.view.zoom * self.doc.grids.pixels_per_point.max(1.0))
                >= 10.0
        {
            st.line = st.grid.lock_line(st.origin, raw);
            st.attempted = true;
        }
        let constrained = if !st.attempted {
            if st.grid.snap[0] == 0 {
                st.origin
            } else {
                st.grid.snap_knot(st.origin).unwrap_or(st.origin)
            }
        } else if let Some(line) = st.line {
            let projected = project(line, raw);
            if st.grid.snap[0] == 2 {
                st.grid.snap_knot(projected).unwrap_or(projected)
            } else {
                projected
            }
        } else {
            raw
        };
        // Some(raw) still suppresses the ruler when no usable grid axis exists.
        Some(StrokePoint {
            x: constrained[0] as f32,
            y: constrained[1] as f32,
            ..p
        })
    }
}

pub(crate) fn paint_thumbnail(painter: &Painter, rect: Rect) {
    let r = rect.shrink(5.0);
    for i in 0..=3 {
        let t = i as f32 / 3.0;
        painter.line_segment(
            [
                pos2(r.left(), r.top() + t * r.height()),
                pos2(r.right(), r.top() + (0.2 + 0.6 * t) * r.height()),
            ],
            Stroke::new(1.0, Color32::from_rgb(0, 160, 0)),
        );
        painter.line_segment(
            [
                pos2(r.left() + t * r.width(), r.top() + t * 0.2 * r.height()),
                pos2(r.left() + t * r.width(), r.bottom() - t * 0.2 * r.height()),
            ],
            Stroke::new(1.0, Color32::from_rgb(0, 96, 255)),
        );
    }
}
