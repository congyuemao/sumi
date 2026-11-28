//! Geometric erasing and crossing cuts for cubic linework.
use super::curve::{self, Node, Pt, dot, length, sub};
use super::model::PressurePoint;

#[derive(Clone, Debug, PartialEq)]
pub struct CutNode {
    pub node: Node,
    /// File identity and opaque bytes of a surviving node. A new cut has no ID yet.
    pub record: Option<(u32, [u8; 3])>,
    pub pointed: bool,
    pub weight: f64,
    pub second: f64,
    /// Original pressure records with arc positions relative to this segment.
    pub pressure: Vec<PressurePoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub nodes: Vec<CutNode>,
    pub closed: bool,
}

fn nodes_for(s: &[Pt; 4]) -> [Node; 2] {
    [
        Node {
            point: s[0],
            handle_in: s[0],
            handle_out: s[1],
        },
        Node {
            point: s[3],
            handle_in: s[2],
            handle_out: s[3],
        },
    ]
}

fn halves(s: &[Pt; 4], t: f64) -> ([Pt; 4], [Pt; 4]) {
    let ns = curve::split(&nodes_for(s), false, 0, t);
    let ss = curve::segments(&ns, false);
    (ss[0], ss[1])
}

fn portion(s: &[Pt; 4], lo: f64, hi: f64) -> [Pt; 4] {
    let left = if hi == 1.0 { *s } else { halves(s, hi).0 };
    if lo == 0.0 {
        left
    } else {
        halves(&left, lo / hi).1
    }
}

fn distance(p: Pt, a: Pt, b: Pt) -> f64 {
    let v = sub(b, a);
    let d = dot(v, v);
    let t = if d == 0.0 {
        0.0
    } else {
        (dot(sub(p, a), v) / d).clamp(0.0, 1.0)
    };
    length(sub(p, [a[0] + t * v[0], a[1] + t * v[1]]))
}

fn stroke_distance(p: Pt, stroke: &[Pt]) -> f64 {
    stroke
        .windows(2)
        .map(|w| distance(p, w[0], w[1]))
        .fold(length(sub(p, stroke[0])), f64::min)
}

fn append_range(out: &mut Vec<(f64, f64)>, lo: f64, hi: f64) {
    if let Some(last) = out.last_mut()
        && (last.1 - lo).abs() < 1e-12
    {
        last.1 = hi;
    } else {
        out.push((lo, hi));
    }
}

// Distance to a polyline is 1-Lipschitz. The control hull bounds every point
// of this subcurve, so large wholly inside/outside spans need no sampling.
fn erased(
    s: &[Pt; 4],
    span: (f64, f64),
    stroke: &[Pt],
    radii: &impl Fn(f64, f64) -> (f64, f64),
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) {
    let p = curve::cubic_at(s, 0.5);
    let reach = s.iter().map(|&q| length(sub(q, p))).fold(0.0, f64::max);
    let d = stroke_distance(p, stroke);
    let (min_radius, max_radius) = radii(span.0, span.1);
    if d - reach >= max_radius {
        return;
    }
    let mid = (span.0 + span.1) * 0.5;
    if d + reach < min_radius || ((reach < 0.0005 || depth >= 40) && d < radii(mid, mid).0) {
        append_range(out, span.0, span.1);
    } else if reach >= 0.0005 && depth < 40 {
        let (a, b) = halves(s, 0.5);
        erased(&a, (span.0, mid), stroke, radii, depth + 1, out);
        erased(&b, (mid, span.1), stroke, radii, depth + 1, out);
    }
}

pub(crate) struct Path<'a> {
    nodes: &'a [CutNode],
    closed: bool,
    segs: Vec<[Pt; 4]>,
    starts: Vec<f64>,
    weights: Vec<curve::Knot>,
    seconds: Vec<curve::Knot>,
}
impl<'a> Path<'a> {
    pub(crate) fn new(nodes: &'a [CutNode], closed: bool) -> Self {
        let ns: Vec<_> = nodes.iter().map(|n| n.node).collect();
        let segs = curve::segments(&ns, closed);
        let lengths: Vec<_> = segs.iter().map(curve::segment_length).collect();
        let mut starts = vec![0.0];
        for len in &lengths {
            starts.push(starts.last().unwrap() + len);
        }
        let knots = |second| {
            let weights: Vec<_> = nodes
                .iter()
                .map(|n| if second { n.second } else { n.weight })
                .collect();
            let pp: Vec<_> = nodes
                .iter()
                .map(|n| {
                    n.pressure
                        .iter()
                        .map(|p| (p.pos, f64::from(if second { p.second } else { p.weight })))
                        .collect()
                })
                .collect();
            curve::knots_with_lengths(&ns, &weights, &pp, &lengths)
        };
        Self {
            nodes,
            closed,
            segs,
            starts,
            weights: knots(false),
            seconds: knots(true),
        }
    }

    pub(crate) fn width_pressure(&self, seg: usize, t: f64) -> f64 {
        let distance = self.segs.get(seg).map_or(0.0, |s| {
            self.starts[seg] + curve::segment_length(&halves(s, t).0)
        });
        curve::pressure_at(&self.weights, distance)
    }

    /// Cut with the local stroke width throughout the sweep, including tapered ends.
    pub(crate) fn erase(
        &self,
        stroke: &[Pt],
        radius: impl Fn(f64) -> f64,
        min_len: f64,
    ) -> Option<Vec<Piece>> {
        if stroke.is_empty() {
            return None;
        }
        if self.segs.is_empty() {
            return self
                .nodes
                .first()
                .filter(|n| stroke_distance(n.node.point, stroke) < radius(n.weight))
                .map(|_| Vec::new());
        }
        let mut removed = Vec::new();
        for (i, s) in self.segs.iter().enumerate() {
            let table = curve::ArcTable::new(s);
            let radii = |lo, hi| {
                let arc = |t| self.starts[i] + table.distance_at(t - i as f64);
                let (a, b) = (arc(lo), arc(hi));
                let left = curve::pressure_at(&self.weights, a);
                let right = curve::pressure_at(&self.weights, b);
                // Pressure is monotone between adjacent knots. Bound this span
                // by its endpoints and any intervening control or pressure marks.
                let start = self.weights.partition_point(|k| k.at < a);
                let end = self.weights.partition_point(|k| k.at <= b);
                let (low, high) = self.weights[start..end]
                    .iter()
                    .fold((left.min(right), left.max(right)), |(low, high), k| {
                        (low.min(k.value), high.max(k.value))
                    });
                (radius(low), radius(high))
            };
            erased(
                s,
                (i as f64, (i + 1) as f64),
                stroke,
                &radii,
                0,
                &mut removed,
            );
        }
        (!removed.is_empty()).then(|| self.remaining(&removed, self.closed, min_len))
    }

    fn endpoint(&self, i: usize, t: f64, arc: f64, p: Pt) -> CutNode {
        if t == 0.0 {
            return self.nodes[i].clone();
        }
        if t == 1.0 {
            return self.nodes[(i + 1) % self.nodes.len()].clone();
        }
        CutNode {
            record: None,
            node: Node {
                point: p,
                handle_in: p,
                handle_out: p,
            },
            pointed: false,
            weight: curve::pressure_at(&self.weights, self.starts[i] + arc),
            second: curve::pressure_at(&self.seconds, self.starts[i] + arc),
            pressure: Vec::new(),
        }
    }

    fn piece(&self, lo: f64, hi: f64, min_len: f64) -> Option<Piece> {
        let mut nodes: Vec<CutNode> = Vec::new();
        let mut total = 0.0;
        for k in lo.floor() as usize..hi.ceil() as usize {
            let i = k % self.segs.len();
            let a = (lo - k as f64).max(0.0);
            let b = (hi - k as f64).min(1.0);
            if b <= a {
                continue;
            }
            let s = portion(&self.segs[i], a, b);
            let len = curve::segment_length(&s);
            total += len;
            let start = if a == 0.0 {
                0.0
            } else {
                curve::segment_length(&portion(&self.segs[i], 0.0, a))
            };
            let full = self.starts[i + 1] - self.starts[i];
            let mut left = self.endpoint(i, a, start, s[0]);
            let mut right = self.endpoint(i, b, start + len, s[3]);
            left.node.handle_out = s[1];
            left.pressure = self.nodes[i]
                .pressure
                .iter()
                .filter_map(|mark| {
                    let d = mark.pos * full - start;
                    (len > 0.0 && d >= -1e-8 && d <= len + 1e-8).then(|| PressurePoint {
                        pos: (d / len).clamp(0.0, 1.0),
                        ..mark.clone()
                    })
                })
                .collect();
            left.pressure.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            right.node.handle_in = s[2];
            right.pressure.clear();
            if let Some(previous) = nodes.last_mut() {
                previous.node.handle_out = left.node.handle_out;
                previous.pressure = left.pressure;
            } else {
                nodes.push(left);
            }
            nodes.push(right);
        }
        if nodes.len() < 2 || total <= 0.0 || total < min_len {
            return None;
        }
        if self.closed || lo != 0.0 {
            nodes.first_mut().unwrap().pointed = false;
        }
        if self.closed || hi != self.segs.len() as f64 {
            nodes.last_mut().unwrap().pointed = false;
        }
        Some(Piece {
            nodes,
            closed: false,
        })
    }

    fn remaining(&self, removed: &[(f64, f64)], closed: bool, min_len: f64) -> Vec<Piece> {
        let end = self.segs.len() as f64;
        if end == 0.0 {
            return Vec::new();
        }
        let mut kept = Vec::new();
        let mut at = 0.0;
        for &(a, b) in removed {
            if a > at {
                kept.push((at, a));
            }
            at = at.max(b);
        }
        if at < end {
            kept.push((at, end));
        }
        if closed && kept.len() >= 2 && kept[0].0 == 0.0 && kept.last().unwrap().1 == end {
            let first = kept.remove(0);
            let last = kept.pop().unwrap();
            kept.insert(0, (last.0, end + first.1));
        }
        kept.into_iter()
            .filter_map(|(a, b)| self.piece(a, b, min_len))
            .collect()
    }
}

/// Remove the parts strictly inside the swept eraser; untouched paths return `None`.
/// Boundaries use adaptive control hull tests to subpixel accuracy, while retained
/// geometry uses exact de Casteljau subdivision and pressure uses original arc knots.
pub fn erase(
    nodes: &[CutNode],
    closed: bool,
    stroke: &[Pt],
    radius: f64,
    min_len: f64,
) -> Option<Vec<Piece>> {
    if stroke.is_empty() || radius <= 0.0 || radius.is_nan() {
        return None;
    }
    Path::new(nodes, closed).erase(stroke, |_| radius, min_len)
}

fn place(p: (usize, f64), count: usize) -> Option<f64> {
    (p.0 < count && p.1.is_finite()).then(|| p.0 as f64 + p.1.clamp(0.0, 1.0))
}

/// Remove between the closest crossings surrounding `touched`, wrapping on loops.
/// With fewer than two distinct cuts a closed path is completely erased.
pub fn erase_between(
    nodes: &[CutNode],
    closed: bool,
    touched: (usize, f64),
    cuts: &[(usize, f64)],
    min_len: f64,
) -> Vec<Piece> {
    let path = Path::new(nodes, closed);
    let end = path.segs.len() as f64;
    let Some(t) = place(touched, path.segs.len()) else {
        return Vec::new();
    };
    let mut cs: Vec<_> = cuts
        .iter()
        .filter_map(|&p| place(p, path.segs.len()))
        .map(|p| if closed && p == end { 0.0 } else { p })
        .collect();
    cs.sort_by(f64::total_cmp);
    cs.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
    if closed && cs.len() < 2 {
        return Vec::new();
    }
    let t = if closed && t == end { 0.0 } else { t };
    // A touch exactly on a crossing selects the following interval.
    let before = cs.iter().copied().rev().find(|&p| p <= t);
    let after = cs.iter().copied().find(|&p| p > t);
    if closed {
        let a = before.unwrap_or(*cs.last().unwrap());
        let b = after.unwrap_or(cs[0]);
        if a >= b {
            path.remaining(&[(0.0, b), (a, end)], true, min_len)
        } else {
            path.remaining(&[(a, b)], true, min_len)
        }
    } else {
        path.remaining(
            &[(before.unwrap_or(0.0), after.unwrap_or(end))],
            false,
            min_len,
        )
    }
}

#[derive(Clone, Copy)]
struct Edge {
    seg: usize,
    lo: f64,
    hi: f64,
    a: Pt,
    b: Pt,
}
fn edges(s: &[Pt; 4], seg: usize, lo: f64, hi: f64, depth: u32, out: &mut Vec<Edge>) {
    let deviation = (1..=2)
        .map(|i| {
            let t = i as f64 / 3.0;
            length(sub(
                s[i],
                [
                    s[0][0] + t * (s[3][0] - s[0][0]),
                    s[0][1] + t * (s[3][1] - s[0][1]),
                ],
            ))
        })
        .fold(0.0, f64::max);
    if deviation <= 0.001 || depth >= 24 {
        out.push(Edge {
            seg,
            lo,
            hi,
            a: s[0],
            b: s[3],
        });
    } else {
        let (a, b) = halves(s, 0.5);
        let mid = (lo + hi) * 0.5;
        edges(&a, seg, lo, mid, depth + 1, out);
        edges(&b, seg, mid, hi, depth + 1, out);
    }
}
fn cross(a: Pt, b: Pt) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn derivative(s: &[Pt; 4], t: f64) -> Pt {
    std::array::from_fn(|i| {
        3.0 * ((1.0 - t).powi(2) * (s[1][i] - s[0][i])
            + 2.0 * (1.0 - t) * t * (s[2][i] - s[1][i])
            + t * t * (s[3][i] - s[2][i]))
    })
}

/// Find transverse crossings by adaptive polylines followed by cubic Newton
/// refinement. Collinear overlaps are not isolated crossings and are omitted.
pub fn intersections(
    a: &[Node],
    a_closed: bool,
    b: &[Node],
    b_closed: bool,
    same: bool,
) -> Vec<(usize, f64)> {
    let sa = curve::segments(a, a_closed);
    let sb = curve::segments(b, b_closed);
    let flatten = |ss: &[[Pt; 4]]| {
        let mut out = Vec::new();
        for (i, s) in ss.iter().enumerate() {
            edges(s, i, 0.0, 1.0, 0, &mut out);
        }
        out
    };
    if let (Some(x), Some(y)) = (curve::bounds(a), curve::bounds(b))
        && (x[2] < y[0] || y[2] < x[0] || x[3] < y[1] || y[3] < x[1])
    {
        return Vec::new();
    }
    let ea = flatten(&sa);
    let eb = flatten(&sb);
    let mut out = Vec::new();
    for (i, x) in ea.iter().enumerate() {
        for (j, y) in eb.iter().enumerate() {
            if same && j <= i {
                continue;
            }
            if (0..2).any(|k| {
                x.a[k].max(x.b[k]) < y.a[k].min(y.b[k]) || y.a[k].max(y.b[k]) < x.a[k].min(x.b[k])
            }) {
                continue;
            }
            let u = sub(x.b, x.a);
            let v = sub(y.b, y.a);
            let det = cross(u, v);
            if det.abs() <= 1e-14 * length(u) * length(v) {
                continue;
            }
            let w = sub(y.a, x.a);
            let r = cross(w, v) / det;
            let q = cross(w, u) / det;
            if !(-1e-9..=1.0 + 1e-9).contains(&r) || !(-1e-9..=1.0 + 1e-9).contains(&q) {
                continue;
            }
            let mut t = x.lo + r * (x.hi - x.lo);
            let mut z = y.lo + q * (y.hi - y.lo);
            for _ in 0..16 {
                let delta = sub(
                    curve::cubic_at(&sb[y.seg], z),
                    curve::cubic_at(&sa[x.seg], t),
                );
                let da = derivative(&sa[x.seg], t);
                let db = derivative(&sb[y.seg], z);
                let d = cross(da, db);
                if d.abs() < 1e-20 {
                    break;
                }
                t = (t + cross(delta, db) / d).clamp(0.0, 1.0);
                z = (z + cross(delta, da) / d).clamp(0.0, 1.0);
            }
            if length(sub(
                curve::cubic_at(&sa[x.seg], t),
                curve::cubic_at(&sb[y.seg], z),
            )) > 0.005
            {
                continue;
            }
            if same {
                let at = x.seg as f64 + t;
                let bt = y.seg as f64 + z;
                if (at - bt).abs() < 1e-6
                    || (a_closed && ((at - bt).abs() - sa.len() as f64).abs() < 1e-6)
                {
                    continue;
                }
                out.push((y.seg, z));
            }
            out.push((x.seg, t));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out.dedup_by(|a, b| a.0 == b.0 && (a.1 - b.1).abs() <= 1e-6);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(p: Pt) -> CutNode {
        CutNode {
            record: None,
            node: Node {
                point: p,
                handle_in: p,
                handle_out: p,
            },
            pointed: true,
            weight: 1.0,
            second: 1.0,
            pressure: vec![],
        }
    }
    fn line() -> Vec<CutNode> {
        vec![node([0.0, 0.0]), node([100.0, 0.0])]
    }
    fn geometry(ns: &[CutNode]) -> Vec<Node> {
        ns.iter().map(|n| n.node).collect()
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 0.05, "{a} != {b}");
    }
    #[test]
    fn tapered_cut_keeps_the_thin_end_during_a_wide_to_thin_sweep() {
        let mut ns = line();
        ns[0].weight = 0.25;
        ns[1].weight = 4.;
        let path = Path::new(&ns, false);
        let pieces = path
            .erase(&[[100., 10.], [0., 10.]], |w| 1. + 4. * w, 0.)
            .unwrap();
        assert_eq!(pieces.len(), 1);
        near(pieces[0].nodes[0].node.point[0], 0.);
        near(
            pieces[0].nodes.last().unwrap().node.point[0],
            100. * (2.25 - 0.25) / (4. - 0.25),
        );
    }

    #[test]
    fn dab_pressure_and_untouched() {
        let mut ns = line();
        ns[0].weight = 0.2;
        ns[0].second = 0.8;
        ns[1].second = 0.2;
        let ps = erase(&ns, false, &[[50.0, 0.0]], 10.0, 0.0).unwrap();
        assert_eq!(ps.len(), 2);
        let end = ps[0].nodes.last().unwrap();
        near(end.node.point[0], 40.0);
        near(ps[1].nodes[0].node.point[0], 60.0);
        near(end.weight, 0.52);
        near(end.second, 0.56);
        assert!(!end.pointed);
        assert_eq!(erase(&ns, false, &[[50.0, 30.0]], 10.0, 0.0), None);
        assert_eq!(erase(&ns, false, &[[50.0, 0.0]], 60.0, 0.0), Some(vec![]));
    }
    #[test]
    fn swept_stroke_and_tiny_radius() {
        let ns = line();
        let ps = erase(&ns, false, &[[20.0, -50.0], [80.0, 50.0]], 3.0, 0.0).unwrap();
        assert_eq!(ps.len(), 2);
        let ps = erase(&ns, false, &[[43.123, 0.0]], 0.01, 0.0).unwrap();
        assert_eq!(ps.len(), 2);
        near(ps[0].nodes.last().unwrap().node.point[0], 43.113);
        assert_eq!(erase(&ns, false, &[[50.0, 10.0]], 10.0, 0.0), None);
    }
    #[test]
    fn curved_pieces_preserve_geometry() {
        let points = [[0.0, 0.0], [50.0, 60.0], [110.0, 0.0]];
        let handles = curve::normal_handles(&points, &[false; 3], false);
        let ns: Vec<_> = points
            .iter()
            .zip(handles)
            .map(|(&p, (a, b))| {
                let mut n = node(p);
                n.node.handle_in = a;
                n.node.handle_out = b;
                n
            })
            .collect();
        let original = geometry(&ns);
        let dab = curve::cubic_at(&curve::segments(&original, false)[1], 0.5);
        let pieces = erase(&ns, false, &[dab], 8.0, 0.0).unwrap();
        assert_eq!(pieces.len(), 2);
        for piece in pieces {
            for s in curve::segments(&geometry(&piece.nodes), false) {
                for k in 0..=10 {
                    assert!(
                        curve::nearest(&original, false, curve::cubic_at(&s, k as f64 / 10.0))
                            .unwrap()
                            .0
                            < 0.05
                    );
                }
            }
        }
    }
    #[test]
    fn closed_wrap_and_pressure_position() {
        let square: Vec<_> = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]
            .into_iter()
            .map(node)
            .collect();
        let ps = erase(&square, true, &[[50.0, 0.0]], 10.0, 0.0).unwrap();
        assert_eq!(ps.len(), 1);
        assert!(!ps[0].closed);
        for n in &square {
            assert!(
                ps[0]
                    .nodes
                    .iter()
                    .any(|p| p.node.point == n.node.point && p.pointed)
            );
        }
        let mut ns = line();
        ns[0].pressure.push(PressurePoint {
            id: 25,
            pos: 0.75,
            weight: 0.4,
            second: 0.6,
            rest: [2, 4, 8, 16],
        });
        let original = curve::at_fraction(&curve::segments(&geometry(&ns), false)[0], 0.75);
        let ps = erase(&ns, false, &[[50.0, 0.0]], 10.0, 0.0).unwrap();
        let right = &ps[1];
        assert_eq!(right.nodes[0].pressure.len(), 1);
        let mark = &right.nodes[0].pressure[0];
        let p = curve::at_fraction(
            &curve::segments(&geometry(&right.nodes), false)[0],
            mark.pos,
        );
        assert!(length(sub(p, original)) < 0.01);
        assert_eq!((mark.weight, mark.second), (0.4, 0.6));
        assert_eq!((mark.id, mark.rest), (25, [2, 4, 8, 16]));
        assert!(ps[0].nodes[0].pressure.is_empty());
    }
    #[test]
    fn crossings_and_self_crossings() {
        let a = geometry(&[node([0.0, 0.0]), node([100.0, 100.0])]);
        let b = geometry(&[node([0.0, 100.0]), node([100.0, 0.0])]);
        let hits = intersections(&a, false, &b, false, false);
        assert_eq!(hits.len(), 1);
        near(hits[0].1, 0.5);
        let parallel = geometry(&[node([0.0, 10.0]), node([100.0, 110.0])]);
        assert!(intersections(&a, false, &parallel, false, false).is_empty());
        let eight = geometry(&[
            node([0.0, 0.0]),
            node([100.0, 100.0]),
            node([0.0, 100.0]),
            node([100.0, 0.0]),
        ]);
        let hits = intersections(&eight, true, &eight, true, true);
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].0, hits[1].0), (0, 2));
        near(hits[0].1, 0.5);
        let plain = geometry(&[node([0.0, 0.0]), node([50.0, 20.0]), node([100.0, 0.0])]);
        assert!(intersections(&plain, false, &plain, false, true).is_empty());
    }
    #[test]
    fn intersection_mode_and_closed_mode() {
        let ns = line();
        let other = geometry(&[
            node([30.0, -10.0]),
            node([30.0, 10.0]),
            node([70.0, 10.0]),
            node([70.0, -10.0]),
        ]);
        let cuts = intersections(&geometry(&ns), false, &other, false, false);
        assert_eq!(cuts.len(), 2);
        let ps = erase_between(&ns, false, (0, 0.5), &cuts, 0.0);
        assert_eq!(ps.len(), 2);
        near(ps[0].nodes.last().unwrap().node.point[0], 30.0);
        near(ps[1].nodes[0].node.point[0], 70.0);
        let ps = erase_between(&ns, false, (0, 0.1), &cuts, 0.0);
        assert_eq!(ps.len(), 1);
        near(ps[0].nodes[0].node.point[0], 30.0);
        near(ps[0].nodes.last().unwrap().node.point[0], 100.0);
        let sq: Vec<_> = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]
            .into_iter()
            .map(node)
            .collect();
        assert!(erase_between(&sq, true, (0, 0.7), &[(0, 0.5)], 0.0).is_empty());
        let ps = erase_between(&sq, true, (0, 0.0), &[(0, 0.5), (3, 0.5)], 0.0);
        assert_eq!(ps.len(), 1);
        near(ps[0].nodes[0].node.point[0], 50.0);
        near(ps[0].nodes.last().unwrap().node.point[1], 50.0);
        let ps = erase_between(&sq, true, (1, 0.0), &[(0, 0.5), (3, 0.5)], 0.0);
        assert_eq!(ps.len(), 1);
        assert!(ps[0].nodes.iter().any(|n| n.node.point == [0.0, 0.0]));
    }
    #[test]
    fn short_and_degenerate() {
        let ns = line();
        let ps = erase(&ns, false, &[[50.0, 0.0]], 49.0, 2.0).unwrap();
        assert!(ps.is_empty());
        assert_eq!(erase(&[], false, &[[0.0, 0.0]], 1.0, 0.0), None);
        assert_eq!(
            erase(&ns[..1], false, &[[0.0, 0.0]], 1.0, 0.0),
            Some(vec![])
        );
        assert_eq!(erase(&ns, false, &[[0.0, 0.0]], 0.0, 0.0), None);
        assert_eq!(erase(&ns, false, &[], 1.0, 0.0), None);
        assert!(erase_between(&[], true, (0, 0.0), &[], 0.0).is_empty());
        assert!(intersections(&[], false, &geometry(&ns), false, false).is_empty());
        let zero = vec![node([0.0, 0.0]); 2];
        assert_eq!(erase(&zero, false, &[[0.0, 0.0]], 1.0, 0.0), Some(vec![]));
    }
}
