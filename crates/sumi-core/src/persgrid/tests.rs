use super::*;

fn close(a: Point, b: Point) {
    for (a, b) in a.into_iter().zip(b) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }
}

fn fixture() -> Vec<u8> {
    // Hand-built layout, independent of the serializer: every numeric field differs.
    let mut b = b"grid".to_vec();
    for n in [3i32, -2, 5, 7, 9] {
        b.extend(n.to_le_bytes());
    }
    for n in [
        201.5f64, 0.125, 12.25, -15.5, 10.0, 11.0, 100.0, 900.0, 1.0, 2.0, 51.0, 3.0, 41.0, 42.0,
        4.0, 32.0,
    ] {
        b.extend(n.to_le_bytes());
    }
    b.extend([1, 1, 0, 0]);
    b.extend(b"angl");
    b.extend(8u32.to_le_bytes());
    b.extend(0.375f64.to_le_bytes());
    b.extend(b"vpen");
    b.extend(4u32.to_le_bytes());
    b.extend([5, 130, 0, 0]);
    b.extend(b"snap");
    b.extend(4u32.to_le_bytes());
    b.extend([2, 1, 0, 0]);
    b.extend([0; 4]);
    b
}

#[test]
fn canonical_block_is_byte_exact() {
    let b = fixture();
    assert_eq!(b.len(), 200);
    let g = PerspectiveGrid::parse(&b).unwrap();
    assert_eq!(g.points, 3);
    assert_eq!(g.surface, -2);
    assert_eq!(g.divisions, [5, 7, 9]);
    assert_eq!(g.depth_distance, 201.5);
    assert_eq!(g.depth_ratio, 0.125);
    assert_eq!(g.offset, [12.25, -15.5]);
    assert_eq!(g.anchor, [10.0, 11.0]);
    assert_eq!(g.red, [100.0, 900.0]);
    assert_eq!(
        g.corners,
        [[1.0, 2.0], [51.0, 3.0], [41.0, 42.0], [4.0, 32.0]]
    );
    assert!(g.red_finite && g.fixed);
    assert_eq!(g.angle, 0.375);
    assert_eq!(g.detect, [5, 130]);
    assert_eq!(g.snap, [2, 1]);
    assert!(g.extra.is_empty());
    assert_eq!(g.to_bytes(), b);
}

#[test]
fn missing_subblocks_use_defaults_and_read_clamps_signed_fields() {
    let mut b = fixture()[..0x9c].to_vec();
    b.extend([0; 4]);
    b[8..12].copy_from_slice(&12i32.to_le_bytes());
    b[12..16].copy_from_slice(&(-3i32).to_le_bytes());
    b[16..20].copy_from_slice(&101i32.to_le_bytes());
    b[0x98] = 2;
    b[0x99] = 255;
    let g = PerspectiveGrid::parse(&b).unwrap();
    assert_eq!((g.angle, g.detect, g.snap), (0.0, [7, 0], [0, 0]));
    assert_eq!(g.divisions, [1, 100, 9]);
    assert_eq!(g.surface, 6);
    assert!(g.red_finite && g.fixed);
}

#[test]
fn wrong_length_known_subblock_is_preserved() {
    let mut b = fixture()[..0x9c].to_vec();
    let mut extra = b"angl".to_vec();
    extra.extend(4u32.to_le_bytes());
    extra.extend([1, 2, 3, 4]);
    b.extend(&extra);
    b.extend([0; 4]);
    let g = PerspectiveGrid::parse(&b).unwrap();
    assert_eq!(g.angle, 0.0);
    assert_eq!(g.extra, extra);
    assert_eq!(&g.to_bytes()[196..208], extra);
}

#[test]
fn unknown_subblocks_keep_their_order_after_known_ones() {
    let mut b = fixture();
    b.truncate(196);
    let mut extra = Vec::new();
    for (tag, bytes) in [(b"foo1", vec![7, 8, 9]), (b"foo2", vec![3, 2])] {
        extra.extend(tag);
        extra.extend((bytes.len() as u32).to_le_bytes());
        extra.extend(bytes);
    }
    b.splice(156..156, extra.clone());
    b.extend([0; 4]);
    let g = PerspectiveGrid::parse(&b).unwrap();
    assert_eq!(g.extra, extra);
    assert_eq!(&g.to_bytes()[196..196 + extra.len()], extra);
    assert_eq!(PerspectiveGrid::parse(&g.to_bytes()), Some(g));
}

#[test]
fn truncated_or_invalid_numeric_blocks_are_rejected() {
    let b = fixture();
    for end in 0..b.len() {
        assert!(PerspectiveGrid::parse(&b[..end]).is_none(), "{end}");
    }
    for offset in (0x18..0x98).step_by(8).chain([164]) {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut bad = b.clone();
            bad[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
            assert!(PerspectiveGrid::parse(&bad).is_none());
        }
    }
    let mut bad = b;
    bad[4..8].copy_from_slice(&1u32.to_le_bytes());
    assert!(PerspectiveGrid::parse(&bad).is_none());
}

fn grid() -> PerspectiveGrid {
    let mut g = PerspectiveGrid::new(3, 200, 200);
    // Image of a square under H=[[4,0,0],[0,3,0],[0.5,0.25,1]].
    g.corners = [
        [0.0, 0.0],
        [8.0 / 3.0, 0.0],
        [16.0 / 7.0, 12.0 / 7.0],
        [0.0, 2.4],
    ];
    g.red = [3.0, -8.0];
    g
}

fn on_line(a: Point, b: Point, p: Homogeneous) {
    let l = line(a, b).unwrap();
    assert!(dot(l, p).abs() < 1e-6, "{a:?} {b:?} {p:?}");
}

#[test]
fn vanishing_points_center_and_coordinate_transforms() {
    let mut g = grid();
    close(
        affine(g.vanishing(Axis::Green).unwrap()).unwrap(),
        [8.0, 0.0],
    );
    close(
        affine(g.vanishing(Axis::Blue).unwrap()).unwrap(),
        [0.0, 12.0],
    );
    close(g.center().unwrap(), [16.0 / 11.0, 12.0 / 11.0]);
    g.angle = 0.7;
    g.offset = [17.0, -19.0];
    close(g.to_local(g.to_canvas([2.5, -1.25])), [2.5, -1.25]);
    g.angle = std::f64::consts::FRAC_PI_2;
    close(g.to_canvas([2.0, 3.0]), [14.0, -17.0]);
}

fn edge(a: Point, b: Point, v: Homogeneous, t: f64) -> Point {
    let (da, db) = if v[2] == 0.0 {
        (1.0, 1.0)
    } else {
        let v = affine(v).unwrap();
        (
            sub(v, a)[0].hypot(sub(v, a)[1]),
            sub(v, b)[0].hypot(sub(v, b)[1]),
        )
    };
    add(a, scale(sub(b, a), t * da / (db - t * (db - da))))
}

#[test]
fn homography_and_vanishing_distance_subdivision_agree() {
    let g = grid();
    let [a, b, c, d] = g.corners;
    let vg = g.vanishing(Axis::Green).unwrap();
    let vb = g.vanishing(Axis::Blue).unwrap();
    for t in [0.0, 0.1, 0.25, 0.5, 0.8, 1.0] {
        close(g.map([t, 0.0]).unwrap(), edge(a, b, vg, t));
        close(g.map([t, 1.0]).unwrap(), edge(d, c, vg, t));
        close(g.map([0.0, t]).unwrap(), edge(a, d, vb, t));
        close(g.map([1.0, t]).unwrap(), edge(b, c, vb, t));
        let p = [t, 0.7];
        close(g.map(g.inverse(p).unwrap()).unwrap(), p);
        close(g.inverse(g.map(p).unwrap()).unwrap(), p);
    }
}

#[test]
fn subdivision_endpoints_and_vanishing_directions() {
    let mut g = grid();
    g.points = 2;
    let lines = g.lines();
    assert_eq!(lines.len(), 10);
    let [a, b, c, d] = g.corners;
    for l in lines.iter().filter(|l| !l.border) {
        let (e0, e1, f0, f1, axis) = if l.axis == Axis::Green {
            (a, b, d, c, Axis::Blue)
        } else {
            (a, d, b, c, Axis::Green)
        };
        on_line(e0, e1, point(l.a));
        on_line(f0, f1, point(l.b));
        on_line(l.a, l.b, g.vanishing(axis).unwrap());
    }
}

#[test]
fn parallel_edges_use_unit_directions() {
    let mut g = grid();
    g.corners = [[0.0, 0.0], [8.0, 0.0], [8.0, 4.0], [0.0, 4.0]];
    let vg = g.vanishing(Axis::Green).unwrap();
    let vb = g.vanishing(Axis::Blue).unwrap();
    assert_eq!(vg[2], 0.0);
    assert_eq!(vb[2], 0.0);
    close([vg[0].abs(), vg[1].abs()], [1.0, 0.0]);
    close([vb[0].abs(), vb[1].abs()], [0.0, 1.0]);
    close(g.map([0.25, 0.75]).unwrap(), [2.0, 3.0]);
    close(g.inverse([2.0, 3.0]).unwrap(), [0.25, 0.75]);
    g.red_finite = false;
    g.red = [0.0, 2.0];
    g.depth_distance = 7.0;
    let q = g.opposite().unwrap();
    for (p, q) in g.corners.into_iter().zip(q) {
        close(q, add(p, [0.0, 7.0]));
    }
    assert_eq!(g.lines().len(), 18);
}

#[test]
fn opposite_face_preserves_all_three_vanishing_points() {
    let g = grid();
    let q = g.opposite().unwrap();
    for i in 0..4 {
        on_line(g.corners[i], q[i], g.vanishing(Axis::Red).unwrap());
        on_line(
            q[i],
            q[(i + 1) % 4],
            g.vanishing(if i % 2 == 0 { Axis::Green } else { Axis::Blue })
                .unwrap(),
        );
    }
    let center = affine(intersection(q[0], q[2], q[1], q[3]).unwrap()).unwrap();
    let c = g.center().unwrap();
    close(center, add(c, scale(sub(g.red, c), g.depth_ratio)));
    let mut two = g;
    two.points = 2;
    assert!(two.opposite().is_none());
}

#[test]
fn edits_and_integer_shifts_validate_and_reverse() {
    let g = grid();
    for axis in [Axis::Green, Axis::Blue] {
        let moved = g.shifted(axis, 1).unwrap().shifted(axis, -1).unwrap();
        for (a, b) in g.corners.into_iter().zip(moved.corners) {
            close(a, b);
        }
    }
    assert!(g.with_corner(4, [1.0; 2]).is_none());
    assert!(g.with_corner(1, g.corners[0]).is_none());
    assert!(g.with_corner(1, [-2.0, -2.0]).is_none());
    assert!(g.translated(f64::NAN, 0.0).is_none());
    assert!(g.with_divisions([0, 1, 2]).is_none());
    assert!(g.with_divisions([1, 101, 2]).is_none());
    assert!(g.with_snap(3).is_none());
    assert!(g.shifted(Axis::Red, 1).is_some());
    let moved = g.translated(15.0, -10.0).unwrap();
    close(moved.to_canvas(g.corners[0]), [15.0, -10.0]);
    let mut g = moved;
    g.snap[1] = 2;
    assert_eq!(g.with_snap(1).unwrap().snap, [1, 0]);
    for corners in [
        [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [0.0, 1.0]],
        [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]],
    ] {
        g.corners = corners;
        assert!(g.map([0.5; 2]).is_none());
        assert!(g.inverse([0.5; 2]).is_none());
        assert!(g.lines().is_empty());
    }
}

#[test]
fn knots_lock_selection_masks_modes_ties_and_projection() {
    let mut g = grid();
    g.angle = 0.3;
    g.offset = [10.0, 20.0];
    g.divisions = [4, 5, 6];
    let input = g.to_canvas(g.map([0.37, 0.71]).unwrap());
    close(
        g.snap_knot(input).unwrap(),
        g.to_canvas(g.map([0.25, 0.8]).unwrap()),
    );
    close(
        g.snap_knot(g.to_canvas(g.map([-0.1, 1.1]).unwrap()))
            .unwrap(),
        g.to_canvas(g.corners[3]),
    );
    let a = g.to_canvas(g.center().unwrap());
    for (axis, mask) in [(Axis::Green, 1), (Axis::Blue, 2), (Axis::Red, 4)] {
        let v = affine(g.vanishing(axis).unwrap()).unwrap();
        let locked = g.lock_line(a, v).unwrap();
        on_line(locked.0, locked.1, point(v));
        g.detect = [mask, 0];
        assert!(g.lock_line(a, v).is_some());
        if axis == Axis::Red {
            g.snap[0] = 1;
            assert!(g.lock_line(a, v).is_none());
            g.snap[0] = 0;
        }
        g.detect = [7, 0];
    }
    g.snap[0] = 2;
    close(
        g.lock_line(input, add(input, [1.0, 0.0])).unwrap().0,
        g.snap_knot(input).unwrap(),
    );
    g.detect[0] = 0;
    assert!(g.lock_line(a, input).is_none());
    g = PerspectiveGrid::new(2, 100, 100);
    g.corners = [[0.0, 0.0], [8.0, 0.0], [8.0, 4.0], [0.0, 4.0]];
    let (a, b) = g.lock_line([1.0, 1.0], [2.0, 2.0]).unwrap();
    assert!((b[1] - a[1]).abs() < 1e-6);
    close(project(([0.0, 0.0], [1.0, 0.0]), [4.0, 5.0]), [4.0, 0.0]);
    close(project(([1.0, 2.0], [1.0, 2.0]), [4.0, 5.0]), [1.0, 2.0]);
}

#[test]
fn defaults_and_successful_canvas_edits() {
    for points in [2, 3] {
        let g = PerspectiveGrid::new(points, 800, 400);
        assert!(g.is_valid());
        assert_eq!(g.points, points);
        assert_eq!(
            g.corners,
            [
                [400.0, 165.0],
                [520.0, 210.0],
                [400.0, 280.0],
                [280.0, 210.0]
            ]
        );
        assert_eq!(g.anchor, g.center().unwrap());
        assert_eq!(g.surface, 0);
        assert_eq!(g.divisions, [4; 3]);
        assert_eq!(g.depth_distance, 200.0);
        assert_eq!(g.offset, [0.0; 2]);
        assert_eq!(g.angle, 0.0);
        assert_eq!(g.detect, [7, 0]);
        assert_eq!(g.snap, [0, 0]);
        assert!(!g.fixed && g.red_finite);
        if points == 2 {
            assert_eq!(g.red, g.anchor);
            assert_eq!(g.depth_ratio, 0.5);
        } else {
            assert_eq!(g.red, [400.0, 1000.0]);
            assert_eq!(g.depth_ratio, 0.15);
        }
        assert_eq!(
            g.with_divisions([1, 100, 5]).unwrap().divisions,
            [1, 100, 5]
        );
        let mut transformed = g.translated(10.0, 20.0).unwrap();
        transformed.angle = 0.7;
        let target = transformed.to_canvas([401.0, 165.0]);
        let moved = transformed.with_corner(0, target).unwrap();
        close(moved.to_canvas(moved.corners[0]), target);
        assert_eq!(transformed.corners, g.corners);
        let base = g.lines();
        let drawn = transformed.lines();
        assert_eq!(base.len(), drawn.len());
        for (a, b) in base.iter().zip(drawn) {
            close(b.a, transformed.to_canvas(a.a));
            close(b.b, transformed.to_canvas(a.b));
            assert_eq!(a.axis, b.axis);
            assert_eq!(a.border, b.border);
        }
    }
}

#[test]
fn nearly_parallel_axes_and_directional_red_homology() {
    let mut g = grid();
    g.corners = [[0.0, 0.0], [8.0, 0.0], [8.0, 4.000001], [0.0, 4.0]];
    assert_eq!(g.vanishing(Axis::Green).unwrap()[2], 0.0);
    assert_eq!(g.vanishing(Axis::Blue).unwrap()[2], 0.0);
    assert!(g.map([0.5; 2]).is_some());
    g = grid();
    g.red_finite = false;
    g.red = [3.0, 4.0];
    g.depth_distance = 0.5;
    let q = g.opposite().unwrap();
    for i in 0..4 {
        on_line(g.corners[i], q[i], g.vanishing(Axis::Red).unwrap());
        on_line(
            q[i],
            q[(i + 1) % 4],
            g.vanishing(if i % 2 == 0 { Axis::Green } else { Axis::Blue })
                .unwrap(),
        );
    }
    let center = affine(intersection(q[0], q[2], q[1], q[3]).unwrap()).unwrap();
    close(center, add(g.center().unwrap(), [0.3, 0.4]));
}

#[test]
fn affine_canvas_properties_for_all_grid_kinds() {
    let matrices = [
        [-1., 0., 640., 0., 1., 0.],
        [1., 0., 0., 0., -1., 480.],
        [0., -1., 480., 1., 0., 0.],
        [0., 1., 0., -1., 0., 640.],
        [1., 0., 17., 0., 1., -29.],
        [1.7, 0., 0., 0., 0.63, 0.],
    ];
    let tolerance = 640. * 1e-6;
    let near = |a: Point, b: Point| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) <= tolerance;
    for kind in 0..3 {
        for parallel in [false, true] {
            let mut g = PerspectiveGrid::new(if kind == 0 { 2 } else { 3 }, 640, 480);
            if parallel {
                g.corners = [[40., 50.], [240., 50.], [240., 170.], [40., 170.]];
            }
            g.angle = 0.37;
            g.offset = [31.25, -18.75];
            g.anchor = [13.5, 27.25];
            g.divisions = [5, 7, 9];
            g.detect = [5, 130];
            g.snap = [2, 1];
            g.surface = -2;
            g.fixed = true;
            g.extra = b"test\x03\0\0\0abc".to_vec();
            if kind == 2 {
                g.red_finite = false;
                g.red = [3., -4.];
                g.depth_distance = -31.7;
            }
            for m in matrices {
                let apply = |p: Point| {
                    [
                        m[0] * p[0] + m[1] * p[1] + m[2],
                        m[3] * p[0] + m[4] * p[1] + m[5],
                    ]
                };
                let next = g.transformed(m).unwrap();
                assert!(next.is_valid());
                assert_eq!(PerspectiveGrid::parse(&next.to_bytes()), Some(next.clone()));
                assert_eq!(
                    (
                        next.angle,
                        next.depth_ratio,
                        next.divisions,
                        next.detect,
                        next.snap,
                        next.surface,
                        next.fixed,
                        &next.extra
                    ),
                    (
                        g.angle,
                        g.depth_ratio,
                        g.divisions,
                        g.detect,
                        g.snap,
                        g.surface,
                        g.fixed,
                        &g.extra
                    )
                );
                assert!(near(
                    next.to_canvas(next.anchor),
                    apply(g.to_canvas(g.anchor))
                ));
                let mut lines = next.lines();
                assert_eq!(lines.len(), g.lines().len());
                if kind != 0 {
                    assert_eq!(lines.iter().filter(|l| l.axis == Axis::Red).count(), 4);
                }
                for line in g.lines() {
                    let (a, b) = (apply(line.a), apply(line.b));
                    let i = lines.iter().position(|l| l.axis == line.axis && l.border == line.border
                        && ((near(l.a, a) && near(l.b, b)) || (near(l.a, b) && near(l.b, a))))
                        .unwrap_or_else(|| panic!("unmatched line: kind={kind}, parallel={parallel}, matrix={m:?}, {line:?}"));
                    lines.swap_remove(i);
                }
                for axis in [Axis::Green, Axis::Blue, Axis::Red] {
                    let v = g.vanishing(axis).unwrap();
                    let got = next.vanishing(axis).unwrap();
                    assert_eq!(got[2], v[2]);
                    let want = if v[2] == 0. {
                        unit([m[0] * v[0] + m[1] * v[1], m[3] * v[0] + m[4] * v[1]]).unwrap()
                    } else {
                        apply([v[0], v[1]])
                    };
                    assert!(
                        near([got[0], got[1]], want),
                        "{axis:?}: {got:?} vs {want:?}, {m:?}"
                    );
                }
                for uv in [[0.13, 0.28], [0.73, 0.91], [-0.2, 1.1], [0.48, 0.56]] {
                    let p = g.to_canvas(g.map(uv).unwrap());
                    assert!(near(
                        next.snap_knot(apply(p)).unwrap(),
                        apply(g.snap_knot(p).unwrap())
                    ));
                }
            }
        }
    }
}

#[test]
fn affine_grid_rejects_degenerate_or_nonfinite_results() {
    let g = PerspectiveGrid::new(3, 640, 480);
    for m in [
        [0.; 6],
        [f64::NAN; 6],
        [f64::INFINITY; 6],
        [f64::MAX, 0., 0., 0., f64::MAX, 0.],
    ] {
        assert!(g.transformed(m).is_none());
    }
}
