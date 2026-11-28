//! Geometry of SAI's path editing tools. All coordinates in commands are canvas pixels.
//! Node indices are zero based, in the order returned by get_pen_paths.

use super::{ControlPoint, CurveType, Linework, Path, Pt, Shape, curve, model};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct NodeRef {
    pub path: u32,
    pub node: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleMode {
    Rotate,
    Stretch,
    Bend,
    Redraw,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum GeometryEdit {
    /// Split the outgoing cubic at its parameter t, redistributing both pressure channels.
    InsertNode {
        target: NodeRef,
        t: f64,
    },
    DeleteNode {
        target: NodeRef,
    },
    Duplicate {
        path: u32,
        delta: Pt,
    },
    /// Move the complete figure owning the path, including its symmetry origin.
    MoveShape {
        path: u32,
        delta: Pt,
    },
    Connect {
        from: NodeRef,
        to: NodeRef,
    },
    /// Transform the selected nodes and both handles. Select all nodes to transform a path.
    Transform {
        nodes: Vec<NodeRef>,
        matrix: [f64; 6],
    },
    /// Drag a control point or a temporary point at a cubic parameter, between deformation anchors.
    Deform {
        target: NodeRef,
        fraction: Option<f64>,
        delta: Pt,
    },
    DeformAnchor {
        target: NodeRef,
    },
    Corner {
        target: NodeRef,
    },
    /// Destination of the grabbed handle, in absolute canvas coordinates.
    Handle {
        target: NodeRef,
        incoming: bool,
        mode: HandleMode,
        at: Pt,
    },
}

/// Byte 7 of the eight-byte `inko` field controls translation snapping. When it
/// is nonzero, path and shape moves round the drag delta to whole pixels.
pub fn path_translation(style: &super::Style, delta: Pt) -> Pt {
    if snaps_translation(style) {
        delta.map(f64::round_ties_even)
    } else {
        delta
    }
}

pub fn snaps_translation(style: &super::Style) -> bool {
    matches!(style, super::Style::Ink(ink) if ink.inko_tail[1] != 0)
}

fn check_coords(p: Pt) -> Result<(), String> {
    if p.iter().all(|v| v.is_finite() && v.abs() <= 1e7) {
        Ok(())
    } else {
        Err("coordinates must be finite and within 10000000 pixels".into())
    }
}

fn add(a: Pt, b: Pt) -> Pt {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: Pt, b: Pt) -> Pt {
    [a[0] - b[0], a[1] - b[1]]
}

fn locate(w: &Linework, id: u32) -> Result<(usize, usize), String> {
    w.find_path(id).ok_or_else(|| format!("missing path {id}"))
}

fn control(p: &mut Path, idx: usize) -> Result<&mut ControlPoint, String> {
    p.points
        .get_mut(idx)
        .ok_or_else(|| format!("missing node {idx}"))
}

fn refresh(p: &mut Path) {
    let handles = match p.curve {
        CurveType::Normal => curve::normal_handles,
        CurveType::Ver1 => curve::ver1_handles,
        _ => return,
    };
    let points = p.points.iter().map(|cp| cp.point).collect::<Vec<_>>();
    let sharp = p.points.iter().map(|cp| cp.pointed).collect::<Vec<_>>();
    for (cp, (h1, h2)) in p.points.iter_mut().zip(handles(&points, &sharp, p.closed)) {
        cp.handle_in = h1;
        cp.handle_out = h2;
    }
}

/// Split the cubic, divide the pressure records by arc-length fraction, and
/// assign new pressure IDs on the second half.
fn insert_node(p: &mut Path, index: usize, t: f64) -> Result<(), String> {
    if !(t > 0.0 && t < 1.0) || p.points.len() >= 10_000 {
        return Err("inserting a node needs an interior parameter and room in the path".into());
    }
    let nodes = super::abs_nodes(p);
    let segments = curve::segments(&nodes, p.closed);
    let f = segments
        .get(index)
        .and_then(|s| curve::arc_fraction(s, t))
        .filter(|f| *f > 0.0 && *f < 1.0)
        .ok_or("no interior arc at this parameter")?;
    let (weight, second) = p
        .interpolated_pressure(index, f)
        .map_err(|e| e.to_string())?;
    let ids: Vec<_> = p.points.iter().map(|n| n.id).collect();
    let id = super::available_ids(&ids)
        .next()
        .ok_or("node ID space exhausted")?;
    let split = curve::split(&nodes, p.closed, index, t);
    let marks = &mut p.points[index].pressure;
    let mut pressure = marks.split_off(marks.partition_point(|q| q.pos < f));
    for q in marks {
        q.pos /= f;
    }
    for (i, q) in pressure.iter_mut().enumerate() {
        q.id = i as u32 + 1;
        q.pos = (q.pos - f) / (1.0 - f);
    }
    p.points.insert(
        index + 1,
        ControlPoint {
            id,
            point: sub(split[index + 1].point, p.offset),
            handle_in: [0.; 2],
            handle_out: [0.; 2],
            weight,
            second,
            rest: [0; 3],
            pointed: false,
            pressure,
        },
    );
    for (cp, n) in p.points.iter_mut().zip(split) {
        cp.handle_in = sub(n.handle_in, p.offset);
        cp.handle_out = sub(n.handle_out, p.offset);
    }
    refresh(p);
    Ok(())
}

/// Removing the last node of an open path clears the previous segment's marks.
/// When two segments merge, remap their marks in proportion to segment length.
fn remove_node(p: &mut Path, index: usize) -> Result<(), String> {
    control(p, index)?;
    let count = p.points.len();
    if count > 1 && (p.closed || index > 0) {
        let previous = (index + count - 1) % count;
        if !p.closed && index + 1 == count {
            p.points[previous].pressure.clear();
        } else {
            let segments = curve::segments(&super::abs_nodes(p), p.closed);
            let a = curve::segment_length(&segments[previous]);
            let b = curve::segment_length(&segments[index]);
            let f = if a + b > 0.0 { a / (a + b) } else { 0.5 };
            let mut moved = std::mem::take(&mut p.points[index].pressure);
            let dest = &mut p.points[previous].pressure;
            let ids: Vec<_> = dest.iter().map(|q| q.id).collect();
            let mut free = super::available_ids(&ids);
            for q in dest.iter_mut() {
                q.pos *= f;
            }
            for q in &mut moved {
                q.pos = f + q.pos * (1.0 - f);
                q.id = free.next().ok_or("pressure ID space exhausted")?;
            }
            dest.append(&mut moved);
        }
    }
    p.points.remove(index);
    refresh(p);
    Ok(())
}

fn handle(
    p: &mut Path,
    idx: usize,
    incoming: bool,
    mode: HandleMode,
    at: Pt,
) -> Result<(), String> {
    if p.curve != CurveType::Bezier {
        return Err("Bezier handles require a Bezier path".into());
    }
    check_coords(at)?;
    let at = sub(at, p.offset);
    let cp = control(p, idx)?;
    let (moved, other) = if incoming {
        (&mut cp.handle_in, &mut cp.handle_out)
    } else {
        (&mut cp.handle_out, &mut cp.handle_in)
    };
    let center = cp.point;
    let vector = sub(at, center);
    let length = vector[0].hypot(vector[1]);
    match mode {
        HandleMode::Stretch => {
            let v = sub(*moved, center);
            let norm = v[0].hypot(v[1]);
            if norm > 0.0 {
                let k = ((v[0] * vector[0] + v[1] * vector[1]) / (norm * norm)).max(0.0);
                *moved = add(center, [k * v[0], k * v[1]]);
            }
        }
        HandleMode::Rotate => {
            *moved = at;
            if !cp.pointed && length > 0.0 {
                let v = sub(*other, center);
                let k = -v[0].hypot(v[1]) / length;
                *other = add(center, [k * vector[0], k * vector[1]]);
            }
        }
        HandleMode::Bend => {
            cp.pointed = true;
            *moved = at;
        }
        HandleMode::Redraw => {
            cp.pointed = false;
            *moved = at;
            *other = sub(center, vector);
        }
    }
    Ok(())
}

/// A pressure record belongs to its outgoing segment. Reversal changes both owner and arc fraction.
fn reverse(points: &mut [ControlPoint]) {
    let mut last = Vec::new();
    for cp in points.iter_mut() {
        std::mem::swap(&mut cp.handle_in, &mut cp.handle_out);
        std::mem::swap(&mut cp.pressure, &mut last);
        cp.pressure.reverse();
        for q in &mut cp.pressure {
            q.pos = 1.0 - q.pos;
        }
    }
    points.reverse();
}

/// Keep the longer chain at each grabbed point. A tie retains
/// the prefix on the first path and the suffix on the second path.
fn join(first: &Path, start: usize, second: &Path, end: usize, id: u32) -> Result<Path, String> {
    if first.closed || second.closed {
        return Err("connect requires two open paths".into());
    }
    if start >= first.points.len() || end >= second.points.len() {
        return Err("missing join node".into());
    }
    let first_len = (start + 1).max(first.points.len() - start);
    let second_len = (end + 1).max(second.points.len() - end);
    if first_len.saturating_add(second_len) > model::MAX_PATH_NODES {
        return Err(format!(
            "More than {} nodes in a path",
            model::MAX_PATH_NODES
        ));
    }
    let before = if start < first.points.len() - start - 1 {
        let mut v = first.points[start..].to_vec();
        reverse(&mut v);
        v
    } else {
        first.points[..=start].to_vec()
    };
    let mut after = if end > second.points.len() - end - 1 {
        let mut v = second.points[..=end].to_vec();
        reverse(&mut v);
        v
    } else {
        second.points[end..].to_vec()
    };
    let mut path = first.clone();
    path.id = id;
    path.points = before;
    path.points
        .last_mut()
        .expect("join includes its anchor")
        .pressure
        .clear();
    let delta = sub(second.offset, first.offset);
    for cp in &mut after {
        for pos in [&mut cp.point, &mut cp.handle_in, &mut cp.handle_out] {
            *pos = add(*pos, delta);
        }
    }
    path.points.extend(after);
    for (idx, cp) in path.points.iter_mut().enumerate() {
        cp.id = idx as u32 + 1;
    }
    refresh(&mut path);
    Ok(path)
}

pub(crate) fn transform(w: &mut Linework, nodes: &[NodeRef], m: [f64; 6]) -> Result<(), String> {
    if nodes.is_empty() || !m.iter().all(|v| v.is_finite()) {
        return Err("transform requires nodes and a finite matrix".into());
    }
    let mut selected = BTreeMap::<u32, BTreeSet<usize>>::new();
    for n in nodes {
        selected.entry(n.path).or_default().insert(n.node);
    }
    for (id, indices) in selected {
        let (s, p) = locate(w, id)?;
        let path = &mut w.shapes[s].paths[p];
        let offset = path.offset;
        for idx in indices {
            let cp = control(path, idx)?;
            for v in [&mut cp.point, &mut cp.handle_in, &mut cp.handle_out] {
                let [x, y] = add(*v, offset);
                let q = [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]];
                check_coords(q)?;
                *v = sub(q, offset);
            }
        }
        refresh(path);
    }
    Ok(())
}

impl Linework {
    /// Use the selected vector geometry for the frame when nodes are selected.
    pub fn frame_bounds(&self, nodes: &[NodeRef]) -> Result<Option<(i32, i32, i32, i32)>, String> {
        if nodes.is_empty() {
            return Ok(self.transform_bounds());
        }
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for target in nodes {
            let (s, p) = locate(self, target.path)?;
            let path = &self.shapes[s].paths[p];
            let cp = path
                .points
                .get(target.node)
                .ok_or_else(|| format!("missing node {}", target.node))?;
            let mut include = |point: Pt, padding: f64| {
                for axis in 0..2 {
                    let v = point[axis] + path.offset[axis];
                    min[axis] = min[axis].min(v - padding);
                    max[axis] = max[axis].max(v + padding);
                }
            };
            // Give an anchor at integer coordinates a nonempty bounding rectangle.
            include(cp.point, 0.0001);
            if path.curve == CurveType::Bezier {
                include(cp.handle_in, 0.);
                include(cp.handle_out, 0.);
            }
        }
        Ok(Some((
            min[0].floor() as i32,
            min[1].floor() as i32,
            max[0].ceil() as i32,
            max[1].ceil() as i32,
        )))
    }

    /// Geometry shared by the frame preview, the committed command and journal replay.
    pub fn frame_transformed(
        &self,
        nodes: &[NodeRef],
        m: [f64; 6],
        keep_width: bool,
    ) -> Result<Linework, String> {
        if nodes.is_empty() {
            return Ok(self.transformed(m, !keep_width));
        }
        let mut result = self.clone();
        transform(&mut result, nodes, m)?;
        let scale = (m[0] * m[4] - m[1] * m[3]).abs().sqrt() as f32;
        if !keep_width && scale != 1.0 {
            let selected = nodes.iter().copied().collect::<BTreeSet<_>>();
            for shape in &mut result.shapes {
                scale_selected_widths(shape, &selected, scale);
            }
        }
        Ok(result)
    }
}

/// A segment is selected when both ends are selected. Apply the local width
/// scale to affected anchors and intermediate pressure marks, leaving other
/// scales at one. Then normalize against the maximum.
fn scale_selected_widths(shape: &mut Shape, selected: &BTreeSet<NodeRef>, scale: f32) {
    let super::Style::Ink(style) = &mut shape.style else {
        return;
    };
    let included = |path: u32, node: usize| selected.contains(&NodeRef { path, node });
    let mut any = false;
    let mut all = true;
    for path in &shape.paths {
        for i in 0..path.points.len() {
            let hit = included(path.id, i);
            any |= hit;
            all &= hit;
        }
    }
    if !any || style.size <= 0. {
        return;
    }
    let maximum = if all { scale } else { scale.max(1.) };
    if maximum <= 0. || !maximum.is_finite() {
        return;
    }
    let new_size = (style.size * maximum).min(5000.);
    let weight = |v: f32, affected: bool| {
        let factor = if affected { scale } else { 1. };
        ((v * factor / maximum * new_size).min(5000.) / new_size).clamp(0., 5.)
    };
    style.has_inkd |= style.size != new_size;
    style.size = new_size;
    for path in &mut shape.paths {
        let count = path.points.len();
        for (i, cp) in path.points.iter_mut().enumerate() {
            let hit = included(path.id, i);
            cp.weight = weight(cp.weight, hit);
            let segment =
                hit && (i + 1 < count || path.closed) && included(path.id, (i + 1) % count);
            for mark in &mut cp.pressure {
                mark.weight = weight(mark.weight, segment);
            }
        }
    }
}

fn auto_curve(points: &[Pt], sharp: &[bool], closed: bool) -> Vec<curve::Node> {
    points
        .iter()
        .zip(curve::normal_handles(points, sharp, closed))
        .map(|(&point, (handle_in, handle_out))| curve::Node {
            point,
            handle_in,
            handle_out,
        })
        .collect()
}

fn rotate(v: Pt, angle: f64) -> Pt {
    let (s, c) = angle.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

/// Position and tangent at an arc-length fraction of a guide segment.
fn frame(seg: &[Pt; 4], fraction: f64) -> (Pt, f64) {
    let table = curve::ArcTable::new(seg);
    let t = table.parameter(fraction * table.length());
    let u = 1.0 - t;
    let tangent: Pt = std::array::from_fn(|i| {
        u * u * (seg[1][i] - seg[0][i])
            + 2.0 * u * t * (seg[2][i] - seg[1][i])
            + t * t * (seg[3][i] - seg[2][i])
    });
    (curve::cubic_at(seg, t), tangent[1].atan2(tangent[0]))
}

fn direction(nodes: &[curve::Node], i: usize, closed: bool) -> f64 {
    let n = nodes[i];
    let mut left = sub(n.point, n.handle_in);
    let mut right = sub(n.handle_out, n.point);
    if left == [0.0; 2] && (i > 0 || closed) {
        left = sub(n.point, nodes[(i + nodes.len() - 1) % nodes.len()].point);
    }
    if right == [0.0; 2] && (i + 1 < nodes.len() || closed) {
        right = sub(nodes[(i + 1) % nodes.len()].point, n.point);
    }
    if left == [0.0; 2] {
        return right[1].atan2(right[0]);
    }
    let angle = left[1].atan2(left[0]);
    if right == [0.0; 2] {
        return angle;
    }
    let difference = right[1].atan2(right[0]) - angle;
    angle + 0.5 * difference.sin().atan2(difference.cos())
}

/// Build a temporary Normal path from the grabbed point and fixed anchors.
/// Each intermediate point keeps its offset in the guide's tangent frame at
/// its original fraction of arc length. Sumi uses its adaptive arc table and
/// a signed tangent rotation. Exact numerical agreement with SAI 2 is unconfirmed.
fn deform(p: &mut Path, node: usize, fraction: Option<f64>, delta: Pt) -> Result<(), String> {
    check_coords(delta)?;
    if node >= p.points.len() {
        return Err("missing deformation node".into());
    }
    if p.closed && !p.points.iter().any(ControlPoint::deform_anchor) {
        return Err("the closed path needs a deformation anchor".into());
    }
    let mut sharp: Vec<_> = p.points.iter().map(|cp| cp.pointed).collect();
    let mut anchors: Vec<_> = p.points.iter().map(ControlPoint::deform_anchor).collect();
    let pts: Vec<_> = p.points.iter().map(|cp| cp.point).collect();
    let original = auto_curve(&pts, &sharp, p.closed);
    let mut guide = if p.curve == CurveType::Bezier {
        original.clone()
    } else {
        p.points
            .iter()
            .map(|cp| curve::Node {
                point: cp.point,
                handle_in: cp.handle_in,
                handle_out: cp.handle_out,
            })
            .collect()
    };
    if !p.closed {
        anchors[0] = true;
        *anchors.last_mut().unwrap() = true;
    }
    let grabbed = if let Some(t) = fraction {
        if !(0.0..=1.0).contains(&t) || (!p.closed && node + 1 >= pts.len()) || pts.len() < 2 {
            return Err("invalid deformation segment".into());
        }
        guide = curve::split(&guide, p.closed, node, t);
        anchors.insert(node + 1, false);
        sharp.insert(node + 1, false);
        node + 1
    } else {
        node
    };
    let len = guide.len();
    let mut keep = vec![true; len];
    for forward in [false, true] {
        let mut i = grabbed;
        for _ in 1..len {
            if !p.closed && ((!forward && i == 0) || (forward && i + 1 == len)) {
                break;
            }
            i = if forward {
                (i + 1) % len
            } else {
                (i + len - 1) % len
            };
            if anchors[i] {
                break;
            }
            keep[i] = false;
        }
    }
    let keys: Vec<_> = (0..len).filter(|&i| keep[i]).collect();
    let mut skeleton: Vec<_> = keys.iter().map(|&i| guide[i].point).collect();
    let corners: Vec<_> = keys.iter().map(|&i| sharp[i]).collect();
    let before = curve::segments(&auto_curve(&skeleton, &corners, p.closed), p.closed);
    let mut result: Vec<_> = guide.iter().map(|n| n.point).collect();
    let moving = keys.iter().position(|&i| i == grabbed).unwrap();
    skeleton[moving] = add(skeleton[moving], delta);
    result[grabbed] = skeleton[moving];
    let after = curve::segments(&auto_curve(&skeleton, &corners, p.closed), p.closed);
    let segments = curve::segments(&guide, p.closed);
    for (k, seg) in before.iter().enumerate() {
        let start = keys[k];
        let end = keys[(k + 1) % keys.len()];
        let count = (end + len - start) % len;
        if count < 2 {
            continue;
        }
        let lengths: Vec<_> = (0..count)
            .map(|n| curve::segment_length(&segments[(start + n) % len]))
            .collect();
        let total: f64 = lengths.iter().sum();
        let mut along = 0.0;
        for (n, length) in lengths.iter().take(count - 1).enumerate() {
            along += length;
            let ratio = if total > 0.0 { along / total } else { 0.0 };
            let i = (start + n + 1) % len;
            let (a, old_angle) = frame(seg, ratio);
            let (b, new_angle) = frame(&after[k], ratio);
            result[i] = add(b, rotate(sub(guide[i].point, a), new_angle - old_angle));
        }
    }
    if fraction.is_some() {
        result.remove(grabbed);
        sharp.remove(grabbed);
    }
    let projected = auto_curve(&result, &sharp, p.closed);
    for (i, cp) in p.points.iter_mut().enumerate() {
        check_coords(add(result[i], p.offset))?;
        if p.curve == CurveType::Bezier {
            let angle = direction(&projected, i, p.closed) - direction(&original, i, p.closed);
            cp.handle_in = add(result[i], rotate(sub(cp.handle_in, cp.point), angle));
            cp.handle_out = add(result[i], rotate(sub(cp.handle_out, cp.point), angle));
        }
        cp.point = result[i];
    }
    refresh(p);
    Ok(())
}

impl GeometryEdit {
    /// Called on a private working copy. A failed edit is discarded by the command handler.
    pub fn apply_to(&self, w: &mut Linework) -> Result<Option<u32>, String> {
        match self {
            Self::InsertNode { target, t } => {
                let (s, p) = locate(w, target.path)?;
                insert_node(&mut w.shapes[s].paths[p], target.node, *t)?;
                Ok(None)
            }
            Self::DeleteNode { target } => {
                let (s, p) = locate(w, target.path)?;
                remove_node(&mut w.shapes[s].paths[p], target.node)?;
                if w.shapes[s].paths[p].points.is_empty() {
                    w.shapes[s].paths.remove(p);
                    if w.shapes[s].paths.is_empty() {
                        w.shapes.remove(s);
                    }
                    model::relink(&mut w.shapes);
                }
                Ok(None)
            }
            Self::Duplicate { path, delta } => {
                check_coords(*delta)?;
                let (si, pi) = locate(w, *path)?;
                let mut copy = w.shapes[si].paths[pi].clone();
                copy.offset = add(copy.offset, path_translation(&w.shapes[si].style, *delta));
                check_coords(copy.offset)?;
                insert(w, si, copy)
            }
            Self::MoveShape { path, delta } => {
                check_coords(*delta)?;
                let (si, _) = locate(w, *path)?;
                let shape = &mut w.shapes[si];
                let delta = path_translation(&shape.style, *delta);
                // Apply the figure's symmetry offset once, on the first path.
                let symmetry = match &mut shape.style {
                    super::Style::Ink(ink) => &mut ink.symmetry,
                    super::Style::Fill { symmetry, .. } => symmetry,
                };
                if let Some(sym) = symmetry
                    && sym.count != 0
                {
                    sym.center = add(sym.center, delta);
                    check_coords(sym.center)?;
                }
                for p in &mut shape.paths {
                    p.offset = add(p.offset, delta);
                    check_coords(p.offset)?;
                }
                Ok(None)
            }
            Self::Connect { from, to } => {
                if from.path == to.path {
                    return Err("connect requires two distinct paths".into());
                }
                let (si, pi) = locate(w, from.path)?;
                let (sj, pj) = locate(w, to.path)?;
                let joined = join(
                    &w.shapes[si].paths[pi],
                    from.node,
                    &w.shapes[sj].paths[pj],
                    to.node,
                    0,
                )?;
                let id = insert(w, si, joined)?;
                for s in &mut w.shapes {
                    s.paths.retain(|p| p.id != from.path && p.id != to.path);
                }
                w.shapes.retain(|s| !s.paths.is_empty());
                model::relink(&mut w.shapes);
                Ok(id)
            }
            Self::Deform {
                target,
                fraction,
                delta,
            } => {
                let (s, p) = locate(w, target.path)?;
                deform(&mut w.shapes[s].paths[p], target.node, *fraction, *delta)?;
                Ok(None)
            }
            Self::Transform { nodes, matrix } => {
                transform(w, nodes, *matrix)?;
                Ok(None)
            }
            Self::Handle {
                target,
                incoming,
                mode,
                at,
            } => {
                let (s, p) = locate(w, target.path)?;
                handle(
                    &mut w.shapes[s].paths[p],
                    target.node,
                    *incoming,
                    *mode,
                    *at,
                )?;
                Ok(None)
            }
            Self::Corner { target } | Self::DeformAnchor { target } => {
                let (s, p) = locate(w, target.path)?;
                let path = &mut w.shapes[s].paths[p];
                let cp = control(path, target.node)?;
                if matches!(self, Self::DeformAnchor { .. }) {
                    // Toggle the deformation anchor in byte 56 of the serialized control point.
                    cp.toggle_deform_anchor();
                } else {
                    cp.pointed = !cp.pointed;
                    refresh(path);
                }
                Ok(None)
            }
        }
    }
}

fn insert(w: &mut Linework, after: usize, mut path: Path) -> Result<Option<u32>, String> {
    let id = model::first_free_path_id(&w.shapes);
    let sid = model::first_free_shape_id(&w.shapes);
    if w.find_path(id).is_some() || w.shapes.iter().any(|s| s.id == sid) {
        return Err("vector id space exhausted".into());
    }
    path.id = id;
    w.shapes.insert(
        after + 1,
        Shape {
            id: sid,
            next: 0,
            style: w.shapes[after].style.clone(),
            paths: vec![path],
        },
    );
    model::relink(&mut w.shapes);
    Ok(Some(id))
}
