//! Selection tools (rectangle, lasso, magic wand) and the "marching ants".
//!
//! The interaction follows GrazySAI (`crates/paint-app/src/main.rs`, commit
//! 0dece6f: `SelDrag`, rectangle snapped to whole pixels, a click without a
//! drag deselects; MIT License, Copyright (c) 2026 grazyping; see
//! THIRD-PARTY-NOTICES.md) and SAI 2: Shift adds, Alt subtracts,
//! Shift+Alt intersects. The lasso's click-to-add-corners mode is sumi's.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2, pos2};
use sumi_core::selection::{Combine, Mask};

use crate::canvas::View;

/// The selection tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelShape {
    Rect,
    Ellipse,
    Lasso,
}

/// Magic wand settings (SAI 2's tool panel).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WandSettings {
    /// 0..=255 (SAI's "色差").
    pub tolerance: u8,
    /// Close gaps in outlines (0..=20 px).
    pub gap: u32,
    /// Grow under the line (0..=10 px).
    pub expand: u32,
    /// Sample all visible layers merged instead of the current layer.
    pub merged: bool,
    /// Sample the layers marked 指定为选区样本 (wins over `merged`).
    pub marked: bool,
    /// SAI's 选区取样模式.
    pub mode: sumi_core::FillMode,
    /// SAI 2's "减少遗漏" (Reduce Small Omissions).
    pub omissions: bool,
    pub antialias: bool,
    pub ignore_existing: bool,
}

impl Default for WandSettings {
    fn default() -> Self {
        WandSettings {
            tolerance: 10,
            gap: 0,
            expand: 0,
            merged: false,
            marked: false,
            mode: sumi_core::FillMode::Connected,
            omissions: false,
            antialias: true,
            ignore_existing: false,
        }
    }
}

/// A selection being dragged (or, for the lasso, clicked corner by corner).
pub struct SelDrag {
    pub shape: SelShape,
    pub start: Pos2,
    /// Canvas points: the rectangle's start and current corner, or the
    /// lasso path.
    pub points: Vec<Pos2>,
    pub combine: Combine,
    /// The button is down (dragging adds lasso points).
    pub pressed: bool,
    /// Lasso in click mode: each click adds a corner, double-click / Enter
    /// or a click on the first corner closes it.
    pub polygon: bool,
    /// Where the pointer is (canvas), for the rubber band in click mode.
    pub hover: Option<Pos2>,
    /// Furthest the pointer got from the start, in screen points.
    pub travel: f32,
}

impl SelDrag {
    pub fn new(shape: SelShape, at: Pos2, combine: Combine) -> Self {
        SelDrag {
            shape,
            start: at,
            points: vec![at],
            combine,
            pressed: true,
            polygon: false,
            hover: None,
            travel: 0.0,
        }
    }

    /// As in SAI 2, Shift constrains only new selections to the shorter side,
    /// preserving each axis's drag direction. Sumi uses the same bounds for ellipses.
    pub fn update_box(&mut self, at: Pos2, mods: egui::Modifiers) {
        let mut delta = at.round() - self.start.round();
        let new = self.combine == Combine::Replace;
        if new && mods.shift {
            let side = delta.x.abs().min(delta.y.abs());
            delta = egui::vec2(side.copysign(delta.x), side.copysign(delta.y));
        }
        self.points[0] = if new && mods.alt {
            self.start.round() - delta
        } else {
            self.start.round()
        };
        self.points.truncate(1);
        self.points.push(self.start.round() + delta);
    }

    /// The rectangle, snapped to whole pixels (x0, y0, x1, y1).
    pub fn rect(&self) -> Option<[f64; 4]> {
        let (a, b) = (self.points.first()?, self.points.last()?);
        let r = [
            a.x.min(b.x).round(),
            a.y.min(b.y).round(),
            a.x.max(b.x).round(),
            a.y.max(b.y).round(),
        ];
        (r[2] > r[0] && r[3] > r[1]).then(|| r.map(f64::from))
    }

    /// Draw the shape being selected.
    pub fn paint(&self, painter: &egui::Painter, area: Rect, view: &View, time: f64) {
        let s = |p: Pos2| view.to_screen(area, p);
        let pts: Vec<Pos2> = match self.shape {
            SelShape::Rect => {
                let (Some(a), Some(b)) = (self.points.first(), self.points.last()) else {
                    return;
                };
                // corners in canvas space, so a turned view shows it turned
                let (a, b) = (*a, *b);
                vec![s(a), s(pos2(b.x, a.y)), s(b), s(pos2(a.x, b.y)), s(a)]
            }
            SelShape::Ellipse => {
                let (Some(a), Some(b)) = (self.points.first(), self.points.last()) else {
                    return;
                };
                let bounds = Rect::from_two_pos(*a, *b);
                let radii = bounds.size() / 2.0;
                let center = bounds.center();
                // Tessellate in canvas space, then use the same view transform
                // as the rectangle, including rotation and horizontal mirror.
                let segments = (std::f32::consts::TAU * (radii.max_elem() * view.zoom).sqrt())
                    .ceil()
                    .clamp(32.0, 2048.0) as usize;
                (0..=segments)
                    .map(|i| {
                        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
                        s(center + Vec2::new(radii.x * angle.cos(), radii.y * angle.sin()))
                    })
                    .collect()
            }
            SelShape::Lasso => {
                let mut v: Vec<Pos2> = self.points.iter().map(|&p| s(p)).collect();
                if self.polygon
                    && let Some(h) = self.hover
                {
                    v.push(s(h));
                }
                if let Some(&first) = v.first() {
                    v.push(first);
                }
                v
            }
        };
        painter.add(Shape::line(pts.clone(), Stroke::new(1.0, Color32::WHITE)));
        let phase = (time * 16.0) as f32 % 8.0;
        painter.extend(Shape::dashed_line_with_offset(
            &pts,
            Stroke::new(1.0, Color32::BLACK),
            &[4.0],
            &[4.0],
            phase,
        ));
        if self.polygon {
            // corners, the first one larger: clicking it closes the shape
            for (i, &p) in self.points.iter().enumerate() {
                let r = if i == 0 { 4.0 } else { 2.5 };
                painter.circle(s(p), r, Color32::WHITE, Stroke::new(1.0, Color32::BLACK));
            }
        }
    }
}

/// Border segments of the selection for the marching ants. The outline is
/// computed on a worker thread whenever the selection changes, so a huge
/// selection never stalls the window.
/// Outline segments, as [`Mask::outline`] returns them.
type Segments = Vec<[(i32, i32); 2]>;

#[derive(Default)]
pub struct Ants {
    segments: Arc<Segments>,
    pending: Option<Receiver<Segments>>,
    // A reference view must not evict the main canvas every frame. Keep
    // only one of each so large selections cannot accumulate per window.
    visible: [Option<VisibleOutline>; 2],
    #[cfg(test)]
    projections: usize,
}

struct VisibleOutline {
    area: Rect,
    view: View,
    offset: Vec2,
    lines: Vec<(Pos2, Pos2)>,
}

/// Above this many visible segments the ants are drawn without dashes.
const MAX_DASHED: usize = 40_000;

impl Ants {
    // Keep the projection paired with the installed outline, including
    // while the next one is pending. Never key by a freed Arc's address.
    fn install(&mut self, segments: Segments) {
        self.segments = Arc::new(segments);
        self.visible = [None, None];
        self.pending = None;
    }

    /// The selection changed: start computing its outline.
    pub fn invalidate(&mut self, selection: Arc<Mask>) {
        if selection.tiles.is_empty() {
            self.install(Vec::new());
            return;
        }
        let (tx, rx) = mpsc::channel();
        let shape = selection.clone();
        let started = std::thread::Builder::new()
            .name("selection outline".into())
            .spawn(move || {
                let _ = tx.send(shape.outline());
            });
        match started {
            Ok(_) => self.pending = Some(rx),
            // No thread to be had: a short stall is better than an outline
            // that does not match the selection.
            Err(_) => {
                self.pending = None;
                self.segments = Arc::new(selection.outline());
            }
        }
    }

    /// Pick up a finished outline; true while one is still being computed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(segs) => {
                self.install(segs);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                false
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    fn project(segments: &Segments, area: Rect, view: &View, offset: Vec2) -> Vec<(Pos2, Pos2)> {
        let clip = area.expand(2.0);
        let to_screen = |p: (i32, i32)| {
            let s = view.to_screen(area, pos2(p.0 as f32, p.1 as f32) + offset);
            if view.zoom < 1.0 {
                // zoomed out: snap to screen pixels so tiny pieces vanish
                pos2(s.x.round() + 0.5, s.y.round() + 0.5)
            } else {
                s
            }
        };
        let mut visible: Vec<(Pos2, Pos2)> = Vec::new();
        for seg in segments {
            // (zoomed far out a piece may shrink to a dot; it is kept)
            let (a, b) = (to_screen(seg[0]), to_screen(seg[1]));
            if !Rect::from_two_pos(a, b).intersects(clip) {
                continue;
            }
            visible.push((a, b));
        }
        if view.zoom < 1.0 {
            visible.sort_by(|p, q| {
                (p.0.x, p.0.y, p.1.x, p.1.y)
                    .partial_cmp(&(q.0.x, q.0.y, q.1.x, q.1.y))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            visible.dedup();
        }
        visible
    }

    fn visible_lines(
        &mut self,
        reference: bool,
        area: Rect,
        view: &View,
        offset: Vec2,
    ) -> &[(Pos2, Pos2)] {
        let slot = &mut self.visible[usize::from(reference)];
        if slot
            .as_ref()
            .is_none_or(|old| old.area != area || old.view != *view || old.offset != offset)
        {
            #[cfg(test)]
            {
                self.projections += 1;
            }
            *slot = Some(VisibleOutline {
                area,
                view: *view,
                offset,
                lines: Self::project(&self.segments, area, view, offset),
            });
        }
        &slot.as_ref().unwrap().lines
    }

    /// Draw the outline, moved by `offset` canvas pixels (a move in
    /// progress); the dashes crawl with `time`.
    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        area: Rect,
        view: &View,
        offset: Vec2,
        time: f64,
    ) {
        if self.segments.is_empty() {
            return;
        }
        let reference = painter.ctx().viewport_id() != egui::ViewportId::ROOT;
        let visible = self.visible_lines(reference, area, view, offset);
        let white = Stroke::new(1.0, Color32::WHITE);
        let black = Stroke::new(1.0, Color32::BLACK);
        let mut shapes = Vec::with_capacity(visible.len() * 3);
        let dashed = visible.len() <= MAX_DASHED;
        let period = 8.0f32;
        let phase = (time * 12.0) as f32 % period;
        for &(a, b) in visible {
            if a == b {
                shapes.push(Shape::rect_filled(
                    Rect::from_center_size(a, egui::vec2(1.0, 1.0)),
                    0.0,
                    Color32::BLACK,
                ));
                continue;
            }
            shapes.push(Shape::line_segment([a, b], white));
            if !dashed {
                shapes.push(Shape::line_segment([a, b], black));
                continue;
            }
            // dashes in screen space, continuous along x + y so corners join
            let horizontal = (a.y - b.y).abs() < (a.x - b.x).abs();
            let (s0, s1, fixed) = if horizontal {
                (a.x.min(b.x), a.x.max(b.x), a.y)
            } else {
                (a.y.min(b.y), a.y.max(b.y), a.x)
            };
            let g0 = s0 + fixed + phase;
            let mut s = s0 - g0.rem_euclid(period);
            while s < s1 {
                let (d0, d1) = (s.max(s0), (s + period / 2.0).min(s1));
                if d1 > d0 {
                    let (p, q) = if horizontal {
                        (pos2(d0, fixed), pos2(d1, fixed))
                    } else {
                        (pos2(fixed, d0), pos2(fixed, d1))
                    };
                    shapes.push(Shape::line_segment([p, q], black));
                }
                s += period;
            }
        }
        painter.extend(shapes);
    }
}

#[test]
fn ants_project_once_per_view_until_geometry_or_selection_changes() {
    let mut ants = Ants::default();
    ants.install(vec![
        [(4, 0), (8, 0)],
        [(0, 0), (4, 0)],
        [(0, 0), (4, 0)],
        [(4000, 0), (4001, 0)],
    ]);
    let area = Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.));
    let mut view = View {
        zoom: 0.25,
        ..Default::default()
    };
    let mut offset = Vec2::ZERO;
    for _ in 0..12 {
        assert_eq!(
            ants.visible_lines(false, area, &view, offset),
            &[
                (pos2(0.5, 0.5), pos2(1.5, 0.5)),
                (pos2(1.5, 0.5), pos2(2.5, 0.5)),
            ]
        );
        assert_eq!(
            ants.visible_lines(true, area, &View::default(), offset)
                .len(),
            3
        );
    }
    assert_eq!(ants.projections, 2);
    view.zoom = 1.;
    assert_eq!(ants.visible_lines(false, area, &view, offset).len(), 3);
    view.angle = 0.5;
    ants.visible_lines(false, area, &view, offset);
    view.mirror = true;
    ants.visible_lines(false, area, &view, offset);
    view.offset.x = 5.;
    ants.visible_lines(false, area, &view, offset);
    offset.y = 8.;
    ants.visible_lines(false, area, &view, offset);
    ants.visible_lines(false, area.expand(1.), &view, offset);
    assert_eq!(ants.projections, 8);
    ants.install(vec![[(0, 0), (1, 0)]]);
    assert_eq!(
        ants.visible_lines(true, area, &View::default(), Vec2::ZERO)
            .len(),
        1
    );
    assert_eq!(ants.projections, 9);
}
