//! Moving and transforming a layer's pixels (the selected part, or all of
//! it) with a live preview that does not touch the document; one command
//! is committed at the end.
//!
//! The transform frame (`Transform`: source rectangle, local edges, angle,
//! shift; free-deform quad; grid; handle hit-testing and dragging) is ported
//! from GrazySAI (`crates/paint-app/src/main.rs`, commit 0dece6f: `struct
//! Transform`, `Transform::{matrix, world, local, handles, drag_to,
//! contains}`, `begin_transform`, `update_transform`; MIT License, Copyright
//! (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md). Shift-to-keep-ratio and
//! the adaptive preview throttle are sumi's.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, pos2};
use sumi_core::gridwarp::{self, GridKind, GridWarp};
use sumi_core::resample::Mode;
use sumi_core::selection::{Mask, Tiles};
use sumi_core::tile::{TILE, Tile, TileKey};
use sumi_core::transform::{self, Moved, Warp};
use sumi_core::{Command, Document, LayerId, StrokePreview};

use crate::canvas::View;
use crate::i18n::{tr, trc};

pub mod worker;

/// A move or transform result shown on one layer without changing the
/// document: replacement pixel tiles and mask tiles.
#[derive(Default)]
pub struct Preview {
    pub layer: LayerId,
    tiles: HashMap<TileKey, Tile>,
    mask: HashMap<TileKey, Box<[f32]>>,
    /// Tiles that differ from the document.
    pub touched: HashSet<TileKey>,
}

impl Preview {
    /// Replace a displayed preview. Restoring a removed replacement and
    /// adding a new one both require damage. In the overlap, compare the
    /// complete inputs before dropping the old tiles. Keep the new touched
    /// set intact so cancel/commit can restore the entire preview later.
    pub(crate) fn replace(
        doc: &Document,
        current: &mut Option<Self>,
        next: Option<Self>,
    ) -> HashSet<TileKey> {
        let old = std::mem::replace(current, next);
        let Some(new) = current else {
            return old.map(|p| p.touched).unwrap_or_default();
        };
        let Some(old) = old else {
            return new.touched.clone();
        };
        let mut damage = old.touched;
        // Water fringe reads neighboring alpha, including other preview-only
        // tiles that do not exist in the document. Keep their full union.
        let local = old.layer == new.layer
            && doc
                .layer(new.layer)
                .is_ok_and(|l| l.props.fringe.as_ref().is_none_or(|f| f.strength == 0));
        for &key in &new.touched {
            if !damage.insert(key)
                && local
                && old.tiles.get(&key) == new.tiles.get(&key)
                && old.mask.get(&key) == new.mask.get(&key)
            {
                damage.remove(&key);
            }
        }
        damage
    }

    /// A preview of whole replacement tiles (`touched`: the keys that
    /// differ from the layer).
    pub fn from_tiles(
        layer: LayerId,
        tiles: &HashMap<TileKey, Tile>,
        touched: HashSet<TileKey>,
    ) -> Preview {
        let mut blank = None;
        Preview {
            layer,
            tiles: touched
                .iter()
                .map(|&k| {
                    (
                        k,
                        tiles
                            .get(&k)
                            .cloned()
                            .unwrap_or_else(|| blank.get_or_insert_with(Tile::transparent).clone()),
                    )
                })
                .collect(),
            mask: HashMap::new(),
            touched,
        }
    }

    /// Replacement tiles for `touched` (missing ones are transparent).
    pub fn add_tiles(&mut self, mut tiles: Tiles, touched: impl IntoIterator<Item = TileKey>) {
        // A move can uncover many whole tiles at once. All its missing
        // replacements can share one transparent copy-on-write buffer.
        let mut blank = None;
        for k in touched {
            let t = tiles
                .remove(&k)
                .unwrap_or_else(|| blank.get_or_insert_with(Tile::transparent).clone());
            self.tiles.insert(k, t);
            self.touched.insert(k);
        }
    }

    /// Replacement mask tiles (pixel tiles whose alpha is the mask) for
    /// `touched`.
    pub fn add_mask(&mut self, mut tiles: Tiles, touched: impl IntoIterator<Item = TileKey>) {
        for k in touched {
            let vals: Box<[f32]> = match tiles.remove(&k) {
                Some(t) => t.to_f32().iter().map(|p| p[3]).collect(),
                None => vec![0.0; TILE * TILE].into_boxed_slice(),
            };
            self.mask.insert(k, vals);
            self.touched.insert(k);
        }
    }

    pub fn as_stroke_preview(&self) -> StrokePreview<'_> {
        StrokePreview {
            layer: self.layer,
            tiles: &self.tiles,
            mask: &self.mask,
        }
    }
}

/// A mask as pixel tiles (value `v` → premultiplied `[v; 4]`), so the pixel
/// transforms can move it the same way the core does on commit.
fn mask_as_tiles(m: &Mask) -> Tiles {
    let mut out = Tiles::new();
    for (&k, t) in &m.tiles {
        if t.iter().all(|&v| v == 0.0) {
            continue;
        }
        let mut tile = Tile::transparent();
        tile.update(|i, _| Some([t[i]; 4]));
        out.insert(k, tile);
    }
    out
}

/// Render editable paths with the same geometry as the commit, or run
/// a pixel move on a raster layer and its mask, as the core's commit does,
/// and keep only the tiles that changed.
pub fn compute_preview(
    doc: &Document,
    layer: LayerId,
    run: impl Fn(&Tiles) -> Moved,
    vector: impl FnOnce(&sumi_core::linework::Linework) -> Option<sumi_core::linework::Linework>,
) -> Option<Preview> {
    let l = doc.layer(layer).ok()?;
    if let Some(lines) = &l.linework {
        let drawn = vector(lines)?.render((doc.width, doc.height), None, l.props.paper.as_ref());
        let touched = drawn.keys().chain(l.tiles.keys()).copied().collect();
        return Some(Preview::from_tiles(layer, &drawn, touched));
    }
    doc.raster(layer).ok()?;
    let mask = l
        .mask
        .as_ref()
        .filter(|m| !m.hide.tiles.is_empty())
        .map(|m| mask_as_tiles(&m.hide));
    Some(raster_preview(layer, &l.tiles, mask.as_ref(), run))
}

/// A pixel move of a raster layer's tiles and of its mask (as pixel tiles,
/// see [`mask_as_tiles`]), keeping only the tiles that changed.
pub fn raster_preview(
    layer: LayerId,
    tiles: &Tiles,
    mask: Option<&Tiles>,
    run: impl Fn(&Tiles) -> Moved,
) -> Preview {
    let moved = run(tiles);
    let mut out = Preview {
        layer,
        ..Default::default()
    };
    out.add_tiles(moved.tiles, moved.touched);
    if let Some(m) = mask {
        let mm = run(m);
        out.add_mask(mm.tiles, mm.touched);
    }
    out
}

/// Recompute a preview at most as often as it can be afforded: after a
/// computation that took `cost`, wait about as long again.
#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
    cost: Duration,
}

impl Throttle {
    pub fn ready(&self) -> bool {
        self.last
            .is_none_or(|t| t.elapsed() >= self.cost.mul_f32(1.5).min(Duration::from_millis(400)))
    }

    pub fn run<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let out = f();
        self.cost = start.elapsed();
        self.last = Some(Instant::now());
        out
    }
}

/// The move tool's drag (or Ctrl+drag with any tool).
pub struct MoveDrag {
    pub layer: LayerId,
    pub start: Pos2,
    pub offset: (i32, i32),
    /// Offset the preview shows.
    pub shown: (i32, i32),
    pub preview: Option<Preview>,
    pub throttle: Throttle,
}

impl MoveDrag {
    pub fn new(layer: LayerId, start: Pos2) -> Self {
        MoveDrag {
            layer,
            start,
            offset: (0, 0),
            shown: (0, 0),
            preview: None,
            throttle: Throttle::default(),
        }
    }

    pub fn command(&self) -> Option<Command> {
        let (dx, dy) = self.offset;
        (dx != 0 || dy != 0).then_some(Command::MovePixels {
            layer: self.layer,
            dx,
            dy,
        })
    }
}

/// How the transform frame works (SAI 2's 变换 modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XformKind {
    /// Scale, rotate and move (a bounding box with eight handles).
    Free,
    Scale,
    Rotate,
    /// Free deform / perspective: four corners.
    Deform,
    /// Grid warp.
    Grid,
}

impl XformKind {
    pub const ALL: [XformKind; 3] = [XformKind::Free, XformKind::Deform, XformKind::Grid];

    pub fn is_affine(self) -> bool {
        matches!(self, Self::Free | Self::Scale | Self::Rotate)
    }

    pub fn name(self) -> &'static str {
        match self {
            XformKind::Free => trc("变换方式", "自由变换"),
            XformKind::Scale => tr("缩放"),
            XformKind::Rotate => tr("旋转"),
            XformKind::Deform => tr("自由变形"),
            XformKind::Grid => tr("网格变形"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Inactive,
    /// Corner or edge handle of the box: which side moves (−1, 0, 1).
    Scale(i8, i8),
    Corner(usize),
    Node(usize),
    Move,
    Rotate,
}

/// A transform in progress (Ctrl+T). The frame is the source rectangle
/// `src`, in "local" edges `l, t, r, b` (relative to the source's center),
/// rotated by `angle` and moved by `shift`.
pub struct Transform {
    pub layer: LayerId,
    pub src: [f64; 4],
    pub nodes: Vec<sumi_core::linework::geometry::NodeRef>,
    pub box_mode: XformKind,
    edges: [f64; 4],
    angle: f64,
    shift: [f64; 2],
    /// Free deform: where the frame's corners are (clockwise from the
    /// top-left), `None` = the box.
    pub quad: Option<[Pos2; 4]>,
    pub perspective: f64,
    pub grid: Option<GridWarp>,
    pub drag: Option<(Handle, Pos2)>,
    /// The frame changed since the preview was made.
    pub dirty: bool,
    pub preview: Option<Preview>,
    pub throttle: Throttle,
    /// The last preview was made while dragging (drag kernel, view level):
    /// make the stationary one when the drag ends.
    pub preview_fast: bool,
    /// Computes raster previews in the background (`None` for vector
    /// layers, which are previewed synchronously).
    pub worker: Option<worker::Worker>,
    /// The stationary preview was requested and has not arrived yet.
    pub still_pending: bool,
    /// The pyramid level of the last drag preview requested.
    pub drag_level: Option<u32>,
}

impl Transform {
    pub fn new(layer: LayerId, b: (i32, i32, i32, i32)) -> Self {
        let src = [b.0, b.1, b.2, b.3].map(f64::from);
        let (cx, cy) = ((src[0] + src[2]) / 2.0, (src[1] + src[3]) / 2.0);
        Transform {
            layer,
            src,
            nodes: Vec::new(),
            box_mode: XformKind::Free,
            edges: [src[0] - cx, src[1] - cy, src[2] - cx, src[3] - cy],
            angle: 0.0,
            shift: [0.0, 0.0],
            quad: None,
            perspective: 0.0,
            grid: None,
            drag: None,
            dirty: false,
            preview: None,
            throttle: Throttle::default(),
            preview_fast: false,
            worker: None,
            still_pending: false,
            drag_level: None,
        }
    }

    pub fn kind(&self) -> XformKind {
        if self.grid.is_some() {
            XformKind::Grid
        } else if self.quad.is_some() {
            XformKind::Deform
        } else {
            self.box_mode
        }
    }

    /// The frame was not changed (applying it would do nothing).
    pub fn untouched(&self) -> bool {
        if let Some(g) = &self.grid {
            return *g == GridWarp::new(g.src, g.cols, g.rows, g.kind);
        }
        let [x0, y0, x1, y1] = self.src;
        if let Some(q) = self.quad {
            let home =
                [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| pos2(x as f32, y as f32));
            return q == home;
        }
        let [cx, cy] = self.center();
        self.angle == 0.0
            && self.shift == [0.0, 0.0]
            && self.edges == [x0 - cx, y0 - cy, x1 - cx, y1 - cy]
    }

    /// Switch to free deform, starting from the box's current corners.
    pub fn make_deform(&mut self) {
        if self.quad.is_none() {
            self.quad = Some(self.box_corners());
        }
    }

    /// Switch back from free deform to the box (the deform is dropped).
    pub fn make_box(&mut self) {
        if self.quad.take().is_some() {
            self.dirty = true;
        }
    }

    /// Put an untouched grid on the source.
    /// Turn the frame to `angle` (radians), as dragging the rotate handle
    /// does (for the self-test's timing).
    pub fn set_angle(&mut self, angle: f64) {
        self.angle = angle;
        self.dirty = true;
    }

    pub fn set_grid(&mut self, cols: usize, rows: usize, kind: GridKind) {
        self.quad = None;
        self.grid = Some(GridWarp::new(self.src, cols, rows, kind));
        self.dirty = true;
    }

    fn center(&self) -> [f64; 2] {
        [
            (self.src[0] + self.src[2]) / 2.0,
            (self.src[1] + self.src[3]) / 2.0,
        ]
    }

    /// Source point → result point (the box).
    pub fn matrix(&self) -> [f64; 6] {
        let [x0, y0, x1, y1] = self.src;
        let [l, t, r, b] = self.edges;
        let su = (r - l) / (x1 - x0).max(1e-9);
        let sv = (b - t) / (y1 - y0).max(1e-9);
        let (ou, ov) = (l - x0 * su, t - y0 * sv);
        let (s, c) = self.angle.sin_cos();
        let [cx, cy] = self.center();
        [
            c * su,
            -s * sv,
            c * ou - s * ov + cx + self.shift[0],
            s * su,
            c * sv,
            s * ou + c * ov + cy + self.shift[1],
        ]
    }

    pub fn warp(&self) -> Warp {
        match self.quad {
            None => Warp::Affine(self.matrix()),
            Some(q) => Warp::Quad {
                src: self.src,
                quad: q.map(|p| [f64::from(p.x), f64::from(p.y)]),
                perspective: self.perspective,
            },
        }
    }

    /// The pixels of the layer as this frame would make them.
    /// The preview shows the current frame: nothing requested or computing,
    /// and after a drag the stationary preview has arrived.
    pub fn preview_settled(&self) -> bool {
        !self.dirty
            && !self.still_pending
            && !(self.drag.is_none() && self.preview_fast)
            && self.worker.as_ref().is_none_or(|w| !w.busy())
    }

    /// What a background preview of this frame moves.
    pub fn target(&self) -> worker::Target {
        match &self.grid {
            Some(g) => worker::Target::Grid(g.clone()),
            None => worker::Target::Warp(self.warp()),
        }
    }

    pub fn run(&self, src: &Tiles, sel: &Mask, mode: Mode) -> Moved {
        match &self.grid {
            Some(g) => gridwarp::warp_pixels(src, sel, g, mode),
            None => transform::warp_pixels(src, sel, self.warp(), mode),
        }
    }

    /// The command that applies the frame.
    pub fn command(&self, mode: Mode, keep_line_width: bool) -> Option<Command> {
        if self.untouched() {
            return None;
        }
        Some(match (&self.grid, self.quad) {
            (Some(g), _) => Command::GridWarpLayer {
                layer: self.layer,
                grid: g.clone(),
                mode,
            },
            (None, Some(q)) => Command::WarpLayer {
                layer: self.layer,
                corners: q.map(|p| [f64::from(p.x), f64::from(p.y)]),
                perspective: self.perspective,
                source_rect: Some(self.src),
                mode,
            },
            (None, None) => Command::TransformLayer {
                layer: self.layer,
                matrix: Some(self.matrix()),
                scale_x: None,
                scale_y: None,
                rotate_degrees: None,
                translate_x: None,
                translate_y: None,
                center: None,
                nodes: self.nodes.clone(),
                keep_line_width,
                mode,
            },
        })
    }

    /// Local frame coordinates (u, v) → canvas.
    fn world(&self, u: f64, v: f64) -> Pos2 {
        let (s, c) = self.angle.sin_cos();
        let [cx, cy] = self.center();
        pos2(
            (cx + self.shift[0] + c * u - s * v) as f32,
            (cy + self.shift[1] + s * u + c * v) as f32,
        )
    }

    /// Canvas → local frame coordinates.
    fn local(&self, p: Pos2) -> [f64; 2] {
        let (s, c) = self.angle.sin_cos();
        let [cx, cy] = self.center();
        let (dx, dy) = (
            f64::from(p.x) - cx - self.shift[0],
            f64::from(p.y) - cy - self.shift[1],
        );
        [c * dx + s * dy, -s * dx + c * dy]
    }

    fn box_corners(&self) -> [Pos2; 4] {
        let [l, t, r, b] = self.edges;
        [
            self.world(l, t),
            self.world(r, t),
            self.world(r, b),
            self.world(l, b),
        ]
    }

    /// The frame's corners on the canvas, clockwise from the top-left.
    pub fn corners(&self) -> [Pos2; 4] {
        if let Some(g) = &self.grid {
            let (c, r) = (g.cols, g.rows);
            return [g.point(0, 0), g.point(c, 0), g.point(c, r), g.point(0, r)]
                .map(|p| pos2(p[0] as f32, p[1] as f32));
        }
        self.quad.unwrap_or_else(|| self.box_corners())
    }

    /// Handles and where they are on the canvas.
    pub fn handle_points(&self) -> Vec<(Handle, Pos2)> {
        if let Some(g) = &self.grid {
            return g
                .points
                .iter()
                .enumerate()
                .map(|(i, p)| (Handle::Node(i), pos2(p[0] as f32, p[1] as f32)))
                .collect();
        }
        if let Some(q) = self.quad {
            return (0..4).map(|i| (Handle::Corner(i), q[i])).collect();
        }
        let [l, t, r, b] = self.edges;
        let (mx, my) = ((l + r) / 2.0, (t + b) / 2.0);
        [
            (-1, -1, l, t),
            (0, -1, mx, t),
            (1, -1, r, t),
            (1, 0, r, my),
            (1, 1, r, b),
            (0, 1, mx, b),
            (-1, 1, l, b),
            (-1, 0, l, my),
        ]
        .into_iter()
        .map(|(hx, hy, u, v)| (Handle::Scale(hx, hy), self.world(u, v)))
        .collect()
    }

    /// A canvas point is inside the frame.
    pub fn contains(&self, p: Pos2) -> bool {
        let c = self.corners();
        let side = |a: Pos2, b: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        let s: Vec<f32> = (0..4).map(|i| side(c[i], c[(i + 1) % 4])).collect();
        s.iter().all(|&v| v >= 0.0) || s.iter().all(|&v| v <= 0.0)
    }

    /// What a press at canvas point `p` would grab; `radius` is the handle
    /// size in canvas pixels.
    pub fn hit_test(&self, p: Pos2, radius: f32) -> Handle {
        let near = self
            .handle_points()
            .into_iter()
            .filter(|(_, q)| q.distance(p) <= radius)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)));
        if let Some((h, _)) = near {
            // In rotation mode, edge and corner hits act as rotation handles.
            return if self.kind() == XformKind::Rotate {
                Handle::Rotate
            } else {
                h
            };
        }
        if self.contains(p) || self.quad.is_some() || self.grid.is_some() {
            Handle::Move
        } else if self.kind() == XformKind::Scale {
            Handle::Inactive
        } else {
            Handle::Rotate
        }
    }

    /// Press at `p`: what is grabbed. With `ctrl`, a box corner switches
    /// the frame to free deform (as in SAI).
    pub fn grab(&mut self, p: Pos2, radius: f32, ctrl: bool) -> Handle {
        let h = self.hit_test(p, radius);
        if let (Handle::Scale(hx, hy), true) = (h, ctrl && self.kind() == XformKind::Free)
            && hx != 0
            && hy != 0
        {
            self.make_deform();
            let i = match (hx, hy) {
                (-1, -1) => 0,
                (1, -1) => 1,
                (1, 1) => 2,
                _ => 3,
            };
            return Handle::Corner(i);
        }
        h
    }

    /// Drag `handle` from `from` to `to` (canvas). `keep_ratio` (Shift)
    /// keeps the width:height ratio when a box corner is dragged.
    pub fn drag_to(&mut self, handle: Handle, from: Pos2, to: Pos2, keep_ratio: bool) {
        let d = to - from;
        self.dirty = true;
        if let Some(g) = self.grid.as_mut() {
            match handle {
                Handle::Node(i) => {
                    if let Some(p) = g.points.get_mut(i) {
                        *p = [f64::from(to.x), f64::from(to.y)];
                    }
                }
                _ => {
                    for p in &mut g.points {
                        p[0] += f64::from(d.x);
                        p[1] += f64::from(d.y);
                    }
                }
            }
            return;
        }
        if let Some(q) = self.quad.as_mut() {
            match handle {
                Handle::Corner(i) => q[i] = to,
                _ => q.iter_mut().for_each(|p| *p += d),
            }
            return;
        }
        match handle {
            Handle::Inactive | Handle::Corner(_) | Handle::Node(_) => {}
            Handle::Move => {
                self.shift[0] += f64::from(d.x);
                self.shift[1] += f64::from(d.y);
            }
            Handle::Rotate => {
                let [l, t, r, b] = self.edges;
                let mid = self.world((l + r) / 2.0, (t + b) / 2.0);
                let a0 = f64::from(from.y - mid.y).atan2(f64::from(from.x - mid.x));
                let a1 = f64::from(to.y - mid.y).atan2(f64::from(to.x - mid.x));
                self.angle += a1 - a0;
                // the middle of the frame stays in place
                let after = self.world((l + r) / 2.0, (t + b) / 2.0);
                self.shift[0] += f64::from(mid.x - after.x);
                self.shift[1] += f64::from(mid.y - after.y);
            }
            Handle::Scale(hx, hy) => {
                let [mut u, mut v] = self.local(to);
                if keep_ratio && hx != 0 && hy != 0 {
                    let (w0, h0) = (self.src[2] - self.src[0], self.src[3] - self.src[1]);
                    let fu = if hx < 0 { self.edges[2] } else { self.edges[0] };
                    let fv = if hy < 0 { self.edges[3] } else { self.edges[1] };
                    let s = ((u - fu).abs() / w0.max(1e-9)).max((v - fv).abs() / h0.max(1e-9));
                    let sign = |x: f64, h: i8| if x == 0.0 { f64::from(h) } else { x.signum() };
                    u = fu + sign(u - fu, hx) * s * w0;
                    v = fv + sign(v - fv, hy) * s * h0;
                }
                match hx {
                    -1 => self.edges[0] = u,
                    1 => self.edges[2] = u,
                    _ => {}
                }
                match hy {
                    -1 => self.edges[1] = v,
                    1 => self.edges[3] = v,
                    _ => {}
                }
            }
        }
    }

    /// Cursor for hovering `handle`.
    pub fn cursor(handle: Handle) -> egui::CursorIcon {
        match handle {
            Handle::Scale(0, _) => egui::CursorIcon::ResizeVertical,
            Handle::Scale(_, 0) => egui::CursorIcon::ResizeHorizontal,
            Handle::Scale(hx, hy) if hx == hy => egui::CursorIcon::ResizeNwSe,
            Handle::Scale(..) => egui::CursorIcon::ResizeNeSw,
            Handle::Corner(_) | Handle::Node(_) => egui::CursorIcon::Crosshair,
            Handle::Inactive => egui::CursorIcon::Default,
            Handle::Move => egui::CursorIcon::Move,
            Handle::Rotate => egui::CursorIcon::Alias,
        }
    }

    /// Draw the frame and its handles.
    pub fn paint(&self, painter: &egui::Painter, area: Rect, view: &View) {
        let s = |p: Pos2| view.to_screen(area, p);
        let outline = |pts: Vec<Pos2>, closed: bool| {
            let mk = |w: f32, c: Color32| {
                if closed {
                    Shape::closed_line(pts.clone(), Stroke::new(w, c))
                } else {
                    Shape::line(pts.clone(), Stroke::new(w, c))
                }
            };
            [
                mk(3.0, Color32::WHITE),
                mk(1.0, Color32::from_rgb(20, 60, 160)),
            ]
        };
        if let Some(g) = &self.grid {
            for line in g.guide_lines(8) {
                let pts = line
                    .iter()
                    .map(|p| s(pos2(p[0] as f32, p[1] as f32)))
                    .collect();
                painter.extend(outline(pts, false));
            }
        } else {
            painter.extend(outline(self.corners().map(s).to_vec(), true));
        }
        for (_, p) in self.handle_points() {
            let r = Rect::from_center_size(s(p), egui::vec2(8.0, 8.0));
            painter.rect_filled(r, 0.0, Color32::WHITE);
            painter.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, Color32::from_rgb(20, 60, 160)),
                egui::StrokeKind::Inside,
            );
        }
    }
}
