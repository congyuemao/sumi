//! 钢笔图层 commands: new pen layer, pen lines (vectorized strokes or
//! given nodes), deleting, restyling, editing and moving paths, and
//! rasterizing. Each edit swaps the layer's [`Linework`] and draws again
//! only the tiles the changed objects cover; undo puts back both.

use std::collections::HashSet;
use std::sync::Arc;

use super::{Outcome, Revert, tree};
use crate::brush::StrokePoint;
use crate::color::Color;
use crate::document::Document;
use crate::error::{Error, Result};
use crate::layer::LayerId;
use crate::linework::cut;
use crate::linework::vectorize::{self, Fit, StrokeSample};
use crate::linework::{
    self, CurveType, Linework, LineworkKind, Path, PenCurve, PenNode, PenStyle, PressureMark,
    Shape, Style, model,
};
use crate::tile::{TILE, TileKey};

fn invalid(msg: String) -> Error {
    Error::Invalid(msg)
}

pub(super) fn add_pen_layer(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
) -> Result<(Outcome, Revert)> {
    let named = name.is_some();
    let (outcome, revert) = tree::add_layer(doc, name, above, parent, None)?;
    if let Outcome::LayerAdded { layer } = outcome {
        let l = doc.layer_mut(layer)?;
        l.linework = Some(Arc::new(Linework::new(LineworkKind::Ink)));
        if !named {
            l.props.name = crate::names::pen_layer(layer);
        }
    }
    Ok((outcome, revert))
}

pub(super) fn add_shape_layer(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
) -> Result<(Outcome, Revert)> {
    let named = name.is_some();
    let (outcome, revert) = tree::add_layer(doc, name, above, parent, None)?;
    if let Outcome::LayerAdded { layer } = outcome {
        let l = doc.layer_mut(layer)?;
        l.linework = Some(Arc::new(Linework::new(LineworkKind::Shape)));
        if !named {
            l.props.name = crate::names::shape_layer(layer);
        }
    }
    Ok((outcome, revert))
}

/// 形状 tool: a filled figure on top of a shape layer.
pub(super) fn add_figure(
    doc: &mut Document,
    layer: LayerId,
    kind: linework::FigureKind,
    rect: [f64; 4],
    color: Color,
    symmetry: Option<crate::symmetry::Symmetry>,
) -> Result<(Outcome, Revert)> {
    if rect.iter().any(|v| !v.is_finite() || v.abs() > 1e7)
        || (rect[2] - rect[0]).abs() < 0.5
        || (rect[3] - rect[1]).abs() < 0.5
    {
        return Err(invalid(format!(
            "a figure needs a finite box at least half a pixel wide and high, got {rect:?}"
        )));
    }
    let old = lines_layer(doc, layer, true)?;
    if old.kind != LineworkKind::Shape {
        return Err(invalid(format!(
            "layer {layer} is a pen layer: figures go on a shape layer (add_shape_layer)"
        )));
    }
    let mut new = (*old).clone();
    let path = model::first_free_path_id(&new.shapes);
    let Color([r, g, b]) = color;
    new.shapes.push(Shape {
        id: model::first_free_shape_id(&new.shapes),
        next: 0,
        style: Style::Fill {
            symmetry: symmetry.map(Into::into),
            color: model::color_from_rgba8([r, g, b, 255]),
            extra: Vec::new(),
        },
        paths: vec![linework::figure_path(kind, rect, path)],
    });
    model::relink(&mut new.shapes);
    let revert = replace(doc, layer, new)?;
    Ok((Outcome::PathAdded { layer, path }, revert))
}

/// A pen layer's objects (or, with `shapes`, a shape layer's), or why the
/// layer is not one.
fn lines_layer(doc: &Document, layer: LayerId, shapes: bool) -> Result<Arc<Linework>> {
    let l = doc.layer(layer)?;
    match &l.linework {
        Some(w) if w.kind == LineworkKind::Ink || shapes => Ok(w.clone()),
        _ => pen_layer(doc, layer),
    }
}

/// The pen layer's objects, or why the layer is not one.
fn pen_layer(doc: &Document, layer: LayerId) -> Result<Arc<Linework>> {
    let l = doc.layer(layer)?;
    match &l.linework {
        Some(w) if w.kind == LineworkKind::Ink => Ok(w.clone()),
        Some(_) => Err(invalid(format!(
            "layer {layer} is a shape layer: add figures with add_figure; delete, move and \
             recolor them with the pen path commands"
        ))),
        None => Err(invalid(format!(
            "layer {layer} is not a pen layer (add one with add_pen_layer)"
        ))),
    }
}

/// Replace the layer's objects by `new` and draw the tiles that changed.
pub(super) fn replace(doc: &mut Document, layer: LayerId, new: Linework) -> Result<Revert> {
    let old = doc
        .layer(layer)?
        .linework
        .clone()
        .ok_or_else(|| invalid(format!("layer {layer} is not a pen layer")))?;
    let paper = doc.layer(layer)?.props.paper.clone();
    let size = (doc.width, doc.height);
    let (region, mut drawn) = if let Some(top) = appended(&old, &new).filter(|s| !is_vast(s)) {
        // a new line on top (the usual case): draw just it over what is
        // there, the others stay as they are
        let drawn = Linework::draw_on_top(top, &doc.layer(layer)?.tiles, size, paper.as_ref());
        (canvas_tiles(top, size), drawn)
    } else {
        let region = changed_tiles(&old, &new, size);
        let drawn = new.render(size, Some(&region), paper.as_ref());
        (region, drawn)
    };
    let l = doc.layer_mut(layer)?;
    let mut tiles = Vec::with_capacity(region.len());
    for key in region {
        let before = match drawn.remove(&key) {
            Some(t) => l.tiles.insert(key, t),
            None => l.tiles.remove(&key),
        };
        tiles.push((key, before));
    }
    l.linework = Some(Arc::new(new));
    Ok(Revert::Group(vec![
        Revert::Tiles { layer, tiles },
        Revert::Linework {
            layer,
            linework: Some(old),
        },
    ]))
}

/// Move a pen or shape layer's objects by a matrix (move, transform, flip,
/// rotate of the layer). The selection does not limit it.
pub(super) fn transform_lines(
    doc: &mut Document,
    layer: LayerId,
    m: [f64; 6],
    keep_line_width: bool,
    nodes: &[linework::geometry::NodeRef],
) -> Result<Revert> {
    let Some(old) = doc.layer(layer)?.linework.clone() else {
        return Err(invalid(format!("layer {layer} is not a pen layer")));
    };
    let new = old
        .frame_transformed(nodes, m, keep_line_width)
        .map_err(invalid)?;
    replace(doc, layer, new)
}

/// After a whole-canvas change: move every pen / shape layer's objects by
/// `m` and draw them again on the new canvas. The canvas revert puts the
/// old pixels back; these put the old objects back.
pub(super) fn canvas_lines(doc: &mut Document, m: [f64; 6]) -> Vec<Revert> {
    let (w, h) = (doc.width, doc.height);
    let mut out = Vec::new();
    doc.for_each_layer_mut(|l| {
        let Some(old) = l.linework.clone() else {
            return;
        };
        let new = old.transformed(m, true);
        l.tiles = new.render((w, h), None, l.props.paper.as_ref());
        l.linework = Some(Arc::new(new));
        out.push(Revert::Linework {
            layer: l.id,
            linework: Some(old),
        });
    });
    out
}

/// Whether a layer is a pen or shape layer.
pub(super) fn is_lines(doc: &Document, layer: LayerId) -> bool {
    doc.layer(layer).is_ok_and(|l| l.linework.is_some())
}

/// Draw a pen or shape layer again from its objects (its paper changed).
pub(super) fn redraw(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    let (w, h) = (doc.width, doc.height);
    let l = doc.layer_mut(layer)?;
    let Some(lw) = l.linework.clone() else {
        return Ok(Revert::Group(Vec::new()));
    };
    let mut drawn = lw.render((w, h), None, l.props.paper.as_ref());
    let keys: HashSet<TileKey> = l.tiles.keys().chain(drawn.keys()).copied().collect();
    let mut tiles = Vec::with_capacity(keys.len());
    for key in keys {
        let before = match drawn.remove(&key) {
            Some(t) => l.tiles.insert(key, t),
            None => l.tiles.remove(&key),
        };
        tiles.push((key, before));
    }
    Ok(Revert::Tiles { layer, tiles })
}

/// The object `new` has on top of `old`, when that is the only change (the
/// `next` links that point to it aside).
fn appended<'a>(old: &Linework, new: &'a Linework) -> Option<&'a Shape> {
    let n = old.shapes.len();
    if new.shapes.len() != n + 1 {
        return None;
    }
    let same = |a: &Shape, b: &Shape| {
        a.id == b.id
            && a.style == b.style
            && a.paths.len() == b.paths.len()
            && a.paths.iter().zip(&b.paths).all(|(p, q)| {
                p.id == q.id
                    && p.offset == q.offset
                    && p.curve == q.curve
                    && p.closed == q.closed
                    && p.points == q.points
            })
    };
    old.shapes
        .iter()
        .zip(&new.shapes)
        .all(|(a, b)| same(a, b))
        .then(|| &new.shapes[n])
}

/// The tiles of a shape's box that lie on the canvas.
///
/// [`Linework::shape_tiles`] lists the whole box first. Coordinates go up to
/// ±10^7 px, and a box that size has billions of tiles: the list alone would
/// use up the memory. The result is the same as filtering that list.
fn canvas_tiles(shape: &Shape, (w, h): (u32, u32)) -> HashSet<TileKey> {
    let Some(b) = Linework::shape_bounds(shape) else {
        return HashSet::new();
    };
    let span = |lo: f64, hi: f64, side: u32| {
        let tiles = f64::from(side.div_ceil(TILE as u32));
        let at = |v: f64| (v / TILE as f64).floor();
        // empty (first > last) when the box misses the canvas
        let first = at(lo.floor()).clamp(0.0, tiles) as i32;
        let last = at(hi.ceil()).clamp(-1.0, tiles - 1.0) as i32;
        first..=last
    };
    let columns = span(b[0], b[2], w);
    span(b[1], b[3], h)
        .flat_map(|y| columns.clone().map(move |x| (x, y)))
        .collect()
}

/// Whether listing every tile of the shape's box is too expensive, as
/// [`Linework::draw_on_top`] does. Such a shape is drawn by a full render of
/// the changed region instead, which gives the same pixels. 2^20 tiles are a
/// box of 262144 px on each side, far more than the largest canvas.
fn is_vast(shape: &Shape) -> bool {
    Linework::shape_bounds(shape).is_some_and(|b| {
        let tiles = |lo: f64, hi: f64| (hi - lo) / TILE as f64 + 2.0;
        tiles(b[0], b[2]) * tiles(b[1], b[3]) > f64::from(1 << 20)
    })
}

/// Tiles (inside the canvas) covered by objects that differ between the
/// two versions.
fn changed_tiles(old: &Linework, new: &Linework, size: (u32, u32)) -> HashSet<TileKey> {
    let mut out = HashSet::new();
    let by_id = |w: &Linework| -> std::collections::HashMap<u32, usize> {
        w.shapes
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id, i))
            .collect()
    };
    let (o, n) = (by_id(old), by_id(new));
    // A change of the stacking order among the objects in both versions
    // redraws those that moved. Adding or removing objects does not change
    // the order of the others (comparing whole "objects below" lists did,
    // and redrew everything above a deleted line).
    let common_old: Vec<u32> = old
        .shapes
        .iter()
        .map(|s| s.id)
        .filter(|id| n.contains_key(id))
        .collect();
    let common_new: Vec<u32> = new
        .shapes
        .iter()
        .map(|s| s.id)
        .filter(|id| o.contains_key(id))
        .collect();
    let moved: HashSet<u32> = if common_old == common_new {
        HashSet::new()
    } else {
        common_old
            .iter()
            .zip(&common_new)
            .filter(|(a, b)| a != b)
            .flat_map(|(a, b)| [*a, *b])
            .collect()
    };
    for s in &old.shapes {
        match n.get(&s.id) {
            Some(&j) if new.shapes[j] == *s && !moved.contains(&s.id) => {}
            _ => out.extend(canvas_tiles(s, size)),
        }
    }
    for s in &new.shapes {
        match o.get(&s.id) {
            Some(&i) if old.shapes[i] == *s && !moved.contains(&s.id) => {}
            _ => out.extend(canvas_tiles(s, size)),
        }
    }
    out
}

/// A new one-path shape on top.
fn add_shape(w: &mut Linework, style: InkOrNodes, curve: PenCurve) -> u32 {
    let (ink, nodes, closed) = style;
    let shape_id = model::first_free_shape_id(&w.shapes);
    let path_id = model::first_free_path_id(&w.shapes);
    let mut path = Path {
        id: path_id,
        next_in_layer: 0,
        offset: [0.0; 2],
        curve: match curve {
            PenCurve::Normal => CurveType::Normal,
            PenCurve::Bezier => CurveType::Bezier,
            PenCurve::Ver1 => CurveType::Ver1,
        },
        closed,
        rest: [0; 2],
        points: Vec::new(),
    };
    linework::set_nodes(&mut path, &nodes);
    if curve == PenCurve::Bezier {
        path.curve = CurveType::Bezier;
    }
    w.shapes.push(Shape {
        id: shape_id,
        next: 0,
        style: Style::Ink(ink),
        paths: vec![path],
    });
    model::relink(&mut w.shapes);
    path_id
}

type InkOrNodes = (linework::InkStyle, Vec<PenNode>, bool);

fn check_nodes(nodes: &[PenNode]) -> Result<()> {
    if nodes.is_empty() {
        return Err(invalid("a pen path needs at least one node".into()));
    }
    if nodes.len() > 10_000 {
        return Err(invalid("a pen path has at most 10000 nodes".into()));
    }
    for n in nodes {
        let density_ok = |p: Option<f32>| p.is_none_or(|v| (0.0..=1.0).contains(&v));
        let fine = density_ok(n.density_pressure)
            && n.x.is_finite()
            && n.y.is_finite()
            && n.x.abs() < 1e7
            && n.y.abs() < 1e7
            && [n.handle_in, n.handle_out]
                .into_iter()
                .flatten()
                .flatten()
                .all(|v| v.is_finite() && v.abs() < 1e7)
            && n.pressure.is_finite()
            && (0.0..=5.0).contains(&n.pressure)
            && n.pressure_points.iter().all(|m| {
                m.at.is_finite()
                    && (0.0..=1.0).contains(&m.at)
                    && m.pressure.is_finite()
                    && (0.0..=5.0).contains(&m.pressure)
                    && density_ok(m.density_pressure)
            });
        if !fine {
            return Err(invalid(format!(
                "pen node out of range (finite x/y, width pressure 0..=5, density pressure and arc fraction 0..=1): {n:?}"
            )));
        }
    }
    Ok(())
}

/// How a pen stroke becomes a curve (SAI's 矢量化 settings).
pub(super) struct Fitting {
    pub tolerance: f32,
    pub pressure_points: bool,
    pub curve: PenCurve,
    pub trim_hooks: bool,
}

/// A pen stroke → a vectorized line (SAI: the stroke becomes a curve when
/// the pen lifts). A stroke too short for a curve becomes a dot.
pub(super) fn pen_stroke(
    doc: &mut Document,
    layer: LayerId,
    points: &[StrokePoint],
    style: &PenStyle,
    symmetry: Option<crate::symmetry::Symmetry>,
    fitting: Fitting,
) -> Result<(Outcome, Revert)> {
    let Fitting {
        tolerance,
        pressure_points,
        curve,
        trim_hooks,
    } = fitting;
    style.validate()?;
    if !(tolerance.is_finite() && (0.1..=100.0).contains(&tolerance)) {
        return Err(invalid(format!(
            "tolerance must be in 0.1..=100, got {tolerance}"
        )));
    }
    let Some(first) = points.first() else {
        return Err(invalid("a pen stroke needs at least one point".into()));
    };
    if points
        .iter()
        .any(|p| !(p.x.is_finite() && p.y.is_finite() && p.pressure.is_finite()))
    {
        return Err(invalid("stroke points must be finite numbers".into()));
    }
    // the limit `check_nodes` sets for nodes given directly: the curve
    // fitted below follows these points
    if points.iter().any(|p| p.x.abs() >= 1e7 || p.y.abs() >= 1e7) {
        return Err(invalid(
            "stroke points must lie within ±10000000 pixels".into(),
        ));
    }
    let old = pen_layer(doc, layer)?;
    let samples: Vec<StrokeSample> = points
        .iter()
        .map(|p| StrokeSample {
            at: [f64::from(p.x), f64::from(p.y)],
            pressure: f64::from(p.pressure.clamp(0.0, 1.0)),
        })
        .collect();
    let fit = match curve {
        PenCurve::Normal => Fit::Normal,
        PenCurve::Bezier => Fit::Bezier,
        PenCurve::Ver1 => Fit::Ver1,
    };
    // Store raw density pressure independently of the minimum-size adjustment.
    let (nodes, closed) = match vectorize::vectorize_with(
        &samples,
        f64::from(tolerance),
        fit,
        pressure_points,
        trim_hooks,
    ) {
        Some((nodes, closed)) => (
            nodes
                .into_iter()
                .map(|n| PenNode {
                    id: None,
                    density_pressure: Some(n.weight as f32),
                    x: n.node.point[0],
                    y: n.node.point[1],
                    handle_in: (curve == PenCurve::Bezier).then_some(n.node.handle_in),
                    handle_out: (curve == PenCurve::Bezier).then_some(n.node.handle_out),
                    pressure: style.weight(n.weight) as f32,
                    sharp: n.pointed,
                    pressure_points: n
                        .pressure
                        .iter()
                        .map(|&(at, p)| PressureMark {
                            id: None,
                            density_pressure: Some(p as f32),
                            at,
                            pressure: style.weight(p) as f32,
                        })
                        .collect(),
                })
                .collect::<Vec<_>>(),
            closed,
        ),
        None => {
            let max = points.iter().map(|p| p.pressure).fold(0.0f32, f32::max);
            let mut dot = PenNode::at(f64::from(first.x), f64::from(first.y));
            dot.pressure = style.weight(f64::from(max)) as f32;
            dot.density_pressure = Some(max);
            (vec![dot], false)
        }
    };
    let mut new = (*old).clone();
    let mut ink = style.ink();
    ink.symmetry = symmetry.map(Into::into);
    let path = add_shape(&mut new, (ink, nodes, closed), curve);
    let revert = replace(doc, layer, new)?;
    Ok((Outcome::PathAdded { layer, path }, revert))
}

/// A line through given nodes (the 曲线 / 折线 tools, or an agent).
pub(super) fn pen_path(
    doc: &mut Document,
    layer: LayerId,
    nodes: Vec<PenNode>,
    closed: bool,
    style: &PenStyle,
    curve: PenCurve,
    symmetry: Option<crate::symmetry::Symmetry>,
) -> Result<(Outcome, Revert)> {
    style.validate()?;
    check_nodes(&nodes)?;
    let old = pen_layer(doc, layer)?;
    let mut new = (*old).clone();
    let mut ink = style.ink();
    ink.symmetry = symmetry.map(Into::into);
    let path = add_shape(&mut new, (ink, nodes, closed), curve);
    let revert = replace(doc, layer, new)?;
    Ok((Outcome::PathAdded { layer, path }, revert))
}

fn missing(layer: LayerId, id: u32) -> Error {
    invalid(format!("layer {layer} has no pen path {id}"))
}

/// 修正液: delete whole paths (a shape left without paths goes too).
pub(super) fn delete_paths(doc: &mut Document, layer: LayerId, paths: &[u32]) -> Result<Revert> {
    let old = lines_layer(doc, layer, true)?;
    for &id in paths {
        old.find_path(id).ok_or_else(|| missing(layer, id))?;
    }
    let gone: HashSet<u32> = paths.iter().copied().collect();
    let mut new = (*old).clone();
    for s in &mut new.shapes {
        s.paths.retain(|p| !gone.contains(&p.id));
    }
    new.shapes.retain(|s| !s.paths.is_empty());
    model::relink(&mut new.shapes);
    replace(doc, layer, new)
}

/// Expand each selected figure in stacking order. Copies get new shape and
/// path IDs. Nodes and pressure points are local to a path.
pub(super) fn materialize_symmetry(
    doc: &mut Document,
    layer: LayerId,
    paths: &[u32],
) -> Result<Revert> {
    let old = lines_layer(doc, layer, true)?;
    let mut selected = HashSet::new();
    for &id in paths {
        selected.insert(old.find_path(id).ok_or_else(|| missing(layer, id))?.0);
    }
    let mut shape_ids = available_ids(old.shapes.iter().map(|s| s.id));
    let mut path_ids = available_ids(old.shapes.iter().flat_map(|s| s.paths.iter().map(|p| p.id)));
    let mut new = Linework::new(old.kind);
    let mut changed = false;
    for (index, shape) in old.shapes.iter().enumerate() {
        let mut original = shape.clone();
        if !selected.contains(&index) || !original.has_symmetry_copies() {
            new.shapes.push(original);
            continue;
        }
        let symmetry = match &mut original.style {
            Style::Ink(ink) => &mut ink.symmetry,
            Style::Fill { symmetry, .. } => symmetry,
        };
        let ruler = symmetry.take().expect("validated symmetric figure");
        changed = true;
        let original_index = new.shapes.len();
        new.shapes.push(original);
        for copy in 1..ruler.copies() {
            let mut figure = new.shapes[original_index].clone();
            figure.id = shape_ids
                .next()
                .ok_or_else(|| invalid("no available figure ID".into()))?;
            for path in &mut figure.paths {
                path.id = path_ids
                    .next()
                    .ok_or_else(|| invalid("no available path ID".into()))?;
                let origin = path.offset;
                path.offset = ruler.transform(origin, copy);
                for node in &mut path.points {
                    for p in [&mut node.point, &mut node.handle_in, &mut node.handle_out] {
                        let absolute = ruler.transform([p[0] + origin[0], p[1] + origin[1]], copy);
                        *p = [absolute[0] - path.offset[0], absolute[1] - path.offset[1]];
                    }
                }
            }
            new.shapes.push(figure);
        }
    }
    if !changed {
        return Err(invalid(
            "select a path in a symmetric figure to materialize its copies".into(),
        ));
    }
    model::relink(&mut new.shapes);
    replace(doc, layer, new)
}

// Prefer IDs above the current maximum, also handling imported u32::MAX IDs.
fn available_ids(ids: impl Iterator<Item = u32>) -> impl Iterator<Item = u32> {
    let used: HashSet<_> = ids.collect();
    let max = used.iter().copied().max().unwrap_or(0);
    (max.saturating_add(1)..=u32::MAX)
        .chain(1..max)
        .filter(move |id| !used.contains(id))
}

/// The nodes of a path in the form the cutting code takes.
fn cut_nodes(p: &Path) -> Vec<cut::CutNode> {
    linework::abs_nodes(p)
        .into_iter()
        .zip(&p.points)
        .map(|(node, cp)| cut::CutNode {
            node,
            record: Some((cp.id, cp.rest)),
            pointed: cp.pointed,
            weight: f64::from(cp.weight),
            second: f64::from(cp.second),
            pressure: cp.pressure.clone(),
        })
        .collect()
}

/// A path made from a piece of `old` (same curve type and unknown bytes).
fn piece_path(old: &Path, id: u32, piece: &cut::Piece) -> Path {
    let used: HashSet<_> = piece
        .nodes
        .iter()
        .filter_map(|n| n.record.map(|r| r.0))
        .collect();
    let mut free = (1..=u32::MAX).filter(|id| !used.contains(id));
    let off = piece.nodes.first().map_or([0.0; 2], |n| n.node.point);
    let rel = |q: [f64; 2]| [q[0] - off[0], q[1] - off[1]];
    Path {
        id,
        next_in_layer: 0,
        offset: off,
        curve: old.curve,
        closed: piece.closed,
        rest: old.rest,
        points: piece
            .nodes
            .iter()
            .map(|n| linework::ControlPoint {
                id: n
                    .record
                    .map_or_else(|| free.next().expect("bounded path"), |r| r.0),
                point: rel(n.node.point),
                handle_in: rel(n.node.handle_in),
                handle_out: rel(n.node.handle_out),
                weight: n.weight as f32,
                second: n.second as f32,
                pointed: n.pointed,
                rest: n.record.map_or([0; 3], |r| r.1),
                pressure: n.pressure.clone(),
            })
            .collect(),
    }
}

struct Crossing {
    layer: LayerId,
    path: u32,
    nodes: Vec<linework::curve::Node>,
    closed: bool,
}

fn crossings(
    doc: &Document,
    layers: &[LayerId],
    extent: linework::EraseExtent,
) -> Result<Vec<Crossing>> {
    let mut all = Vec::new();
    if extent == linework::EraseExtent::Intersection {
        for &layer in layers {
            let ink = pen_layer(doc, layer)?;
            all.extend(ink.shapes.iter().flat_map(|s| &s.paths).map(|p| Crossing {
                layer,
                path: p.id,
                nodes: linework::abs_nodes(p),
                closed: p.closed,
            }));
        }
    }
    Ok(all)
}

/// The SAI 2 eraser can visit visible sibling pen layers or the whole
/// visible ink stack. Locked layers can supply crossings. Only targets require a lock check.
fn erase_scope(
    doc: &Document,
    active: LayerId,
    scope: linework::PenLayerScope,
    selected: &[LayerId],
) -> Result<Vec<LayerId>> {
    use linework::PenLayerScope;
    fn visit(layers: &[crate::Layer], recursive: bool, ids: &mut Vec<LayerId>) {
        for layer in layers.iter().filter(|l| l.props.visible) {
            if layer
                .linework
                .as_ref()
                .is_some_and(|ink| ink.kind == LineworkKind::Ink)
            {
                ids.push(layer.id);
            }
            if recursive && let Some(children) = &layer.children {
                visit(children, true, ids);
            }
        }
    }
    let mut ids = Vec::new();
    match scope {
        PenLayerScope::Current => {
            ids.push(active);
            for &id in selected {
                if doc
                    .layer(id)?
                    .linework
                    .as_ref()
                    .is_some_and(|ink| ink.kind == LineworkKind::Ink)
                {
                    ids.push(id);
                }
            }
            ids.sort_unstable();
            ids.dedup();
        }
        PenLayerScope::Group => visit(doc.siblings(doc.location(active)?.parent)?, false, &mut ids),
        PenLayerScope::All => visit(&doc.layers, true, &mut ids),
    }
    Ok(ids)
}

pub(super) fn erase_layers(
    doc: &mut Document,
    active: LayerId,
    points: &[[f64; 2]],
    radius: f64,
    extent: linework::EraseExtent,
    scopes: &linework::PenEraseScopes,
) -> Result<Revert> {
    pen_layer(doc, active)?;
    let targets = erase_scope(doc, active, scopes.scope, &scopes.layers)?;
    for &layer in &targets {
        let mut ancestor = Some(layer);
        while let Some(id) = ancestor {
            if !doc.layer(id)?.props.visible {
                return Err(invalid(format!("layer {id} is hidden")));
            }
            ancestor = doc.location(id)?.parent;
        }
        super::locks::check_layer(doc, layer, true)?;
    }
    // Collect the target layers and crossing sources before modifying any line.
    let sources = if extent == linework::EraseExtent::Intersection
        && let Some(source) = scopes.intersection_source
    {
        erase_scope(doc, active, source, &scopes.layers)?
    } else {
        targets.clone()
    };
    let all = crossings(doc, &sources, extent)?;
    let mut undo = Vec::new();
    for layer in targets {
        undo.push(erase_with_crossings(
            doc, layer, points, radius, extent, &all,
        )?);
    }
    Ok(Revert::Group(undo))
}

/// 修正液: erase along `points` (see `Command::ErasePenLines`).
/// Symmetric images are not independent eraser targets: only source paths
/// are tested, and every surviving piece retains its shape's symmetry.
pub(super) fn erase_lines(
    doc: &mut Document,
    layer: LayerId,
    points: &[[f64; 2]],
    radius: f64,
    extent: linework::EraseExtent,
) -> Result<Revert> {
    // Older journals record an independent erase per layer.
    let all = crossings(doc, &[layer], extent)?;
    erase_with_crossings(doc, layer, points, radius, extent, &all)
}

fn erase_with_crossings(
    doc: &mut Document,
    layer: LayerId,
    points: &[[f64; 2]],
    radius: f64,
    extent: linework::EraseExtent,
    all: &[Crossing],
) -> Result<Revert> {
    use linework::EraseExtent as E;
    if !(radius.is_finite() && (0.0..=10_000.0).contains(&radius)) {
        return Err(invalid(format!(
            "radius must be in 0..=10000, got {radius}"
        )));
    }
    if points.is_empty()
        || points
            .iter()
            .any(|p| !(p[0].is_finite() && p[1].is_finite()))
    {
        return Err(invalid("the eraser needs finite points".into()));
    }
    let old = pen_layer(doc, layer)?;
    // the eraser's own box: lines outside it are not touched
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for q in points {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    let mut next_shape = model::first_free_shape_id(&old.shapes);
    let mut next_path = model::first_free_path_id(&old.shapes);
    let mut shapes: Vec<Shape> = Vec::with_capacity(old.shapes.len());
    let mut changed = false;
    for s in &old.shapes {
        let base_size = match &s.style {
            Style::Ink(st) => st.size.clamp(0.1, linework::MAX_SIZE),
            Style::Fill { .. } => 0.0,
        };
        let mut kept = Vec::new();
        let mut extra: Vec<Shape> = Vec::new();
        for p in &s.paths {
            let max_half = f64::from(linework::path_brush_size(base_size, p)) / 2.0;
            let reach = radius + max_half;
            let far = linework::path_box(p).is_none_or(|b| {
                b[0] > hi[0] + reach
                    || b[2] < lo[0] - reach
                    || b[1] > hi[1] + reach
                    || b[3] < lo[1] - reach
            });
            if far {
                kept.push(p.clone());
                continue;
            }
            let nodes = cut_nodes(p);
            let curve_nodes: Vec<_> = nodes.iter().map(|n| n.node).collect();
            let pressure = cut::Path::new(&nodes, p.closed);
            let local_reach =
                |weight: f64| radius + (f64::from(base_size) * weight / 2.0).clamp(0.0, max_half);
            let touch = points.iter().find_map(|&q| {
                let (d, seg, t) = linework::curve::nearest(&curve_nodes, p.closed, q)?;
                if d > reach {
                    return None;
                }
                (d <= local_reach(pressure.width_pressure(seg, t))).then_some((seg, t))
            });
            let Some(touch) = touch else {
                kept.push(p.clone());
                continue;
            };
            changed = true;
            let pieces = match extent {
                E::Whole => Vec::new(),
                // a touch right on the edge of the reach may cut nothing
                E::Touched => match pressure.erase(points, local_reach, 0.5) {
                    Some(pieces) => pieces,
                    None => {
                        kept.push(p.clone());
                        continue;
                    }
                },
                E::Intersection => {
                    let mut cuts = Vec::new();
                    for crossing in all {
                        cuts.extend(cut::intersections(
                            &curve_nodes,
                            p.closed,
                            &crossing.nodes,
                            crossing.closed,
                            crossing.layer == layer && crossing.path == p.id,
                        ));
                    }
                    cut::erase_between(&nodes, p.closed, touch, &cuts, 0.5)
                }
            };
            for (k, piece) in pieces.iter().enumerate() {
                if k == 0 {
                    kept.push(piece_path(p, p.id, piece));
                } else {
                    // further pieces become lines of their own, just above
                    let id = next_path;
                    next_path += 1;
                    let sid = next_shape;
                    next_shape += 1;
                    extra.push(Shape {
                        id: sid,
                        next: 0,
                        style: s.style.clone(),
                        paths: vec![piece_path(p, id, piece)],
                    });
                }
            }
        }
        if !kept.is_empty() {
            shapes.push(Shape {
                paths: kept,
                ..s.clone()
            });
        }
        shapes.extend(extra);
    }
    if !changed {
        return Ok(Revert::Group(Vec::new()));
    }
    let mut new = Linework {
        kind: old.kind,
        shapes,
    };
    model::relink(&mut new.shapes);
    replace(doc, layer, new)
}

/// What 改颜色 / 修改线 change (omitted = kept).
pub(super) struct StyleChange {
    pub color: Option<Color>,
    pub size: Option<f32>,
    pub density: Option<f32>,
    pub hardness: Option<u8>,
    pub binary: Option<bool>,
}

/// 改颜色 / 修改线: change the style of the lines of these paths.
pub(super) fn set_style(
    doc: &mut Document,
    layer: LayerId,
    paths: &[u32],
    change: StyleChange,
) -> Result<Revert> {
    let StyleChange {
        color,
        size,
        density,
        hardness,
        binary,
    } = change;
    if let Some(s) = size
        && !(s.is_finite() && (0.1..=1000.0).contains(&s))
    {
        return Err(invalid(format!("size must be in 0.1..=1000, got {s}")));
    }
    if let Some(d) = density
        && !(d.is_finite() && (0.0..=1.0).contains(&d))
    {
        return Err(invalid(format!("density must be in 0..=1, got {d}")));
    }
    if hardness.is_some_and(|h| h > 4) {
        return Err(invalid("hardness must be 0..=4".into()));
    }
    let old = lines_layer(doc, layer, true)?;
    let mut new = (*old).clone();
    for &id in paths {
        let (si, _) = new.find_path(id).ok_or_else(|| missing(layer, id))?;
        if let (Style::Fill { color: fc, .. }, Some(Color([r, g, b]))) =
            (&mut new.shapes[si].style, color)
        {
            *fc = model::color_from_rgba8([r, g, b, 255]);
        }
        if let Style::Ink(st) = &mut new.shapes[si].style {
            if let Some(Color([r, g, b])) = color {
                st.color = model::color_from_rgba8([r, g, b, 255]);
            }
            if let Some(s) = size {
                st.size = s;
            }
            if let Some(d) = density {
                st.density = d;
            }
            if let Some(h) = hardness {
                st.hardness = u32::from(h);
            }
            if let Some(b) = binary {
                linework::set_binary(st, b);
            }
        }
    }
    replace(doc, layer, new)
}

pub(super) fn edit_pressure(
    doc: &mut Document,
    layer: LayerId,
    changes: &[linework::PressureChange],
) -> Result<Revert> {
    let old = pen_layer(doc, layer)?;
    let mut new = (*old).clone();
    for &linework::PressureChange { path, node, edit } in changes {
        let (si, pi) = new.find_path(path).ok_or_else(|| missing(layer, path))?;
        new.shapes[si].paths[pi].edit_pressure(node, edit)?;
    }
    replace(doc, layer, new)
}

/// Edit a path's geometry.
pub(super) fn set_path(
    doc: &mut Document,
    layer: LayerId,
    path: u32,
    nodes: &[PenNode],
    closed: Option<bool>,
) -> Result<Revert> {
    check_nodes(nodes)?;
    let old = lines_layer(doc, layer, true)?;
    let mut new = (*old).clone();
    let (si, pi) = new.find_path(path).ok_or_else(|| missing(layer, path))?;
    let p = &mut new.shapes[si].paths[pi];
    if let Some(c) = closed {
        p.closed = c;
    }
    linework::set_nodes(p, nodes);
    replace(doc, layer, new)
}

pub(super) fn geometry(
    doc: &mut Document,
    layer: LayerId,
    edit: &linework::geometry::GeometryEdit,
) -> Result<(Outcome, Revert)> {
    let old = lines_layer(doc, layer, true)?;
    let mut new = (*old).clone();
    let id = edit.apply_to(&mut new).map_err(invalid)?;
    let revert = replace(doc, layer, new)?;
    Ok((
        id.map_or(Outcome::Done, |path| Outcome::PathAdded { layer, path }),
        revert,
    ))
}

/// Move paths by (dx, dy) canvas pixels.
pub(super) fn move_paths(
    doc: &mut Document,
    layer: LayerId,
    paths: &[u32],
    dx: f64,
    dy: f64,
) -> Result<Revert> {
    if !(dx.is_finite() && dy.is_finite() && dx.abs() < 1e7 && dy.abs() < 1e7) {
        return Err(invalid("dx and dy must be finite numbers".into()));
    }
    let old = lines_layer(doc, layer, true)?;
    let mut new = (*old).clone();
    for &id in paths {
        let (si, pi) = new.find_path(id).ok_or_else(|| missing(layer, id))?;
        let [dx, dy] = linework::geometry::path_translation(&new.shapes[si].style, [dx, dy]);
        let p = &mut new.shapes[si].paths[pi];
        p.offset = [p.offset[0] + dx, p.offset[1] + dy];
    }
    replace(doc, layer, new)
}

/// Turn a text, pen or shape layer into a raster layer (what it shows stays).
pub(super) fn rasterize(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    let l = doc.layer_mut(layer)?;
    if l.pers.is_some() || l.symm.is_some() {
        return Err(invalid("a ruler has no pixels to rasterize".into()));
    }
    if l.grid.is_some() {
        return Err(invalid(format!(
            "layer {layer} is a perspective grid: guides have no pixels to rasterize"
        )));
    }
    if let Some(old) = l.text.take() {
        return Ok(Revert::Text {
            layer,
            text: Some(old),
        });
    }
    let Some(old) = l.linework.take() else {
        return Err(invalid(format!(
            "layer {layer} is not a text, pen or shape layer: nothing to rasterize"
        )));
    };
    Ok(Revert::Linework {
        layer,
        linework: Some(old),
    })
}

/// A freehand or clicked outline, always closed and filled.
pub(super) fn add_figure_path(
    doc: &mut Document,
    layer: LayerId,
    nodes: Vec<PenNode>,
    color: Color,
    symmetry: Option<crate::symmetry::Symmetry>,
) -> Result<(Outcome, Revert)> {
    check_nodes(&nodes)?;
    if nodes.len() < 3 {
        return Err(invalid("a figure needs at least three nodes".into()));
    }
    let old = lines_layer(doc, layer, true)?;
    if old.kind != LineworkKind::Shape {
        return Err(invalid("figures require a shape layer".into()));
    }
    let mut new = (*old).clone();
    let path = add_shape(
        &mut new,
        (PenStyle::default().ink(), nodes, true),
        PenCurve::Normal,
    );
    let Color([r, g, b]) = color;
    new.shapes.last_mut().unwrap().style = Style::Fill {
        symmetry: symmetry.map(Into::into),
        color: model::color_from_rgba8([r, g, b, 255]),
        extra: Vec::new(),
    };
    let revert = replace(doc, layer, new)?;
    Ok((Outcome::PathAdded { layer, path }, revert))
}
