//! 钢笔图层 (SAI's linework layer, `liwk`) and 形状图层 (shape layer,
//! `shap`): layers whose content is vector objects, drawn into the layer's
//! tiles whenever they change.
//!
//! The objects follow SAI 2's model ([`model`]): a shape has paths, a path
//! has nodes with handles and pressure, a node has pressure points. A pen
//! line is a shape with one path, drawn with the brush engine along the
//! curve ([`curve::sample_path`], GrazySAI `docs/11-linework-shapes.md` §5);
//! a figure is a shape whose paths are filled ([`fill`]).
//!
//! The layer keeps the objects in [`Linework`] (shared, copy-on-write) and
//! the drawn result in its ordinary tiles, so compositing, saving pixels,
//! merging and the paper texture treat it like any raster layer. Painting,
//! filters and pixel moves refuse it (it is not raster), as in SAI.

mod compact;
pub mod curve;
pub mod cut;
pub mod fill;
pub mod geometry;
pub mod model;
pub mod pressure;
pub use pressure::{PressureChange, PressureChannel, PressureEdit};
pub mod vectorize;
pub mod ver1;

use std::collections::{HashMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::brush::{BrushParams, HARDNESS_STEPS, StrokePoint, ToolKind};
use crate::color::Color;
use crate::layer::{Layer, PaperTexture};
use crate::stroke::StrokeBuilder;
use crate::tile::{Tile, TileKey, tile_key};

pub use model::{
    ControlPoint, CurveType, InkStyle, LineSymmetry, LineworkKind, Path, PressurePoint, Pt, Shape,
    Style,
};

/// Distance between the points a pen line is drawn through (SAI and
/// GrazySAI: a quarter pixel).
const SAMPLE_STEP: f64 = 0.25;
/// The brush engine's largest size.
pub(crate) const MAX_SIZE: f32 = 1000.0;

/// The vector content of a 钢笔图层 or 形状图层. `shapes` is the stacking
/// order, bottom first.
#[derive(Clone, Debug, PartialEq)]
pub struct Linework {
    pub kind: LineworkKind,
    pub shapes: Vec<Shape>,
}

/// The look of a new pen line (SAI's pen tool settings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PenStyle {
    #[serde(default = "black")]
    pub color: Color,
    /// Line width (diameter) in pixels at full pressure, 0.1..=1000.
    #[serde(default = "default_size")]
    pub size: f32,
    /// 画笔浓度 0..=1.
    #[serde(default = "one")]
    pub density: f32,
    /// 最小大小: width at zero pressure as a fraction of `size`, 0..=1.
    #[serde(default)]
    pub min_size: f32,
    /// 最小浓度: density at zero pressure as a fraction of `density`,
    /// 0..=1 (1 = density does not follow pressure).
    #[serde(default = "one")]
    pub min_density: f32,
    /// Edge hardness step 0..=4 (SAI's five buttons, 4 = hardest).
    #[serde(default = "hardest")]
    pub hardness: u8,
    /// 图层纸张质感的影响: how strongly the layer's paper texture shows in
    /// the line, 0..=1 (only when the paper is set to 应用到钢笔线).
    #[serde(default = "one")]
    pub paper: f32,
    /// A binary line (SAI's 二值 pen tools): no anti-aliasing.
    #[serde(default)]
    pub binary: bool,
}

/// How a new line's curve is made (SAI's 曲线的方式).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PenCurve {
    /// SAI 2's smooth curve.
    #[default]
    Normal,
    /// Cubic Bézier with editable handles.
    Bezier,
    /// "Ver.1 兼容": SAI 1's curve (the Ver.1 pen tools).
    Ver1,
}

/// The figures of SAI's 形状 tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FigureKind {
    #[default]
    Rectangle,
    Ellipse,
    Triangle,
}

/// A figure in the box `rect` = [x0, y0, x1, y1] as SAI's templates make it
/// (GrazySAI, from SAI's files): rectangle and triangle are sharp nodes
/// around the centre, the ellipse four Bézier nodes on its axes with
/// handles 0.5523 of the half axis. The path's offset is the centre.
pub fn figure_path(kind: FigureKind, rect: [f64; 4], id: u32) -> Path {
    let (cx, cy) = ((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0);
    let (rx, ry) = (
        (rect[2] - rect[0]).abs() / 2.0,
        (rect[3] - rect[1]).abs() / 2.0,
    );
    let mut next = 0;
    let mut cp = |point: Pt, handle_in: Pt, handle_out: Pt, pointed: bool| {
        next += 1;
        ControlPoint {
            id: next,
            point,
            handle_in,
            handle_out,
            weight: 0.0,
            second: 0.0,
            pointed,
            rest: [0; 3],
            pressure: Vec::new(),
        }
    };
    let (curve, points) = match kind {
        FigureKind::Rectangle => (
            CurveType::Normal,
            [[-rx, -ry], [rx, -ry], [rx, ry], [-rx, ry]]
                .into_iter()
                .map(|p| cp(p, p, p, true))
                .collect(),
        ),
        FigureKind::Triangle => (
            CurveType::Normal,
            [[0.0, -ry], [rx, ry], [-rx, ry]]
                .into_iter()
                .map(|p| cp(p, p, p, true))
                .collect(),
        ),
        FigureKind::Ellipse => {
            const K: f64 = 0.552_284_749_830_793_6;
            let (kx, ky) = (rx * K, ry * K);
            (
                CurveType::Bezier,
                vec![
                    cp([0.0, -ry], [-kx, -ry], [kx, -ry], false),
                    cp([rx, 0.0], [rx, -ky], [rx, ky], false),
                    cp([0.0, ry], [kx, ry], [-kx, ry], false),
                    cp([-rx, 0.0], [-rx, ky], [-rx, -ky], false),
                ],
            )
        }
    };
    Path {
        id,
        next_in_layer: 0,
        offset: [cx, cy],
        curve,
        closed: true,
        rest: [0; 2],
        points,
    }
}

/// Pen layers considered by the SAI 2 line eraser.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PenLayerScope {
    #[default]
    Current,
    Group,
    All,
}

/// Layer choices recorded with a line eraser gesture.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PenEraseScopes {
    #[serde(default)]
    pub scope: PenLayerScope,
    /// Omit to follow the erase target.
    #[serde(default)]
    pub intersection_source: Option<PenLayerScope>,
    /// Additionally selected pen layers when the scope is current.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<crate::LayerId>,
}

/// How much of a touched line SAI's 修正液 removes (扩大擦除).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EraseExtent {
    /// 接触处: only where the eraser went.
    #[default]
    Touched,
    /// 到交点: from where it touched to the nearest crossings with other
    /// lines (or the ends).
    Intersection,
    /// 整条线: the whole line.
    Whole,
}

/// sumi's own style property for binary lines (SAI skips unknown style
/// properties by their length, so it shows them anti-aliased).
const BINARY_TAG: [u8; 4] = *b"sbin";

/// Whether a line is binary (drawn without anti-aliasing).
pub fn is_binary(st: &InkStyle) -> bool {
    st.extra.iter().any(|p| p.tag == BINARY_TAG)
}

/// Make a line binary or not.
pub fn set_binary(st: &mut InkStyle, on: bool) {
    st.extra.retain(|p| p.tag != BINARY_TAG);
    if on {
        st.extra.push(model::RawProp {
            tag: BINARY_TAG,
            body: vec![1, 0, 0, 0],
        });
    }
}

fn black() -> Color {
    Color::BLACK
}
fn default_size() -> f32 {
    3.0
}
fn one() -> f32 {
    1.0
}
fn hardest() -> u8 {
    4
}

impl Default for PenStyle {
    fn default() -> Self {
        PenStyle {
            color: Color::BLACK,
            size: default_size(),
            density: 1.0,
            min_size: 0.0,
            min_density: 1.0,
            hardness: 4,
            paper: 1.0,
            binary: false,
        }
    }
}

impl PenStyle {
    pub fn validate(&self) -> crate::Result<()> {
        let ok = |v: f32, lo: f32, hi: f32| v.is_finite() && (lo..=hi).contains(&v);
        if !ok(self.size, 0.1, MAX_SIZE)
            || !ok(self.density, 0.0, 1.0)
            || !ok(self.min_size, 0.0, 1.0)
            || !ok(self.min_density, 0.0, 1.0)
            || !ok(self.paper, 0.0, 1.0)
            || self.hardness > 4
        {
            return Err(crate::Error::Invalid(format!(
                "pen style out of range (size 0.1..=1000, density / min_size / min_density / paper 0..=1, hardness 0..=4): {self:?}"
            )));
        }
        Ok(())
    }

    /// The file style of a line drawn with these settings.
    pub fn ink(&self) -> InkStyle {
        let [r, g, b] = self.color.0;
        let mut st = InkStyle {
            color: model::color_from_rgba8([r, g, b, 255]),
            size: self.size,
            density: self.density,
            // minimum density, paper influence and sharpness, in this order
            params: [self.min_density, self.paper, 0.0],
            hardness: u32::from(self.hardness),
            // as a new line is written: byte 6 = 100 %, flag 0 set
            inko_tail: [100, 0],
            ..InkStyle::default()
        };
        set_binary(&mut st, self.binary);
        st
    }

    /// Pen pressure → the node weight (the line width follows it).
    pub fn weight(&self, pressure: f64) -> f64 {
        let m = f64::from(self.min_size);
        m + (1.0 - m) * pressure.clamp(0.0, 1.0)
    }
}

/// A pressure value part way to the next node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PressureMark {
    /// File record ID on this segment, returned by get_pen_paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    /// Independent density pressure. Older commands supplied only width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_pressure: Option<f32>,
    /// Fraction of the segment's length, 0..=1.
    pub at: f64,
    pub pressure: f32,
}

/// A node of a pen path in canvas pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PenNode {
    /// Stable file ID within this path, returned by get_pen_paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_pressure: Option<f32>,
    pub x: f64,
    pub y: f64,
    /// Incoming handle in absolute canvas coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_in: Option<[f64; 2]>,
    /// Outgoing handle in absolute canvas coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_out: Option<[f64; 2]>,
    /// The line width here as a fraction of the line's size, 0..=5
    /// (default 1).
    #[serde(default = "one_f32")]
    pub pressure: f32,
    /// A sharp corner (the curve does not round off here).
    #[serde(default)]
    pub sharp: bool,
    /// Pressure changes between this node and the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pressure_points: Vec<PressureMark>,
}

fn one_f32() -> f32 {
    1.0
}

impl PenNode {
    pub fn at(x: f64, y: f64) -> Self {
        PenNode {
            id: None,
            density_pressure: None,
            x,
            y,
            handle_in: None,
            handle_out: None,
            pressure: 1.0,
            sharp: false,
            pressure_points: Vec::new(),
        }
    }
}

/// What the outside world sees of a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PenPathInfo {
    /// Zero-based indices of fixed deformation anchors.
    #[serde(default)]
    pub deform_anchors: Vec<usize>,
    pub id: u32,
    pub closed: bool,
    /// Pen lines: color and width; figures: fill color.
    pub color: Color,
    pub size: Option<f32>,
    pub nodes: Vec<PenNode>,
    /// [min x, min y, max x, max y] of the curve (with its handles).
    pub bounds: Option<[f64; 4]>,
}

impl Linework {
    pub fn new(kind: LineworkKind) -> Self {
        Linework {
            kind,
            shapes: Vec::new(),
        }
    }

    /// Read a `.sai2` `liwk` / `shap` block. The objects are put in their
    /// stacking order (the `next` chain, then any the chain misses in file
    /// order).
    pub fn from_file(data: &[u8], kind: LineworkKind) -> Result<Self, String> {
        let shapes = model::parse(data, kind)?;
        Ok(Linework {
            kind,
            shapes: chain_order(shapes),
        })
    }

    /// The `.sai2` block (without alignment padding).
    pub fn to_file(&self) -> Vec<u8> {
        model::write(&self.shapes, self.kind)
    }

    pub fn path_count(&self) -> usize {
        self.shapes.iter().map(|s| s.paths.len()).sum()
    }

    /// (shape index, path index) of a path id.
    pub fn find_path(&self, id: u32) -> Option<(usize, usize)> {
        self.shapes
            .iter()
            .enumerate()
            .find_map(|(si, s)| s.paths.iter().position(|p| p.id == id).map(|pi| (si, pi)))
    }

    pub fn can_materialize_path(&self, id: u32) -> bool {
        self.find_path(id)
            .is_some_and(|(i, _)| self.shapes[i].has_symmetry_copies())
    }

    pub fn path_info(&self, id: u32) -> Option<PenPathInfo> {
        let (si, pi) = self.find_path(id)?;
        let s = &self.shapes[si];
        Some(info(s, &s.paths[pi]))
    }

    /// Every path, bottom to top.
    pub fn paths(&self) -> Vec<PenPathInfo> {
        self.shapes
            .iter()
            .flat_map(|s| s.paths.iter().map(move |p| info(s, p)))
            .collect()
    }

    /// The topmost path whose line passes within `reach` px of `p` (plus
    /// half its width); figures: whose area contains `p` or whose outline
    /// is within `reach`.
    pub fn hit_path(&self, p: Pt, reach: f64) -> Option<u32> {
        for s in self.shapes.iter().rev() {
            let half = match &s.style {
                Style::Ink(st) => f64::from(st.size) / 2.0,
                Style::Fill { .. } => 0.0,
            };
            for path in s.paths.iter().rev() {
                // most lines are far away: their box tells
                if !near_box(path, p, reach + half) {
                    continue;
                }
                let nodes = abs_nodes(path);
                if let Some((d, _, _)) = curve::nearest(&nodes, path.closed, p)
                    && d <= reach + half
                {
                    return Some(path.id);
                }
            }
            if matches!(s.style, Style::Fill { .. })
                && s.paths.iter().any(|path| near_box(path, p, 0.0))
                && let Some(c) = fill::fill(&outlines(s), None)
            {
                let (x, y) = (p[0].floor() as i32 - c.x0, p[1].floor() as i32 - c.y0);
                if x >= 0
                    && y >= 0
                    && (x as usize) < c.width
                    && (y as usize) < c.height
                    && c.alpha[y as usize * c.width + x as usize] > 0.5
                    && let Some(first) = s.paths.first()
                {
                    return Some(first.id);
                }
            }
        }
        None
    }

    /// The node nearest to `p` within `reach` on the topmost path that has
    /// one: (path id, node index).
    pub fn hit_node(&self, p: Pt, reach: f64) -> Option<(u32, usize)> {
        let mut best: Option<(f64, u32, usize)> = None;
        for s in self.shapes.iter().rev() {
            for path in s.paths.iter().rev() {
                if !near_box(path, p, reach) {
                    continue;
                }
                let nodes = abs_nodes(path);
                if let Some(i) = curve::nearest_node(&nodes, p, reach) {
                    let q = nodes[i].point;
                    let d = (q[0] - p[0]).hypot(q[1] - p[1]);
                    if best.is_none_or(|b| d < b.0 - 1e-9) {
                        best = Some((d, path.id, i));
                    }
                }
            }
        }
        best.map(|(_, id, i)| (id, i))
    }

    /// Canvas bounds of what a shape draws: its curves plus half the line
    /// width and a pixel of edge.
    pub fn shape_bounds(shape: &Shape) -> Option<[f64; 4]> {
        let grow = match &shape.style {
            Style::Ink(st) => {
                let factor = shape
                    .paths
                    .iter()
                    .map(path_width_factor)
                    .fold(1.0, f32::max);
                f64::from((st.size * factor).min(MAX_SIZE)) / 2.0 + 2.0
            }
            Style::Fill { .. } => 2.0,
        };
        let mut out: Option<[f64; 4]> = None;
        for p in &shape.paths {
            if let Some(b) = curve::bounds(&abs_nodes(p)) {
                out = Some(match out {
                    None => b,
                    Some(o) => [
                        o[0].min(b[0]),
                        o[1].min(b[1]),
                        o[2].max(b[2]),
                        o[3].max(b[3]),
                    ],
                });
            }
        }
        out.map(|mut b| {
            if let Some(symmetry) = shape_symmetry(shape) {
                let original = b;
                for copy in 1..symmetry.copies() {
                    for p in [
                        [original[0], original[1]],
                        [original[0], original[3]],
                        [original[2], original[1]],
                        [original[2], original[3]],
                    ] {
                        let q = symmetry.transform(p, copy);
                        b = [
                            b[0].min(q[0]),
                            b[1].min(q[1]),
                            b[2].max(q[0]),
                            b[3].max(q[1]),
                        ];
                    }
                }
            }
            [b[0] - grow, b[1] - grow, b[2] + grow, b[3] + grow]
        })
    }

    /// Tiles a shape draws on.
    pub fn shape_tiles(shape: &Shape) -> HashSet<TileKey> {
        let mut out = HashSet::new();
        if let Some((a, z)) = Self::shape_tile_bounds(shape) {
            for ty in a.1..=z.1 {
                for tx in a.0..=z.0 {
                    out.insert((tx, ty));
                }
            }
        }
        out
    }

    fn shape_tile_bounds(shape: &Shape) -> Option<(TileKey, TileKey)> {
        let b = Self::shape_bounds(shape)?;
        let clamp = |v: f64| v.clamp(-1e7, 1e7) as i32;
        Some((
            tile_key(clamp(b[0].floor()), clamp(b[1].floor())),
            tile_key(clamp(b[2].ceil()), clamp(b[3].ceil())),
        ))
    }

    fn hits_tiles(shape: &Shape, only: &HashSet<TileKey>) -> bool {
        if only.is_empty() {
            return false;
        }
        let Some((a, z)) = Self::shape_tile_bounds(shape) else {
            return false;
        };
        // Test the same inclusive rectangle as shape_tiles. A local edit no
        // longer builds and discards a hash set for every line in the layer.
        let area = i64::from(z.0 - a.0 + 1) * i64::from(z.1 - a.1 + 1);
        if area < only.len() as i64 {
            (a.1..=z.1).any(|y| (a.0..=z.0).any(|x| only.contains(&(x, y))))
        } else {
            only.iter()
                .any(|&(x, y)| (a.0..=z.0).contains(&x) && (a.1..=z.1).contains(&y))
        }
    }

    /// Draw the layer: every object in stacking order, on an empty layer.
    /// With `only`, just the objects reaching those tiles, and only those
    /// tiles are returned (missing ones are empty).
    /// Draw one more object on top of what the layer shows (`base`, the
    /// layer's tiles): the same pixels a full [`Self::render`] with the
    /// object last gives, without drawing the others again. Returns the
    /// tiles the object reaches (inside the canvas).
    pub fn draw_on_top(
        shape: &Shape,
        base: &HashMap<TileKey, Tile>,
        size: (u32, u32),
        paper: Option<&PaperTexture>,
    ) -> HashMap<TileKey, Tile> {
        let mut scratch = Layer::new(0, "");
        scratch.tiles = base.clone();
        scratch.props.paper = paper.filter(|p| p.flag != 0 && p.strength > 0).cloned();
        match &shape.style {
            Style::Ink(st) => {
                for p in &shape.paths {
                    draw_line(&mut scratch, st, p, size, usize::MAX);
                }
            }
            Style::Fill { color, .. } => draw_fill(&mut scratch, shape, color, size),
        }
        let (tw, th) = (
            size.0.div_ceil(crate::tile::TILE as u32) as i32,
            size.1.div_ceil(crate::tile::TILE as u32) as i32,
        );
        let mut out = HashMap::new();
        for k in Self::shape_tiles(shape) {
            if !((0..tw).contains(&k.0) && (0..th).contains(&k.1)) {
                continue;
            }
            if let Some(t) = scratch.tiles.remove(&k)
                && !t.is_empty()
            {
                out.insert(k, t);
            }
        }
        out
    }

    ///
    /// `paper` is the layer's paper texture: lines show it (by their
    /// `params[1]`) when it is set to 应用到钢笔线 (SAI: `ptex` flag).
    pub fn render(
        &self,
        size: (u32, u32),
        only: Option<&HashSet<TileKey>>,
        paper: Option<&PaperTexture>,
    ) -> HashMap<TileKey, Tile> {
        self.render_with_tile_limit(size, only, paper, usize::MAX)
            .expect("unlimited tile count")
    }

    /// Render with a ceiling on the number of distinct tiles in the scratch layer.
    pub fn render_with_tile_limit(
        &self,
        size: (u32, u32),
        only: Option<&HashSet<TileKey>>,
        paper: Option<&PaperTexture>,
        max_tiles: usize,
    ) -> Option<HashMap<TileKey, Tile>> {
        let mut scratch = Layer::new(0, "");
        scratch.props.paper = paper.filter(|p| p.flag != 0 && p.strength > 0).cloned();
        if self.kind == LineworkKind::Ink
            && self.shapes.len() >= 64
            && only.is_none()
            && scratch.props.paper.is_none()
            && compact_canvas(size, max_tiles)
        {
            render_parallel(&mut scratch, &self.shapes, size, max_tiles)?;
        } else {
            for s in &self.shapes {
                if let Some(only) = only
                    && !Self::hits_tiles(s, only)
                {
                    continue;
                }
                if !draw_shape(&mut scratch, s, size, max_tiles) {
                    return None;
                }
            }
        }
        let mut tiles = scratch.tiles;
        tiles.retain(|k, t| only.is_none_or(|o| o.contains(k)) && !t.is_empty());
        Some(tiles)
    }
}

impl Linework {
    /// The whole vector transformation frame, including off-canvas geometry.
    pub fn transform_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        self.shapes
            .iter()
            .filter_map(Self::shape_bounds)
            .map(|b| {
                (
                    b[0].floor() as i32,
                    b[1].floor() as i32,
                    b[2].ceil() as i32,
                    b[3].ceil() as i32,
                )
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    }

    /// Move each path offset and each active symmetry center by the same delta.
    pub fn translated(&self, dx: f64, dy: f64) -> Linework {
        let mut moved = self.clone();
        for shape in &mut moved.shapes {
            let symmetry = match &mut shape.style {
                Style::Ink(style) => &mut style.symmetry,
                Style::Fill { symmetry, .. } => symmetry,
            };
            if let Some(s) = symmetry.as_mut().filter(|s| s.count != 0) {
                s.center[0] += dx;
                s.center[1] += dy;
            }
            for path in &mut shape.paths {
                path.offset[0] += dx;
                path.offset[1] += dy;
            }
        }
        moved
    }

    /// The objects moved by an affine matrix (source → result: `x' = m0·x +
    /// m1·y + m2`, `y' = m3·x + m4·y + m5`). Line widths scale with the
    /// square root of the area change when `widths` is set. This is sumi's
    /// approximation. SAI 2's exact width factor for nonuniform scaling is unconfirmed.
    pub fn transformed(&self, m: [f64; 6], widths: bool) -> Linework {
        let at = |p: Pt| {
            [
                m[0] * p[0] + m[1] * p[1] + m[2],
                m[3] * p[0] + m[4] * p[1] + m[5],
            ]
        };
        let lin = |p: Pt| [m[0] * p[0] + m[1] * p[1], m[3] * p[0] + m[4] * p[1]];
        let k = (m[0] * m[4] - m[1] * m[3]).abs().sqrt() as f32;
        let mut out = self.clone();
        for s in &mut out.shapes {
            // Transform the symmetry stored on each figure.
            let symmetry = match &mut s.style {
                Style::Ink(ink) => &mut ink.symmetry,
                Style::Fill { symmetry, .. } => symmetry,
            };
            if let Some(r) = symmetry
                && r.count != 0
            {
                r.center = at(r.center);
                // Resolution changes scale only the centre.
                if !(m[0] > 0. && m[4] > 0. && m[1] == 0. && m[3] == 0.) {
                    let (sin, cos) = r.angle.sin_cos();
                    let [x, y] = lin([cos, sin]);
                    r.angle = y.atan2(x);
                }
            }
            if widths && let Style::Ink(st) = &mut s.style {
                let size = (st.size * k).clamp(0.1, 5000.0);
                // An imported default width may have no inkd property yet.
                st.has_inkd |= size != st.size;
                st.size = size;
            }
            for p in &mut s.paths {
                // offsets move with the whole matrix, relative points with
                // its linear part
                p.offset = at(p.offset);
                for cp in &mut p.points {
                    cp.point = lin(cp.point);
                    cp.handle_in = lin(cp.handle_in);
                    cp.handle_out = lin(cp.handle_out);
                }
            }
        }
        out
    }
}

/// Order shapes by their `next` chain (head = the one no other points to).
fn chain_order(shapes: Vec<Shape>) -> Vec<Shape> {
    let ids: HashMap<u32, usize> = shapes.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let pointed: HashSet<u32> = shapes.iter().map(|s| s.next).filter(|&n| n != 0).collect();
    let mut order = Vec::with_capacity(shapes.len());
    let mut used = vec![false; shapes.len()];
    if let Some(head) = shapes.iter().position(|s| !pointed.contains(&s.id)) {
        let mut at = Some(head);
        while let Some(i) = at {
            if used[i] {
                break; // a loop in the chain
            }
            used[i] = true;
            order.push(i);
            at = ids.get(&shapes[i].next).copied();
        }
    }
    order.extend((0..shapes.len()).filter(|&i| !used[i]));
    let mut slots: Vec<Option<Shape>> = shapes.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

/// A path's box (points and handles, canvas pixels), without allocating.
pub fn path_box(p: &Path) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for c in &p.points {
        for q in [c.point, c.handle_in, c.handle_out] {
            let (x, y) = (q[0] + p.offset[0], q[1] + p.offset[1]);
            b = Some(match b {
                None => [x, y, x, y],
                Some(o) => [o[0].min(x), o[1].min(y), o[2].max(x), o[3].max(y)],
            });
        }
    }
    b
}

/// Whether `p` can be within `reach` of the path (its box grown by it).
pub fn near_box(path: &Path, p: Pt, reach: f64) -> bool {
    path_box(path).is_some_and(|b| {
        p[0] >= b[0] - reach && p[0] <= b[2] + reach && p[1] >= b[1] - reach && p[1] <= b[3] + reach
    })
}

/// A path's nodes in canvas coordinates.
pub fn abs_nodes(p: &Path) -> Vec<curve::Node> {
    let at = |q: Pt| [q[0] + p.offset[0], q[1] + p.offset[1]];
    p.points
        .iter()
        .map(|c| curve::Node {
            point: at(c.point),
            handle_in: at(c.handle_in),
            handle_out: at(c.handle_out),
        })
        .collect()
}

fn info(s: &Shape, p: &Path) -> PenPathInfo {
    let (color, size) = match &s.style {
        Style::Ink(st) => (st.color, Some(st.size)),
        Style::Fill { color, .. } => (*color, None),
    };
    let [r, g, b, _] = model::color_to_rgba8(&color);
    PenPathInfo {
        id: p.id,
        closed: p.closed,
        color: Color([r, g, b]),
        size,
        nodes: pen_nodes(p),
        deform_anchors: p
            .points
            .iter()
            .enumerate()
            .filter_map(|(i, cp)| cp.deform_anchor().then_some(i))
            .collect(),
        bounds: curve::bounds(&abs_nodes(p)),
    }
}

/// A path's nodes as [`PenNode`]s.
pub fn pen_nodes(p: &Path) -> Vec<PenNode> {
    p.points
        .iter()
        .map(|c| PenNode {
            id: Some(c.id),
            density_pressure: Some(c.second),
            x: c.point[0] + p.offset[0],
            y: c.point[1] + p.offset[1],
            handle_in: (p.curve == CurveType::Bezier)
                .then(|| [c.handle_in[0] + p.offset[0], c.handle_in[1] + p.offset[1]]),
            handle_out: (p.curve == CurveType::Bezier)
                .then(|| [c.handle_out[0] + p.offset[0], c.handle_out[1] + p.offset[1]]),
            pressure: c.weight,
            sharp: c.pointed,
            pressure_points: c
                .pressure
                .iter()
                .map(|q| PressureMark {
                    id: Some(q.id),
                    density_pressure: Some(q.second),
                    at: q.pos,
                    pressure: q.weight,
                })
                .collect(),
        })
        .collect()
}

fn available_ids(ids: &[u32]) -> impl Iterator<Item = u32> {
    let max = ids.iter().copied().max().unwrap_or(0);
    let taken: HashSet<_> = ids.iter().copied().collect();
    (max..u32::MAX)
        .map(|id| id + 1)
        .chain((1..=max).filter(move |id| !taken.contains(id)))
}

/// Rebuild a path's nodes from [`PenNode`]s, keeping its id, offset and
/// unknown bytes. Explicit handles select Bézier; missing handles use the
/// automatic curve as a fallback. Without handles, Bézier becomes Normal.
pub fn set_nodes(p: &mut Path, nodes: &[PenNode]) {
    let pts: Vec<Pt> = nodes.iter().map(|n| [n.x, n.y]).collect();
    let pointed: Vec<bool> = nodes.iter().map(|n| n.sharp).collect();
    if nodes
        .iter()
        .any(|n| n.handle_in.is_some() || n.handle_out.is_some())
    {
        p.curve = CurveType::Bezier;
    } else if !matches!(p.curve, CurveType::Ver1) {
        p.curve = CurveType::Normal;
    }
    let handles = if p.curve == CurveType::Ver1 {
        curve::ver1_handles(&pts, &pointed, p.closed)
    } else {
        curve::normal_handles(&pts, &pointed, p.closed)
    };
    if p.points.is_empty() && !pts.is_empty() {
        p.offset = pts[0];
    }
    let off = p.offset;
    let rel = |q: Pt| [q[0] - off[0], q[1] - off[1]];
    // Older commands address records by index. With IDs, new nodes inserted
    // in the middle must not take the ID or unknown bytes of a surviving node.
    let old = std::mem::take(&mut p.points);
    let positional = nodes.iter().all(|n| n.id.is_none());
    // A 0.5.0 journal has neither native IDs nor density values. Its
    // set_nodes command wrote the same pressure to both fields.
    let legacy_pressure = positional
        && nodes.iter().all(|n| {
            n.density_pressure.is_none()
                && n.pressure_points
                    .iter()
                    .all(|q| q.id.is_none() && q.density_pressure.is_none())
        });
    let old_ids: Vec<_> = old.iter().map(|c| c.id).collect();
    let mut free = available_ids(&old_ids);
    let mut old: HashMap<_, _> = old.into_iter().map(|c| (c.id, c)).collect();
    for (i, n) in nodes.iter().enumerate() {
        let id =
            n.id.or_else(|| old_ids.get(i).copied().filter(|_| positional));
        let previous = id.and_then(|id| old.remove(&id));
        let mut cp = previous.unwrap_or_else(|| {
            let id = free.next().expect("node ID space exhausted");
            ControlPoint {
                id,
                point: [0.0; 2],
                handle_in: [0.0; 2],
                handle_out: [0.0; 2],
                weight: 1.0,
                second: n.pressure.clamp(0.0, 1.0),
                pointed: false,
                rest: [0; 3],
                pressure: Vec::new(),
            }
        });
        let (hi, ho) = handles[i];
        cp.point = rel(pts[i]);
        cp.handle_in = rel(n.handle_in.unwrap_or(hi));
        cp.handle_out = rel(n.handle_out.unwrap_or(ho));
        cp.weight = n.pressure.max(0.0);
        if let Some(v) = n
            .density_pressure
            .or_else(|| legacy_pressure.then_some(cp.weight.min(1.0)))
        {
            cp.second = v;
        }
        cp.pointed = n.sharp;
        let old_pp = std::mem::take(&mut cp.pressure);
        let positional = n.pressure_points.iter().all(|m| m.id.is_none());
        let ids: Vec<_> = old_pp.iter().map(|q| q.id).collect();
        let mut free_marks = available_ids(&ids);
        let mut old_pp: HashMap<_, _> = old_pp.into_iter().map(|q| (q.id, q)).collect();
        let mut marks: Vec<&PressureMark> = n.pressure_points.iter().collect();
        marks.sort_by(|a, b| a.at.total_cmp(&b.at));
        cp.pressure = marks
            .into_iter()
            .enumerate()
            .map(|(k, m)| {
                let id = m.id.or_else(|| ids.get(k).copied().filter(|_| positional));
                let mut q = id.and_then(|id| old_pp.remove(&id)).unwrap_or_else(|| {
                    let id = free_marks
                        .next()
                        .expect("pressure point ID space exhausted");
                    PressurePoint {
                        id,
                        pos: 0.0,
                        weight: 1.0,
                        second: m.pressure.clamp(0.0, 1.0),
                        rest: [0; 4],
                    }
                });
                q.pos = m.at.clamp(0.0, 1.0);
                q.weight = m.pressure.max(0.0);
                if let Some(v) = m
                    .density_pressure
                    .or_else(|| legacy_pressure.then_some(q.weight.min(1.0)))
                {
                    q.second = v;
                }
                q
            })
            .collect();
        p.points.push(cp);
    }
}

/// The brush a pen line is drawn with. `paper`: the layer's paper applies
/// to lines (then `params[1]` is how strongly).
pub fn line_brush(st: &InkStyle, paper: Option<&PaperTexture>) -> BrushParams {
    let [r, g, b, a] = model::color_to_rgba8(&st.color);
    let texture = paper
        .filter(|p| p.flag != 0 && st.params[1] > 0.0)
        .map(|p| crate::brush::BrushTexture {
            name: None,
            strength: (st.params[1] * f32::from(p.strength.min(100)) / 100.0).clamp(0.0, 1.0),
            scale: p.scale.clamp(10, 500),
            by_min_density: false,
        });
    BrushParams {
        tool: if is_binary(st) {
            ToolKind::Binary
        } else {
            ToolKind::Pencil
        },
        texture,
        size: st.size.clamp(0.1, MAX_SIZE),
        color: Color([r, g, b]),
        density: (st.density * f32::from(a) / 255.0).clamp(0.0, 1.0),
        hardness: HARDNESS_STEPS[(st.hardness as usize).min(4)],
        min_size: 0.0,
        min_density: 0.0,
        size_by_pressure: true,
        density_by_pressure: false,
        spacing: 0.0,
        sharpness: st.params[2].clamp(0.0, 1.0),
        amplify: st.amplify.clamp(0.0, 1.0),
        ..BrushParams::default()
    }
}

fn path_width_factor(path: &Path) -> f32 {
    path.points
        .iter()
        .flat_map(|n| std::iter::once(n.weight).chain(n.pressure.iter().map(|p| p.weight)))
        .fold(1.0, f32::max)
        .min(5.0)
}

pub(crate) fn path_brush_size(base_size: f32, path: &Path) -> f32 {
    (base_size * path_width_factor(path)).min(MAX_SIZE)
}

// Prepare small independent paths in bounded batches. Results are consumed in
// stacking order: each pixel still sees exactly the same sequence of colors.
fn render_parallel(
    scratch: &mut Layer,
    shapes: &[Shape],
    size: (u32, u32),
    max_tiles: usize,
) -> Option<()> {
    let config = crate::parallelism::snapshot();
    let workers = config
        .workers()
        .min(std::thread::available_parallelism().map_or(1, |n| n.get()));
    if workers == 1 {
        return shapes
            .iter()
            .all(|shape| draw_shape(scratch, shape, size, max_tiles))
            .then_some(());
    }
    // One bounded queue per worker lets the next paths rasterize while the
    // caller composites the previous ones. Keep the same workers for the
    // whole redraw; a group of four amortizes each send without storing a layer
    // of masks. Receiving the queues in submission order preserves overlaps.
    const GROUP: usize = 4;
    std::thread::scope(|scope| {
        let mut queues = Vec::with_capacity(workers);
        for worker in 0..workers {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            queues.push(rx);
            scope.spawn(move || {
                for group in shapes.chunks(GROUP).skip(worker).step_by(workers) {
                    let masks: Vec<_> = group.iter().map(|s| prepare_coverage(s, size)).collect();
                    if tx.send(masks).is_err() {
                        return;
                    }
                }
            });
        }
        for (i, group) in shapes.chunks(GROUP).enumerate() {
            let masks = queues[i % workers].recv().expect("linework worker stopped");
            for (shape, mask) in group.iter().zip(masks) {
                if let Some((coverage, color)) = mask {
                    coverage.composite(scratch, color);
                } else if !draw_shape(scratch, shape, size, max_tiles) {
                    return None;
                }
            }
        }
        Some(())
    })
}

fn prepare_coverage(shape: &Shape, size: (u32, u32)) -> Option<(compact::Coverage, Color)> {
    let Style::Ink(style) = &shape.style else {
        return None;
    };
    let [path] = shape.paths.as_slice() else {
        return None;
    };
    if style.symmetry.is_some() || is_binary(style) {
        return None;
    }
    // Each cubic's length is bounded by its three control-polygon edges.
    // Keep simultaneous sample vectors small even for off-canvas file paths.
    let [x0, y0, x1, y1] = path_box(path)?;
    if path.points.len() > 128 || 3.0 * (x1 - x0 + (y1 - y0)) * path.points.len() as f64 > 16_384.0
    {
        return None;
    }
    let line = sample_line(style, path, None)?;
    let coverage = line.coverage(size)?;
    Some((coverage, line.brush.color))
}

fn draw_shape(scratch: &mut Layer, shape: &Shape, size: (u32, u32), max_tiles: usize) -> bool {
    match &shape.style {
        Style::Ink(st) => shape
            .paths
            .iter()
            .all(|path| draw_line(scratch, st, path, size, max_tiles)),
        Style::Fill { color, .. } => {
            draw_fill(scratch, shape, color, size);
            scratch.tiles.len() <= max_tiles
        }
    }
}

fn compact_canvas(size: (u32, u32), max_tiles: usize) -> bool {
    // Fully transparent hits can still count against a tight scratch budget.
    // Preserve the builder's per-sample checks whenever that budget could bind.
    let tiles = u64::from(size.0.div_ceil(crate::tile::TILE as u32))
        * u64::from(size.1.div_ceil(crate::tile::TILE as u32));
    max_tiles as u64 >= tiles
        && size.0 <= crate::document::MAX_SIDE
        && size.1 <= crate::document::MAX_SIDE
}

struct SampledLine {
    samples: Vec<(Pt, f64)>,
    densities: Vec<f64>,
    width_scale: f64,
    brush: BrushParams,
}

impl SampledLine {
    fn coverage(&self, size: (u32, u32)) -> Option<compact::Coverage> {
        self.brush.validate().ok()?;
        compact::rasterize(
            &self.brush,
            size,
            &self.samples,
            self.width_scale,
            &self.densities,
        )
    }
}

fn sample_line(st: &InkStyle, p: &Path, paper: Option<&PaperTexture>) -> Option<SampledLine> {
    let nodes = abs_nodes(p);
    if nodes.is_empty() {
        return None;
    }
    let weights: Vec<f64> = p.points.iter().map(|c| f64::from(c.weight)).collect();
    let pps: Vec<Vec<(f64, f64)>> = p
        .points
        .iter()
        .map(|c| {
            c.pressure
                .iter()
                .map(|q| (q.pos, f64::from(q.weight)))
                .collect()
        })
        .collect();
    let samples = curve::sample_path(&nodes, p.closed, &weights, &pps, SAMPLE_STEP);
    // the second pressure value: density, from 最小浓度 (params[0]) up
    let min_density = f64::from(st.params[0].clamp(0.0, 1.0));
    let densities: Vec<f64> = if min_density < 1.0 {
        let seconds: Vec<f64> = p.points.iter().map(|c| f64::from(c.second)).collect();
        let pps2: Vec<Vec<(f64, f64)>> = p
            .points
            .iter()
            .map(|c| {
                c.pressure
                    .iter()
                    .map(|q| (q.pos, f64::from(q.second)))
                    .collect()
            })
            .collect();
        curve::sample_path(&nodes, p.closed, &seconds, &pps2, SAMPLE_STEP)
            .into_iter()
            .map(|(_, v)| min_density + (1.0 - min_density) * v.clamp(0.0, 1.0))
            .collect()
    } else {
        Vec::new()
    };
    let mut brush = line_brush(st, paper);
    // The brush engine takes normalized pressure. Reserve room for linework's
    // 500% width range without changing the absolute width at other knots.
    let base_size = brush.size;
    brush.size = path_brush_size(base_size, p);
    let width_scale = f64::from(base_size) / f64::from(brush.size);
    Some(SampledLine {
        samples,
        densities,
        width_scale,
        brush,
    })
}

fn draw_line(
    scratch: &mut Layer,
    st: &InkStyle,
    p: &Path,
    size: (u32, u32),
    max_tiles: usize,
) -> bool {
    let Some(line) = sample_line(st, p, scratch.props.paper.as_ref()) else {
        return true;
    };
    if line.brush.tool == ToolKind::Pencil
        && line.brush.texture.is_none()
        && st.symmetry.is_none()
        && compact_canvas(size, max_tiles)
        && let Some(mask) = line.coverage(size)
    {
        mask.composite(scratch, line.brush.color);
        return true;
    }
    let SampledLine {
        samples,
        densities,
        width_scale,
        brush,
    } = line;
    let base = brush.density;
    for copy in 0..st.symmetry.as_ref().map_or(1, LineSymmetry::copies) {
        let Ok(builder) = StrokeBuilder::new(brush.clone(), size.0, size.1) else {
            return true;
        };
        let mut builder = builder.linework();
        let remaining = max_tiles.saturating_sub(scratch.tiles.len());
        let mut checked = 0;
        for (i, &(q, pr)) in samples.iter().enumerate() {
            let q = st.symmetry.as_ref().map_or(q, |s| s.transform(q, copy));
            if let Some(f) = densities.get(i) {
                builder.set_density(Some(base * *f as f32));
            }
            let point = StrokePoint {
                x: q[0] as f32,
                y: q[1] as f32,
                pressure: (pr * width_scale).clamp(0.0, 1.0) as f32,
                tip_angle: None,
            };
            if builder.push(scratch, point).is_err() {
                return true;
            }
            // Existing layer tiles can be repainted even when the budget is full.
            let tiles = builder.tiles();
            if tiles.len() > remaining && tiles.len() != checked {
                if tiles.len() > max_tiles
                    || tiles
                        .keys()
                        .filter(|k| !scratch.tiles.contains_key(k))
                        .count()
                        > remaining
                {
                    return false;
                }
                checked = tiles.len();
            }
        }
        builder.finish(scratch);
        scratch.tiles.extend(builder.into_tiles());
    }
    true
}

impl Shape {
    pub(crate) fn has_symmetry_copies(&self) -> bool {
        shape_symmetry(self).is_some_and(|r| r.copies() > 1)
    }
}

fn shape_symmetry(shape: &Shape) -> Option<&LineSymmetry> {
    match &shape.style {
        Style::Ink(st) => st.symmetry.as_ref(),
        Style::Fill { symmetry, .. } => symmetry.as_ref(),
    }
}

/// The closed outlines of a figure's paths in canvas pixels.
fn outlines(s: &Shape) -> Vec<fill::Outline> {
    s.paths
        .iter()
        .map(|p| curve::segments(&abs_nodes(p), true))
        .filter(|o| !o.is_empty())
        .collect()
}

fn draw_fill(scratch: &mut Layer, s: &Shape, color: &[u8; 8], (w, h): (u32, u32)) {
    let symmetry = shape_symmetry(s);
    let original = outlines(s);
    for copy in 0..symmetry.map_or(1, LineSymmetry::copies) {
        let outlines: Vec<fill::Outline> = original
            .iter()
            .map(|outline| {
                outline
                    .iter()
                    .map(|segment| segment.map(|p| symmetry.map_or(p, |s| s.transform(p, copy))))
                    .collect()
            })
            .collect();
        let Some(c) = fill::fill(&outlines, Some([0, 0, w as i32, h as i32])) else {
            continue;
        };
        let [r, g, b, a] = model::color_to_rgba8(color);
        let base = f32::from(a) / 255.0;
        let src = [r, g, b].map(|v| f32::from(v) / 255.0);
        for y in 0..c.height {
            for x in 0..c.width {
                let k = c.alpha[y * c.width + x] * base;
                if k <= 0.0 {
                    continue;
                }
                let (px, py) = (c.x0 + x as i32, c.y0 + y as i32);
                let d = scratch.pixel(px, py);
                let inv = 1.0 - k;
                scratch.set_pixel(
                    px,
                    py,
                    [
                        src[0] * k + d[0] * inv,
                        src[1] * k + d[1] * inv,
                        src[2] * k + d[2] * inv,
                        k + d[3] * inv,
                    ],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
