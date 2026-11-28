//! Canvas-space cubic curves and SAI linework handle and pressure rules.

pub type Pt = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    pub point: Pt,
    pub handle_in: Pt,
    pub handle_out: Pt,
}

pub(super) fn sub(a: Pt, b: Pt) -> Pt {
    [a[0] - b[0], a[1] - b[1]]
}
pub(super) fn dot(a: Pt, b: Pt) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub(super) fn length(p: Pt) -> f64 {
    p[0].hypot(p[1])
}
fn mix(a: Pt, b: Pt, t: f64) -> Pt {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Cubics in traversal order, including the closing segment when requested.
pub fn segments(nodes: &[Node], closed: bool) -> Vec<[Pt; 4]> {
    if nodes.len() < 2 {
        return Vec::new();
    }
    let count = nodes.len() - usize::from(!closed);
    (0..count)
        .map(|i| {
            let a = nodes[i];
            let b = nodes[(i + 1) % nodes.len()];
            [a.point, a.handle_out, b.handle_in, b.point]
        })
        .collect()
}

pub fn cubic_at(s: &[Pt; 4], t: f64) -> Pt {
    let u = 1.0 - t;
    std::array::from_fn(|i| {
        u * u * u * s[0][i]
            + 3.0 * u * u * t * s[1][i]
            + 3.0 * u * t * t * s[2][i]
            + t * t * t * s[3][i]
    })
}

/// Equal parameter subdivisions; zero parts is treated as one.
pub fn flatten(nodes: &[Node], closed: bool, parts: usize) -> Vec<Pt> {
    let mut out: Vec<_> = nodes.first().map(|n| n.point).into_iter().collect();
    let parts = parts.max(1);
    for s in segments(nodes, closed) {
        out.extend((1..=parts).map(|i| cubic_at(&s, i as f64 / parts as f64)));
    }
    out
}

/// Split a cubic into two traversal-ordered segments at parameter t.
pub fn halves(s: &[Pt; 4], t: f64) -> ([Pt; 4], [Pt; 4]) {
    let a = mix(s[0], s[1], t);
    let b = mix(s[1], s[2], t);
    let c = mix(s[2], s[3], t);
    let d = mix(a, b, t);
    let e = mix(b, c, t);
    let p = mix(d, e, t);
    ([s[0], a, d, p], [p, e, c, s[3]])
}

/// Adaptive arc table. The polygon/chord gap bounds length error; checking the
/// control points against a linear parameterization also handles straight cubics
/// with nonuniform speed. Tables are reused during fitting and path sampling.
pub(super) struct ArcTable {
    entries: Vec<(f64, f64)>,
}
impl ArcTable {
    pub(super) fn new(s: &[Pt; 4]) -> Self {
        fn walk(s: &[Pt; 4], lo: f64, hi: f64, depth: u32, out: &mut Vec<(f64, f64)>) {
            let chord = length(sub(s[3], s[0]));
            let polygon: f64 = s.windows(2).map(|p| length(sub(p[1], p[0]))).sum();
            let deviation = length(sub(s[1], mix(s[0], s[3], 1.0 / 3.0)))
                .max(length(sub(s[2], mix(s[0], s[3], 2.0 / 3.0))));
            if depth >= 20
                || !polygon.is_finite()
                || (polygon - chord <= 0.0001 * (hi - lo) && deviation <= 0.001)
            {
                out.push((hi, out.last().unwrap().1 + (polygon + chord) * 0.5));
            } else {
                let (a, b) = halves(s, 0.5);
                let mid = (lo + hi) * 0.5;
                walk(&a, lo, mid, depth + 1, out);
                walk(&b, mid, hi, depth + 1, out);
            }
        }
        let mut entries = vec![(0.0, 0.0)];
        walk(s, 0.0, 1.0, 0, &mut entries);
        Self { entries }
    }
    pub(super) fn length(&self) -> f64 {
        self.entries.last().unwrap().1
    }
    /// Arc distance at a cubic parameter, on the same table used by sampling.
    pub(super) fn distance_at(&self, t: f64) -> f64 {
        let j = self
            .entries
            .partition_point(|p| p.0 < t)
            .clamp(1, self.entries.len() - 1);
        let (a, b) = (self.entries[j - 1], self.entries[j]);
        a.1 + (b.1 - a.1) * ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
    }
    pub(super) fn parameter(&self, distance: f64) -> f64 {
        let d = distance.clamp(0.0, self.length());
        let j = self
            .entries
            .partition_point(|p| p.1 < d)
            .clamp(1, self.entries.len() - 1);
        let (a, b) = (self.entries[j - 1], self.entries[j]);
        if b.1 <= a.1 {
            return a.0;
        }
        a.0 + (b.0 - a.0) * (d - a.1) / (b.1 - a.1)
    }
}

pub fn segment_length(s: &[Pt; 4]) -> f64 {
    ArcTable::new(s).length()
}

/// Convert the parameter returned by a curve hit into its stored arc fraction.
pub fn arc_fraction(s: &[Pt; 4], t: f64) -> Option<f64> {
    let length = segment_length(s);
    (length > 0.0).then(|| segment_length(&halves(s, t).0) / length)
}

/// Evaluate by arc length rather than by cubic parameter.
pub fn at_fraction(s: &[Pt; 4], f: f64) -> Pt {
    if f <= 0.0 {
        return s[0];
    }
    if f >= 1.0 {
        return s[3];
    }
    let table = ArcTable::new(s);
    cubic_at(s, table.parameter(f * table.length()))
}

/// SAI Normal: synchronous passes using the neighbours' facing handles.
pub fn normal_handles(points: &[Pt], pointed: &[bool], closed: bool) -> Vec<(Pt, Pt)> {
    let n = points.len();
    let mut handles: Vec<_> = points.iter().map(|&p| (p, p)).collect();
    if n < 2 {
        return handles;
    }
    for factor in [0.398, 0.552, 0.506] {
        let previous = handles.clone();
        for (i, h) in handles.iter_mut().enumerate() {
            if pointed.get(i).copied().unwrap_or(false) || (!closed && (i == 0 || i == n - 1)) {
                continue;
            }
            let p = points[i];
            let a = previous[(i + n - 1) % n].1;
            let b = previous[(i + 1) % n].0;
            let (v, w) = (sub(p, a), sub(b, p));
            let (da, db) = (length(v), length(w));
            if da < 1e-9 || db < 1e-9 {
                *h = (p, p);
                continue;
            }
            let (u, z) = ([v[0] / da, v[1] / da], [w[0] / db, w[1] / db]);
            let angle = (u[0] * z[1] - u[1] * z[0]).atan2(dot(u, z));
            let balance = angle.abs() / std::f64::consts::PI;
            let mean = (da + db) * 0.5;
            let left = da + (mean - da) * balance;
            let right = db + (mean - db) * balance;
            let (sin, cos) = (angle * left / (left + right)).sin_cos();
            let tangent = [u[0] * cos - u[1] * sin, u[0] * sin + u[1] * cos];
            let mut li = dot(v, tangent).abs() * factor;
            let mut lo = dot(w, tangent).abs() * factor;
            let small = li.min(lo);
            if li > 0.0 {
                li *= (5.0 * small / li).min(1.0).sqrt();
            }
            if lo > 0.0 {
                lo *= (5.0 * small / lo).min(1.0).sqrt();
            }
            *h = (
                [p[0] - tangent[0] * li, p[1] - tangent[1] * li],
                [p[0] + tangent[0] * lo, p[1] + tangent[1] * lo],
            );
        }
    }
    handles
}

/// SAI Ver.1: shorten the farther neighbour, then use a fifth of their difference.
pub fn ver1_handles(points: &[Pt], pointed: &[bool], closed: bool) -> Vec<(Pt, Pt)> {
    let n = points.len();
    points
        .iter()
        .enumerate()
        .map(|(i, &p)| {
            if n < 2
                || pointed.get(i).copied().unwrap_or(false)
                || (!closed && (i == 0 || i == n - 1))
            {
                return (p, p);
            }
            let a = sub(points[(i + n - 1) % n], p);
            let b = sub(points[(i + 1) % n], p);
            let (la, lb) = (length(a), length(b));
            if la < 1e-9 || lb < 1e-9 {
                return (p, p);
            }
            let short = la.min(lb) * 0.2;
            let v = [
                (b[0] / lb - a[0] / la) * short,
                (b[1] / lb - a[1] / la) * short,
            ];
            ([p[0] - v[0], p[1] - v[1]], [p[0] + v[0], p[1] + v[1]])
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knot {
    pub at: f64,
    pub value: f64,
}

fn slope(a: Knot, b: Knot, c: Knot) -> f64 {
    let secant = |a: Knot, b: Knot| {
        if b.at > a.at {
            (b.value - a.value) / (b.at - a.at)
        } else {
            0.0
        }
    };
    let (l, r) = (secant(a, b), secant(b, c));
    if l * r <= 0.0 {
        return 0.0;
    }
    let (small, big) = if l.abs() < r.abs() { (l, r) } else { (r, l) };
    small + ((small + big) * 0.5 - small) * (small / big).powi(2)
}

/// Cubic pressure through sorted knots, with mirrored endpoint slopes.
/// Uses the reference implementation's one-pass slope rule (the document's
/// later two pressure passes are not specified there in enough detail to port).
pub fn pressure_at(knots: &[Knot], at: f64) -> f64 {
    let n = knots.len();
    if n == 0 {
        return 1.0;
    }
    if n == 1 || at <= knots[0].at {
        return knots[0].value.max(0.0);
    }
    if at >= knots[n - 1].at {
        return knots[n - 1].value.max(0.0);
    }
    let i = knots.partition_point(|k| k.at < at).clamp(1, n - 1) - 1;
    let (a, b) = (knots[i], knots[i + 1]);
    let d = b.at - a.at;
    if d <= 0.0 {
        return b.value.max(0.0);
    }
    let before = if i > 0 {
        knots[i - 1]
    } else {
        Knot {
            at: 2.0 * a.at - b.at,
            value: 2.0 * a.value - b.value,
        }
    };
    let after = if i + 2 < n {
        knots[i + 2]
    } else {
        Knot {
            at: 2.0 * b.at - a.at,
            value: 2.0 * b.value - a.value,
        }
    };
    let p1 = (a.value + slope(before, a, b) * d / 3.0).max(0.0);
    let p2 = (b.value - slope(a, b, after) * d / 3.0).max(0.0);
    let t = (at - a.at) / d;
    let u = 1.0 - t;
    (u * u * u * a.value + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * b.value)
        .max(0.0)
}

pub(super) fn knots_with_lengths(
    nodes: &[Node],
    weights: &[f64],
    pressure_points: &[Vec<(f64, f64)>],
    lengths: &[f64],
) -> Vec<Knot> {
    let mut out = Vec::new();
    let mut at = 0.0;
    for (i, &len) in lengths.iter().enumerate() {
        out.push(Knot {
            at,
            value: weights.get(i).copied().unwrap_or(1.0),
        });
        if let Some(points) = pressure_points.get(i) {
            out.extend(points.iter().map(|&(f, value)| Knot {
                at: at + f.clamp(0.0, 1.0) * len,
                value,
            }));
        }
        at += len;
    }
    if !nodes.is_empty() {
        out.push(Knot {
            at,
            value: weights
                .get(lengths.len() % nodes.len())
                .copied()
                .unwrap_or(1.0),
        });
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    out
}

pub fn knots(
    nodes: &[Node],
    closed: bool,
    weights: &[f64],
    pressure_points: &[Vec<(f64, f64)>],
) -> Vec<Knot> {
    let lengths: Vec<_> = segments(nodes, closed).iter().map(segment_length).collect();
    knots_with_lengths(nodes, weights, pressure_points, &lengths)
}

/// Sample globally spaced arc positions, including both endpoints. Invalid steps
/// use 0.25 px; excessive counts increase the step to keep the endpoint and cap.
pub fn sample_path(
    nodes: &[Node],
    closed: bool,
    weights: &[f64],
    pressure_points: &[Vec<(f64, f64)>],
    step: f64,
) -> Vec<(Pt, f64)> {
    let Some(first) = nodes.first() else {
        return Vec::new();
    };
    let segs = segments(nodes, closed);
    let tables: Vec<_> = segs.iter().map(ArcTable::new).collect();
    let lengths: Vec<_> = tables.iter().map(ArcTable::length).collect();
    let total: f64 = lengths.iter().sum();
    let ks = knots_with_lengths(nodes, weights, pressure_points, &lengths);
    if total <= 0.0 || !total.is_finite() {
        return vec![(first.point, pressure_at(&ks, 0.0))];
    }
    let step = if step.is_finite() && step > 0.0 {
        step
    } else {
        0.25
    };
    let count = (total / step).ceil().clamp(1.0, 3_999_999.0) as usize;
    let step = step.max(total / 3_999_999.0);
    let mut out = Vec::with_capacity(count + 1);
    let (mut seg, mut start) = (0, 0.0);
    for i in 0..=count {
        let at = if i == count {
            total
        } else {
            (i as f64 * step).min(total)
        };
        while seg + 1 < segs.len() && at > start + lengths[seg] {
            start += lengths[seg];
            seg += 1;
        }
        let p = if i == count {
            segs.last().unwrap()[3]
        } else {
            cubic_at(&segs[seg], tables[seg].parameter(at - start))
        };
        out.push((p, pressure_at(&ks, at)));
    }
    out
}

/// Nearest cubic parameter, refined around each interval of an adaptive polyline.
pub fn nearest(nodes: &[Node], closed: bool, p: Pt) -> Option<(f64, usize, f64)> {
    let first = nodes.first()?;
    let mut best = (length(sub(first.point, p)), 0, 0.0);
    for (i, s) in segments(nodes, closed).iter().enumerate() {
        let table = ArcTable::new(s);
        for w in table.entries.windows(2) {
            let (mut lo, mut hi) = (w[0].0, w[1].0);
            // Each small interval is locally unimodal to the table's precision.
            for _ in 0..32 {
                let a = lo + (hi - lo) / 3.0;
                let b = hi - (hi - lo) / 3.0;
                if length(sub(cubic_at(s, a), p)) < length(sub(cubic_at(s, b), p)) {
                    hi = b;
                } else {
                    lo = a;
                }
            }
            for t in [w[0].0, (lo + hi) * 0.5, w[1].0] {
                let d = length(sub(cubic_at(s, t), p));
                if d < best.0 {
                    best = (d, i, t);
                }
            }
        }
    }
    Some(best)
}

pub fn nearest_node(nodes: &[Node], p: Pt, reach: f64) -> Option<usize> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (i, length(sub(n.point, p))))
        .filter(|&(_, d)| d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

pub fn bounds(nodes: &[Node]) -> Option<[f64; 4]> {
    let p = nodes.first()?.point;
    let mut b = [p[0], p[1], p[0], p[1]];
    for n in nodes {
        for p in [n.point, n.handle_in, n.handle_out] {
            b[0] = b[0].min(p[0]);
            b[1] = b[1].min(p[1]);
            b[2] = b[2].max(p[0]);
            b[3] = b[3].max(p[1]);
        }
    }
    Some(b)
}

/// Invalid segment indices leave the path unchanged; t is clamped to [0,1].
pub fn split(nodes: &[Node], closed: bool, seg: usize, t: f64) -> Vec<Node> {
    let mut out = nodes.to_vec();
    let segs = segments(nodes, closed);
    let Some(s) = segs.get(seg) else {
        return out;
    };
    let (a, b) = halves(s, t.clamp(0.0, 1.0));
    let next = (seg + 1) % nodes.len();
    out[seg].handle_out = a[1];
    out[next].handle_in = b[2];
    out.insert(
        seg + 1,
        Node {
            point: a[3],
            handle_in: a[2],
            handle_out: b[1],
        },
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(point: Pt) -> Node {
        Node {
            point,
            handle_in: point,
            handle_out: point,
        }
    }
    fn curved() -> Vec<Node> {
        vec![
            Node {
                point: [0.0, 0.0],
                handle_in: [0.0, 0.0],
                handle_out: [20.0, 90.0],
            },
            Node {
                point: [100.0, 0.0],
                handle_in: [80.0, -30.0],
                handle_out: [100.0, 0.0],
            },
        ]
    }

    #[test]
    fn segment_order_and_flatten() {
        let ns = [node([0.0, 0.0]), node([10.0, 0.0]), node([10.0, 10.0])];
        assert_eq!(segments(&ns, false).len(), 2);
        assert_eq!(
            segments(&ns, true)[2],
            [ns[2].point, ns[2].handle_out, ns[0].handle_in, ns[0].point]
        );
        assert_eq!(flatten(&ns, false, 4).len(), 9);
        let closed = flatten(&ns, true, 4);
        assert_eq!(closed.len(), 13);
        assert_eq!(closed.first(), closed.last());
        assert_eq!(cubic_at(&segments(&ns, false)[0], 0.5), [5.0, 0.0]);
    }

    #[test]
    fn numerical_length_matches_dense_integration() {
        let s = segments(&curved(), false)[0];
        let dense: f64 = (0..100_000)
            .map(|i| {
                length(sub(
                    cubic_at(&s, (i + 1) as f64 / 100_000.0),
                    cubic_at(&s, i as f64 / 100_000.0),
                ))
            })
            .sum();
        assert!((segment_length(&s) - dense).abs() < 0.01);
    }

    #[test]
    fn arc_fraction_is_not_parameter_fraction() {
        let s = [[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [100.0, 0.0]];
        assert_eq!(cubic_at(&s, 0.5), [12.5, 0.0]);
        assert!((at_fraction(&s, 0.5)[0] - 50.0).abs() < 0.01);
        assert_eq!(at_fraction(&s, 1.0), s[3]);
    }

    #[test]
    fn sampling_spacing_and_endpoints() {
        let ns = curved();
        let samples = sample_path(&ns, false, &[0.2, 0.8], &[], 0.5);
        assert_eq!(samples.first().unwrap(), &([0.0, 0.0], 0.2));
        assert_eq!(samples.last().unwrap(), &([100.0, 0.0], 0.8));
        for w in samples[..samples.len() - 1].windows(2) {
            assert!((length(sub(w[1].0, w[0].0)) - 0.5).abs() < 0.01);
        }
    }

    #[test]
    fn spacing_crosses_segment_boundaries() {
        let ns = [node([0.0, 0.0]), node([3.3, 0.0]), node([10.0, 0.0])];
        let samples = sample_path(&ns, false, &[], &[], 2.0);
        assert_eq!(samples.len(), 6);
        for (i, (p, w)) in samples.iter().enumerate() {
            assert!((p[0] - 2.0 * i as f64).abs() < 0.01);
            assert!((*w - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn sample_limit_preserves_last_point() {
        let ns = [node([0.0, 0.0]), node([10.0, 0.0])];
        let samples = sample_path(&ns, false, &[], &[], 1e-9);
        assert_eq!(samples.len(), 4_000_000);
        assert_eq!(samples.first().unwrap().0, ns[0].point);
        assert_eq!(samples.last().unwrap().0, ns[1].point);
    }

    #[test]
    fn pressure_monotonic_and_nonnegative() {
        let ks = [
            Knot {
                at: 0.0,
                value: 0.0,
            },
            Knot {
                at: 1.0,
                value: 0.1,
            },
            Knot {
                at: 10.0,
                value: 1.0,
            },
            Knot {
                at: 11.0,
                value: 1.1,
            },
        ];
        let mut previous = 0.0;
        for i in 0..=1100 {
            let p = pressure_at(&ks, i as f64 / 100.0);
            assert!(p >= previous && p >= 0.0);
            previous = p;
        }
        assert_eq!(pressure_at(&[], 0.0), 1.0);
        let negative = [
            Knot {
                at: 0.0,
                value: -1.0,
            },
            Knot {
                at: 10.0,
                value: 1.0,
            },
        ];
        for i in -10..=110 {
            assert!(pressure_at(&negative, i as f64 / 10.0) >= 0.0);
        }
        assert_eq!(pressure_at(&negative[..1], -1.0), 0.0);
    }

    #[test]
    fn pressure_peak_has_no_overshoot() {
        let ks = [
            Knot {
                at: 0.0,
                value: 0.2,
            },
            Knot {
                at: 10.0,
                value: 1.0,
            },
            Knot {
                at: 20.0,
                value: 0.2,
            },
        ];
        for i in 0..=200 {
            assert!((0.2 - 1e-12..=1.0).contains(&pressure_at(&ks, i as f64 / 10.0)));
        }
        assert_eq!(pressure_at(&ks, 10.0), 1.0);
    }

    #[test]
    fn knots_sorted_and_closed_weight_repeated() {
        let ns = [node([0.0, 0.0]), node([10.0, 0.0])];
        let ks = knots(&ns, true, &[0.2, 0.8], &[vec![(0.8, 0.4), (0.2, 0.6)]]);
        assert_eq!(ks.len(), 5);
        assert!(ks.windows(2).all(|w| w[0].at <= w[1].at));
        assert!((ks[1].at - 2.0).abs() < 1e-9);
        assert_eq!(
            ks.last().unwrap(),
            &Knot {
                at: 20.0,
                value: 0.2
            }
        );
    }

    #[test]
    fn split_preserves_open_and_closing_segments() {
        for closed in [false, true] {
            let ns = curved();
            for seg in 0..segments(&ns, closed).len() {
                let original = segments(&ns, closed)[seg];
                for t in [0.0, 0.3, 0.8, 1.0] {
                    let result = split(&ns, closed, seg, t);
                    let parts = segments(&result, closed);
                    assert_eq!(result.len(), ns.len() + 1);
                    for i in 0..=100 {
                        let u = i as f64 / 100.0;
                        let (part, v) = if u < t {
                            (seg, u / t)
                        } else if t < 1.0 {
                            (seg + 1, (u - t) / (1.0 - t))
                        } else {
                            (seg, u)
                        };
                        assert!(
                            length(sub(cubic_at(&original, u), cubic_at(&parts[part], v))) < 1e-9
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn nearest_straight_and_nodes() {
        let ns = [node([0.0, 0.0]), node([10.0, 0.0])];
        let (distance, seg, t) = nearest(&ns, false, [5.0, 3.0]).unwrap();
        assert!((distance - 3.0).abs() < 1e-9);
        assert_eq!(seg, 0);
        assert!((t - 0.5).abs() < 1e-6);
        assert_eq!(nearest_node(&ns, [9.0, 0.0], 2.0), Some(1));
        assert_eq!(nearest_node(&ns, [9.0, 0.0], 0.5), None);
        assert_eq!(nearest(&ns, false, [-1.0, 0.0]).unwrap().2, 0.0);
    }

    #[test]
    fn bounds_include_handles() {
        assert_eq!(bounds(&curved()), Some([0.0, -30.0, 100.0, 90.0]));
    }

    #[test]
    fn symmetric_handles_and_pointed_nodes() {
        let pts = [[-10.0, 0.0], [0.0, 10.0], [10.0, 0.0]];
        for rule in [normal_handles, ver1_handles] {
            let h = rule(&pts, &[], false);
            assert!((h[1].0[0] + h[1].1[0]).abs() < 1e-10);
            assert!((h[1].0[1] - h[1].1[1]).abs() < 1e-10);
            assert_eq!(h[0], (pts[0], pts[0]));
            assert_eq!(h[2], (pts[2], pts[2]));
            let pointed = rule(&pts, &[true; 3], true);
            for (p, h) in pts.iter().zip(pointed) {
                assert_eq!(h, (*p, *p));
            }
        }
    }

    #[test]
    fn ver1_pulls_farther_neighbour_in() {
        let h = ver1_handles(&[[-20.0, 0.0], [0.0, 0.0], [10.0, 0.0]], &[], false);
        assert_eq!(h[1], ([-4.0, 0.0], [4.0, 0.0]));
    }

    #[test]
    fn empty_single_and_equal_points() {
        assert!(segments(&[], true).is_empty());
        assert!(flatten(&[], false, 0).is_empty());
        assert!(sample_path(&[], true, &[], &[], 0.0).is_empty());
        assert!(knots(&[], true, &[], &[]).is_empty());
        assert_eq!(nearest(&[], true, [0.0, 0.0]), None);
        assert_eq!(bounds(&[]), None);
        assert!(split(&[], true, 0, 0.5).is_empty());
        for count in [1, 4] {
            let ns = vec![node([1.0, 2.0]); count];
            assert_eq!(
                sample_path(&ns, true, &[], &[], f64::NAN),
                vec![([1.0, 2.0], 1.0)]
            );
            assert_eq!(nearest(&ns, true, [1.0, 2.0]), Some((0.0, 0, 0.0)));
            for rule in [normal_handles, ver1_handles] {
                assert_eq!(
                    rule(&vec![[1.0, 2.0]; count], &[], true),
                    vec![([1.0, 2.0], [1.0, 2.0]); count]
                );
            }
        }
        assert!(segments(&[node([1.0, 2.0])], true).is_empty());
        assert_eq!(flatten(&[node([1.0, 2.0])], true, 4), vec![[1.0, 2.0]]);
        assert_eq!(at_fraction(&[[1.0, 2.0]; 4], 0.5), [1.0, 2.0]);
    }
}
