//! Stroke fitting in canvas pixels, following the SAI linework rules.

use super::curve::{self, ArcTable, Node, Pt, dot, length, sub};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeSample {
    pub at: Pt,
    pub pressure: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PathNode {
    pub node: Node,
    pub pointed: bool,
    pub weight: f64,
    /// Pressure points on the outgoing segment: (arc fraction, pressure).
    pub pressure: Vec<(f64, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Normal,
    Bezier,
    Ver1,
}

fn arc(points: &[StrokeSample]) -> Vec<f64> {
    let mut out = vec![0.0];
    for w in points.windows(2) {
        out.push(out.last().unwrap() + length(sub(w[1].at, w[0].at)));
    }
    out
}

fn trim(points: &[StrokeSample], tolerance: f64) -> usize {
    let distances = arc(points);
    let Some(end) = distances.iter().position(|&d| d >= 6.0 * tolerance) else {
        return 0;
    };
    let main = sub(points[end].at, points[0].at);
    if length(main) < 1e-9 {
        return 0;
    }
    (0..end)
        .filter(|&i| dot(sub(points[i + 1].at, points[i].at), main) <= 0.0)
        .map(|i| i + 1)
        .next_back()
        .unwrap_or(0)
}

/// Apply the 2024 freehand pen's Anti-Hook before recording a PenStroke.
/// The range is already in canvas pixels. Historical commands can still
/// request the tolerance-based trim in `vectorize_with`.
pub fn trim_pen_hooks(points: &mut Vec<crate::StrokePoint>, range: f64) {
    if range <= 0.0 || !range.is_finite() || points.len() < 3 {
        return;
    }
    points.dedup_by(|next, prev| {
        if next.x == prev.x && next.y == prev.y {
            prev.pressure = prev.pressure.min(next.pressure);
            true
        } else {
            false
        }
    });
    for _ in 0..2 {
        // Accumulate from the second sample. Use the direction of the segment
        // that crosses the range as the reference.
        let delta = |pair: &[crate::StrokePoint]| {
            [
                f64::from(pair[1].x) - f64::from(pair[0].x),
                f64::from(pair[1].y) - f64::from(pair[0].y),
            ]
        };
        let mut distance = 0.0;
        if let Some((i, pair)) = points.windows(2).enumerate().skip(1).find(|(_, pair)| {
            distance += length(delta(pair));
            distance >= range
        }) {
            let direction = delta(pair);
            if let Some(hook) = points[..=i]
                .windows(2)
                .rposition(|edge| dot(delta(edge), direction) <= 0.0)
            {
                points.drain(..=hook);
            }
        }
        points.reverse();
    }
}

/// Fit by comparing matching arc fractions, adding the worst sample each time.
/// The 100-node ceiling takes precedence over the requested error tolerance.
/// Unlike the document's early stop at sharp neighbours, fitting continues there
/// to preserve corners and meet tolerance whenever the node budget permits.
pub fn vectorize(
    raw: &[StrokeSample],
    tolerance: f64,
    fit: Fit,
    pressure_points: bool,
) -> Option<(Vec<PathNode>, bool)> {
    vectorize_with(raw, tolerance, fit, pressure_points, true)
}

/// [`vectorize`] with SAI's 消除线尾 (trim the hooks at the ends) as an option.
pub fn vectorize_with(
    raw: &[StrokeSample],
    tolerance: f64,
    fit: Fit,
    pressure_points: bool,
    trim_hooks: bool,
) -> Option<(Vec<PathNode>, bool)> {
    let tol = if tolerance.is_finite() {
        tolerance.max(0.1)
    } else {
        1.0
    };
    let mut points: Vec<StrokeSample> = Vec::new();
    for &p in raw {
        if !p.at.iter().all(|v| v.is_finite()) || !p.pressure.is_finite() {
            return None;
        }
        match points.last_mut() {
            Some(q) if length(sub(q.at, p.at)) < 1e-6 => q.pressure = q.pressure.min(p.pressure),
            _ => points.push(p),
        }
    }
    if points.len() < 2 || *arc(&points).last().unwrap() < tol.max(1.0) {
        return None;
    }
    if trim_hooks {
        let head = trim(&points, tol).min(points.len() - 2);
        points.drain(..head);
        points.reverse();
        let tail = trim(&points, tol).min(points.len() - 2);
        points.drain(..tail);
        points.reverse();
    }
    let last = points.len() - 1;
    let closed = points.len() > 3 && length(sub(points[0].at, points[last].at)) < 0.1;
    if closed {
        // Keep a virtual copy of the first node for measuring the closing span.
        points[last].at = points[0].at;
        points[0].pressure = points[0].pressure.min(points[last].pressure);
        points[last].pressure = points[0].pressure;
    }
    let distances = arc(&points);
    let mut sharp = vec![false; points.len()];
    for i in usize::from(!closed)..last {
        let previous = if i == 0 { last - 1 } else { i - 1 };
        let a = sub(points[i].at, points[previous].at);
        let b = sub(points[i + 1].at, points[i].at);
        let product = length(a) * length(b);
        sharp[i] = product > 1e-18 && dot(a, b) / product < 0.95;
    }
    let mut indices = if closed {
        let far = (1..last).max_by(|&a, &b| {
            length(sub(points[a].at, points[0].at))
                .total_cmp(&length(sub(points[b].at, points[0].at)))
        })?;
        if !sharp.iter().any(|&v| v) {
            sharp[far] = true;
        }
        vec![0, far]
    } else {
        vec![0, last]
    };
    if fit == Fit::Bezier {
        indices.extend((1..last).filter(|&i| sharp[i]).take(100 - indices.len()));
        indices.sort_unstable();
        indices.dedup();
    }
    let build = |indices: &[usize]| {
        if fit == Fit::Bezier {
            return bezier_nodes(&points, &sharp, indices, closed);
        }
        let pts: Vec<_> = indices.iter().map(|&i| points[i].at).collect();
        let pointed: Vec<_> = indices.iter().map(|&i| sharp[i]).collect();
        let handles = match fit {
            Fit::Normal | Fit::Bezier => curve::normal_handles(&pts, &pointed, closed),
            Fit::Ver1 => curve::ver1_handles(&pts, &pointed, closed),
        };
        pts.into_iter()
            .zip(handles)
            .map(|(point, (handle_in, handle_out))| Node {
                point,
                handle_in,
                handle_out,
            })
            .collect::<Vec<_>>()
    };
    loop {
        let nodes = build(&indices);
        let mut worst = (0.0, None);
        for (k, seg) in curve::segments(&nodes, closed).iter().enumerate() {
            let (a, b) = (indices[k], indices.get(k + 1).copied().unwrap_or(last));
            let span = distances[b] - distances[a];
            let table = ArcTable::new(seg);
            for i in a + 1..b {
                let f = (distances[i] - distances[a]) / span;
                let p = curve::cubic_at(seg, table.parameter(f * table.length()));
                let error = length(sub(p, points[i].at));
                if error > worst.0 {
                    worst = (error, Some(i));
                }
            }
        }
        if worst.0 < tol || indices.len() >= 100 {
            break;
        }
        let Some(i) = worst.1 else {
            break;
        };
        indices.insert(indices.partition_point(|&j| j < i), i);
    }
    let nodes = build(&indices);
    let mut out: Vec<_> = indices
        .iter()
        .zip(&nodes)
        .map(|(&i, &node)| PathNode {
            node,
            pointed: sharp[i],
            weight: points[i].pressure,
            pressure: Vec::new(),
        })
        .collect();
    let weights: Vec<_> = out.iter().map(|n| n.weight).collect();
    let lengths: Vec<_> = curve::segments(&nodes, closed)
        .iter()
        .map(curve::segment_length)
        .collect();
    let rounds = if pressure_points {
        3
    } else {
        usize::from(nodes.len() == 2)
    };
    let mut start = 0.0;
    for (k, &len) in lengths.iter().enumerate() {
        let (a, b) = (indices[k], indices.get(k + 1).copied().unwrap_or(last));
        let span = distances[b] - distances[a];
        for _ in 0..rounds {
            let pps: Vec<_> = out.iter().map(|n| n.pressure.clone()).collect();
            let knots = curve::knots(&nodes, closed, &weights, &pps);
            let mut worst = (0.0, 0.0, 0.0);
            for i in a + 1..b {
                let f = (distances[i] - distances[a]) / span;
                if out[k].pressure.iter().any(|p| (p.0 - f).abs() < 1e-12) {
                    continue;
                }
                let error =
                    (curve::pressure_at(&knots, start + f * len) - points[i].pressure).abs();
                if error > worst.0 {
                    worst = (error, f, points[i].pressure);
                }
            }
            if worst.0 < 0.05 {
                break;
            }
            let at = out[k].pressure.partition_point(|p| p.0 < worst.1);
            out[k].pressure.insert(at, (worst.1, worst.2));
        }
        start += len;
    }
    Some((out, closed))
}

// sumi's own Schneider-style least-squares fit: endpoint tangent directions,
// two fitted handle lengths, and arc-length reparameterization. The outer loop
// splits at the worst sample using the same error metric as Normal.
fn bezier_nodes(
    points: &[StrokeSample],
    sharp: &[bool],
    indices: &[usize],
    closed: bool,
) -> Vec<Node> {
    let last = points.len() - 1;
    let unit = |v: Pt| {
        let d = length(v);
        if d > 1e-12 {
            [v[0] / d, v[1] / d]
        } else {
            [0.0; 2]
        }
    };
    let mut nodes: Vec<_> = indices
        .iter()
        .map(|&i| Node {
            point: points[i].at,
            handle_in: points[i].at,
            handle_out: points[i].at,
        })
        .collect();
    for k in 0..indices.len() - usize::from(!closed) {
        let next = (k + 1) % indices.len();
        let (a, b) = (indices[k], indices.get(k + 1).copied().unwrap_or(last));
        let (p, q) = (points[a].at, points[b].at);
        let prev = if a == 0 && closed {
            last - 1
        } else {
            a.saturating_sub(1)
        };
        let after = if b == last && closed {
            1
        } else {
            (b + 1).min(last)
        };
        let left = unit(sub(
            points[a + 1].at,
            if sharp[a] { p } else { points[prev].at },
        ));
        let right = unit(sub(
            points[b - 1].at,
            if sharp[b % last] { q } else { points[after].at },
        ));
        let distances = arc(&points[a..=b]);
        let span = *distances.last().unwrap();
        let mut params: Vec<_> = distances.iter().map(|d| d / span).collect();
        let mut best = ([p, p, q, q], f64::INFINITY);
        for _ in 0..8 {
            let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for (i, &t) in params.iter().enumerate() {
                let u = 1.0 - t;
                let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                let v = [left[0] * b1, left[1] * b1];
                let w = [right[0] * b2, right[1] * b2];
                let r = std::array::from_fn(|j| {
                    points[a + i].at[j] - (b0 + b1) * p[j] - (b2 + b3) * q[j]
                });
                c00 += dot(v, v);
                c01 += dot(v, w);
                c11 += dot(w, w);
                x0 += dot(v, r);
                x1 += dot(w, r);
            }
            let det = c00 * c11 - c01 * c01;
            let fallback = length(sub(q, p)) / 3.0;
            let (mut l, mut r) = if det.abs() > 1e-12 {
                ((x0 * c11 - x1 * c01) / det, (x1 * c00 - x0 * c01) / det)
            } else {
                (fallback, fallback)
            };
            if l < 1e-6 || r < 1e-6 || l > span * 2.0 || r > span * 2.0 {
                l = fallback;
                r = fallback;
            }
            let seg = [
                p,
                [p[0] + l * left[0], p[1] + l * left[1]],
                [q[0] + r * right[0], q[1] + r * right[1]],
                q,
            ];
            let table = ArcTable::new(&seg);
            let mut error: f64 = 0.0;
            for (i, t) in params.iter_mut().enumerate() {
                *t = table.parameter(distances[i] / span * table.length());
                error = error.max(length(sub(curve::cubic_at(&seg, *t), points[a + i].at)));
            }
            if error < best.1 {
                best = (seg, error);
            }
        }
        nodes[k].handle_out = best.0[1];
        nodes[next].handle_in = best.0[2];
    }
    nodes
}

/// Nodes for the curve/polyline tools, with unit weight and no pressure points.
pub fn through_points(points: &[Pt], smooth: bool, closed: bool) -> Vec<PathNode> {
    curve::normal_handles(points, &vec![!smooth; points.len()], closed)
        .into_iter()
        .zip(points)
        .map(|((handle_in, handle_out), &point)| PathNode {
            node: Node {
                point,
                handle_in,
                handle_out,
            },
            pointed: !smooth,
            weight: 1.0,
            pressure: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: &[Pt]) -> Vec<StrokeSample> {
        points
            .iter()
            .map(|&at| StrokeSample { at, pressure: 1.0 })
            .collect()
    }

    #[test]
    fn bezier_s_curve_meets_normal_tolerance_with_no_more_nodes() {
        let raw: Vec<_> = (0..=200)
            .map(|i| {
                let t = i as f64 / 200.0;
                StrokeSample {
                    at: [200.0 * t, 60.0 * (t * std::f64::consts::TAU).sin()],
                    pressure: 1.0,
                }
            })
            .collect();
        for tolerance in [0.5, 1.0, 2.0] {
            let normal = vectorize_with(&raw, tolerance, Fit::Normal, true, false)
                .unwrap()
                .0;
            let path = vectorize_with(&raw, tolerance, Fit::Bezier, true, false)
                .unwrap()
                .0;
            assert!(
                path.len() <= normal.len(),
                "{} vs {} at {tolerance}",
                path.len(),
                normal.len()
            );
            let nodes: Vec<_> = path.iter().map(|p| p.node).collect();
            let distances = arc(&raw);
            let indices: Vec<_> = nodes
                .iter()
                .map(|n| raw.iter().position(|p| p.at == n.point).unwrap())
                .collect();
            for (k, seg) in curve::segments(&nodes, false).iter().enumerate() {
                let (a, b) = (indices[k], indices[k + 1]);
                let table = ArcTable::new(seg);
                for i in a..=b {
                    let f = (distances[i] - distances[a]) / (distances[b] - distances[a]);
                    assert!(
                        length(sub(
                            curve::cubic_at(seg, table.parameter(f * table.length())),
                            raw[i].at
                        )) <= tolerance
                    );
                }
            }
        }
    }

    #[test]
    fn straight_stroke_has_two_nodes() {
        let raw: Vec<_> = (0..=100)
            .map(|i| StrokeSample {
                at: [i as f64, 10.0],
                pressure: 1.0,
            })
            .collect();
        for fit in [Fit::Normal, Fit::Bezier, Fit::Ver1] {
            let (nodes, closed) = vectorize(&raw, 1.0, fit, true).unwrap();
            assert!(!closed);
            assert_eq!(nodes.len(), 2);
            assert_eq!(nodes[1].node.point, [100.0, 10.0]);
        }
    }

    #[test]
    fn arc_follows_reference_stroke() {
        let raw: Vec<_> = (0..=180)
            .map(|i| {
                let a = (i as f64).to_radians();
                StrokeSample {
                    at: [100.0 + 80.0 * a.cos(), 100.0 + 80.0 * a.sin()],
                    pressure: 0.5 + i as f64 / 360.0,
                }
            })
            .collect();
        let (path, closed) = vectorize(&raw, 1.0, Fit::Normal, true).unwrap();
        assert!(!closed);
        assert!((3..12).contains(&path.len()));
        let nodes: Vec<_> = path.iter().map(|n| n.node).collect();
        for p in curve::flatten(&nodes, false, 100) {
            assert!((length(sub(p, [100.0, 100.0])) - 80.0).abs() < 1.1);
        }
        assert_eq!(path[0].weight, 0.5);
        assert_eq!(path.last().unwrap().weight, 1.0);
    }

    #[test]
    fn circle_is_closed_and_within_tolerance() {
        let raw: Vec<_> = (0..=360)
            .map(|i| {
                let a = (i as f64).to_radians();
                StrokeSample {
                    at: [80.0 * a.cos(), 80.0 * a.sin()],
                    pressure: 1.0,
                }
            })
            .collect();
        for fit in [Fit::Normal, Fit::Bezier, Fit::Ver1] {
            let (path, closed) = vectorize(&raw, 1.0, fit, true).unwrap();
            assert!(closed);
            assert_ne!(path[0].node.point, path.last().unwrap().node.point);
            let nodes: Vec<_> = path.iter().map(|n| n.node).collect();
            for p in curve::flatten(&nodes, true, 100) {
                assert!((length(p) - 80.0).abs() < 1.0, "{p:?}");
            }
            for p in &raw {
                assert!(curve::nearest(&nodes, true, p.at).unwrap().0 < 1.0);
            }
        }
    }

    #[test]
    fn zigzag_preserves_corners() {
        let points = [
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 30.0],
            [60.0, 30.0],
            [60.0, 60.0],
        ];
        let mut raw = Vec::new();
        for pair in points.windows(2) {
            for i in 0..30 {
                let f = i as f64 / 30.0;
                raw.push(StrokeSample {
                    at: [
                        pair[0][0] + (pair[1][0] - pair[0][0]) * f,
                        pair[0][1] + (pair[1][1] - pair[0][1]) * f,
                    ],
                    pressure: 1.0,
                });
            }
        }
        raw.extend(stroke(&points[4..]));
        for fit in [Fit::Normal, Fit::Bezier] {
            let (path, _) = vectorize(&raw, 0.5, fit, true).unwrap();
            for p in &points[1..4] {
                assert!(path.iter().any(|n| n.pointed && n.node.point == *p));
            }
        }
    }

    #[test]
    fn nonlinear_pressure_ramp_adds_points() {
        let raw: Vec<_> = (0..=100)
            .map(|i| StrokeSample {
                at: [i as f64, 0.0],
                pressure: (i as f64 / 100.0).powi(3),
            })
            .collect();
        let (path, _) = vectorize(&raw, 1.0, Fit::Normal, true).unwrap();
        assert_eq!(path.len(), 2);
        assert!(!path[0].pressure.is_empty() && path[0].pressure.len() <= 3);
        let (path, _) = vectorize(&raw, 1.0, Fit::Normal, false).unwrap();
        assert_eq!(path[0].pressure.len(), 1);
    }

    #[test]
    fn pressure_disabled_for_multinode_paths() {
        let raw: Vec<_> = (0..=100)
            .map(|i| StrokeSample {
                at: [i as f64, 20.0 * (i as f64 / 20.0).sin()],
                pressure: if i % 2 == 0 { 0.1 } else { 1.0 },
            })
            .collect();
        let (path, _) = vectorize(&raw, 0.5, Fit::Normal, false).unwrap();
        assert!(path.len() > 2);
        assert!(path.iter().all(|n| n.pressure.is_empty()));
    }

    #[test]
    fn repeated_points_use_minimum_pressure() {
        let raw = [
            StrokeSample {
                at: [0.0, 0.0],
                pressure: 0.8,
            },
            StrokeSample {
                at: [0.0, 0.0],
                pressure: 0.2,
            },
            StrokeSample {
                at: [20.0, 0.0],
                pressure: 1.0,
            },
        ];
        assert_eq!(
            vectorize(&raw, 1.0, Fit::Normal, true).unwrap().0[0].weight,
            0.2
        );
    }

    #[test]
    fn hooks_are_trimmed() {
        let raw = stroke(&[
            [1.0, 0.0],
            [0.0, 0.0],
            [10.0, 0.0],
            [20.0, 0.0],
            [19.0, 0.0],
        ]);
        let (p, _) = vectorize(&raw, 1.0, Fit::Normal, true).unwrap();
        assert_eq!(p[0].node.point, [0.0, 0.0]);
        assert_eq!(p.last().unwrap().node.point, [20.0, 0.0]);
    }

    #[test]
    fn degenerate_strokes() {
        for points in [
            vec![],
            vec![[1.0, 1.0]],
            vec![[1.0, 1.0]; 20],
            vec![[0.0, 0.0], [0.01, 0.0]],
        ] {
            for fit in [Fit::Normal, Fit::Bezier, Fit::Ver1] {
                assert!(vectorize(&stroke(&points), 1.0, fit, true).is_none());
            }
        }
    }

    #[test]
    fn fitting_respects_node_limit() {
        let raw: Vec<_> = (0..220)
            .map(|i| StrokeSample {
                at: [i as f64 * 10.0, (i % 2) as f64 * 20.0],
                pressure: 1.0,
            })
            .collect();
        let (nodes, _) = vectorize(&raw, 0.1, Fit::Normal, false).unwrap();
        assert_eq!(nodes.len(), 100);
    }

    #[test]
    fn anti_hook_uses_crossing_segment_and_includes_right_angles() {
        let raw: Vec<_> = [
            (0., 2.),
            (0., 0.),
            (3., 0.),
            (9., 0.),
            (14., 0.),
            (20., 0.),
            (18., 0.),
        ]
        .into_iter()
        .map(|(x, y)| crate::StrokePoint {
            x,
            y,
            pressure: 0.8,
            tip_angle: None,
        })
        .collect();
        let mut points = raw.clone();
        trim_pen_hooks(&mut points, 6.0);
        assert_eq!(points, raw[1..6]);
        let mut points = raw.clone();
        trim_pen_hooks(&mut points, 0.0);
        assert_eq!(points, raw);
        // No crossing segment after the second point, despite the long first edge.
        let mut short = raw[..3].to_vec();
        trim_pen_hooks(&mut short, 4.0);
        assert_eq!(short, raw[..3]);
    }

    #[test]
    fn anti_hook_range_can_cross_a_different_segment() {
        let raw: Vec<_> = [2., 1., 0., 4., 14., 24.]
            .into_iter()
            .map(|x| crate::StrokePoint {
                x,
                y: 0.0,
                pressure: 1.0,
                tip_angle: None,
            })
            .collect();
        let mut points = raw.clone();
        trim_pen_hooks(&mut points, 1.0);
        assert_eq!(points, raw);
        trim_pen_hooks(&mut points, 2.0);
        assert_eq!(points, raw[2..]);
    }

    #[test]
    fn curve_and_polyline_tools() {
        let points = [[20.0, 20.0], [80.0, 20.0], [80.0, 80.0]];
        let line = through_points(&points, false, false);
        assert!(line.iter().all(|n| n.pointed
            && n.node.point == n.node.handle_in
            && n.node.point == n.node.handle_out
            && n.weight == 1.0
            && n.pressure.is_empty()));
        let curve = through_points(&points, true, false);
        assert_ne!(curve[1].node.handle_out, curve[1].node.point);
        assert!(through_points(&[], true, true).is_empty());
    }
}
