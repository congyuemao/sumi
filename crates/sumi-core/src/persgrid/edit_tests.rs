use super::*;

#[test]
fn edit_overlay_subdivides_only_the_selected_side_in_red() {
    let mut g = PerspectiveGrid::square(3, [0., 0.], 80.);
    g.red = [150., -20.];
    for (ratio, edge) in [(0.5, 1), (-0.4, 3)] {
        g.depth_ratio = ratio;
        let lines = g.red_divisions();
        assert_eq!(lines.len(), 3);
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(l.axis, Axis::Red);
            assert!(!l.border);
            for (p, k) in [(l.a, edge), (l.b, (edge + 1) % 4)] {
                assert!((g.edge_parameter(k, true, p).unwrap() - (i + 1) as f64 / 4.).abs() < 1e-8);
            }
        }
        assert!(g.lines().iter().all(|l| l.axis != Axis::Red || l.border));
    }
    g.red_finite = false;
    g.red = [1., 0.];
    near(g.red_divisions()[0].a, add(g.corners[0], [50., 0.]));
    assert!(g.edge_parameter(usize::MAX, false, [0.; 2]).is_none());
    g.points = 2;
    assert!(g.red_divisions().is_empty());
    assert!(g.edge_parameter(0, true, [0.; 2]).is_none());
}

fn fixture() -> PerspectiveGrid {
    let mut g = PerspectiveGrid::square(3, [0., 0.], 80.);
    g.red = [160., -190.];
    g.divisions = [4, 5, 6];
    g.angle = 0.2;
    g.offset = [17., 21.];
    g.fixed = true;
    g.detect = [3, 135];
    g.snap = [1, 2];
    g.extra = b"test\0\0\0\0".to_vec();
    g
}
fn checked(base: &PerspectiveGrid, result: Option<PerspectiveGrid>) -> PerspectiveGrid {
    let g = result.unwrap();
    assert!(g.edit_valid());
    assert_eq!(PerspectiveGrid::parse(&g.to_bytes()), Some(g.clone()));
    assert_eq!(
        (g.fixed, g.detect, g.snap, &g.extra),
        (base.fixed, base.detect, base.snap, &base.extra)
    );
    g
}
fn near(a: Point, b: Point) {
    assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-7, "{a:?} vs {b:?}");
}
fn faces(a: &PerspectiveGrid, b: &PerspectiveGrid) {
    for (p, q) in a
        .corners
        .into_iter()
        .chain(a.opposite().unwrap())
        .zip(b.corners.into_iter().chain(b.opposite().unwrap()))
    {
        near(p, q);
    }
}

#[test]
fn red_handles_edit_only_their_geometry() {
    let g = fixture();
    let a = g.to_canvas(g.red);
    let b = g.to_canvas([190., -155.]);
    let moved = checked(&g, g.moved_red(a, b));
    near(moved.red, [190., -155.]);
    assert_eq!(moved.corners, g.corners);
    assert_eq!(moved.anchor, g.anchor);
    let anchored = checked(&g, g.moved_anchor(a, b, false));
    near(anchored.anchor, [30., 35.]);
    assert_eq!(anchored.red, g.red);
    let locked = checked(&g, g.moved_anchor(a, b, true));
    near(
        sub(locked.red, locked.anchor),
        sub(
            project((locked.anchor, add(locked.anchor, g.red)), g.red),
            locked.anchor,
        ),
    );
    let rotated = checked(&g, g.rotated_red(a, g.to_canvas([190., 160.])));
    near(rotated.red, [190., 160.]);
    assert_eq!(rotated.anchor, g.anchor);
    assert!(g.rotated_red(g.to_canvas(g.anchor), a).is_none());
    assert!(g.moved_red([f64::NAN, 0.], b).is_none());
    assert!(g.moved_anchor(a, [0., f64::INFINITY], false).is_none());
    let two = PerspectiveGrid::square(2, [0.; 2], 80.);
    assert!(two.moved_red(a, b).is_none() && two.moved_anchor(a, b, false).is_none());
}

#[test]
fn far_corner_solves_depth_in_both_modes_and_at_center() {
    for mode in 0..3 {
        let mut g = PerspectiveGrid::new(3, 500, 400);
        if mode == 1 {
            g.red = g.center().unwrap();
        }
        if mode == 2 {
            g.red_finite = false;
            g.red = [0., 2.];
            g.depth_distance = 10.;
        }
        let mut expected = g.clone();
        if g.red_finite {
            expected.depth_ratio = 0.27;
        } else {
            expected.depth_distance = 26.;
        }
        for i in 0..4 {
            let a = g.to_canvas(g.opposite().unwrap()[i]);
            let b = g.to_canvas(expected.opposite().unwrap()[i]);
            let edited = checked(&g, g.dragged_depth(i, a, b));
            faces(&edited, &expected);
            assert_eq!(edited.red, g.red);
        }
        assert!(g.dragged_depth(4, [0.; 2], [1.; 2]).is_none());
        assert!(g.dragged_depth(0, [0.; 2], [f64::NAN; 2]).is_none());
    }
}

#[test]
fn whole_rotation_keeps_eight_corner_centroid_and_quantizes_angle() {
    let g = fixture();
    let center = scale(
        g.corners
            .into_iter()
            .chain(g.opposite().unwrap())
            .fold([0.; 2], add),
        0.125,
    );
    let pivot = g.to_canvas(center);
    let rotated = checked(
        &g,
        g.rotated(add(pivot, [10., 0.]), add(pivot, [8., 7.]), true),
    );
    near(rotated.to_canvas(center), pivot);
    assert_eq!(rotated.angle, std::f64::consts::FRAC_PI_4);
    assert_eq!(rotated.corners, g.corners);
    assert!(g.rotated(pivot, pivot, false).is_none());
}

#[test]
fn free_and_fixed_edges_and_corners() {
    let mut g = PerspectiveGrid::new(3, 400, 400);
    g.fixed = true;
    let [a, b, c, d] = g.corners;
    let target = add(a, [-6., -8.]);
    let e = checked(&g, g.edited_edge(0, a, target, false, true));
    near(e.corners[0], project((a, b), target));
    near(sub(e.corners[1], b), sub(e.corners[0], a));
    assert_eq!([e.corners[2], e.corners[3]], [c, d]);
    let free = checked(&g, g.edited_corner(0, a, target, false, false));
    assert_eq!(free.corners, [target, b, c, d]);
    for fixed in [
        g.edited_edge(0, a, target, true, false),
        g.edited_corner(0, a, target, true, false),
    ] {
        let fixed = checked(&g, fixed);
        near(fixed.corners[2], c);
        for axis in [Axis::Green, Axis::Blue] {
            near(
                affine(g.vanishing(axis).unwrap()).unwrap(),
                affine(fixed.vanishing(axis).unwrap()).unwrap(),
            );
        }
    }
    assert!(g.edited_edge(usize::MAX, a, b, false, false).is_none());
    assert!(g.edited_corner(usize::MAX, a, b, false, false).is_none());
    assert!(g.edited_corner(0, a, c, false, false).is_none());
}

#[test]
fn shifting_both_planes_and_resizing_preserve_cell_locations() {
    let g = PerspectiveGrid::new(3, 400, 400);
    for axis in [Axis::Green, Axis::Blue, Axis::Red] {
        let moved = checked(&g, g.shifted(axis, 1));
        assert_eq!(moved.divisions, g.divisions);
        faces(&g, &checked(&moved, moved.shifted(axis, -1)));
    }
    for corner in [false, true] {
        let resized = checked(&g, g.resized_cells(0, corner, [-1, -2]));
        assert_eq!(
            resized.divisions,
            if corner { [5, 6, 4] } else { [4, 6, 4] }
        );
        near(
            resized
                .map([if corner { 0.2 } else { 0. }, 2. / 6.])
                .unwrap(),
            g.corners[0],
        );
        near(resized.corners[2], g.corners[2]);
        assert_eq!(resized.anchor, g.anchor);
    }
    assert!(g.resized_cells(1, true, [i32::MAX, i32::MIN]).is_none());
    assert!(g.resized_cells(4, false, [0, 0]).is_none());
    assert_eq!(
        checked(&g, g.resized_cells(0, false, [0, 200])).divisions,
        [4, 1, 4]
    );
    assert!(
        PerspectiveGrid::square(2, [0.; 2], 50.)
            .shifted(Axis::Red, 1)
            .is_none()
    );
}

#[test]
fn relative_surface_tables_permute_both_faces_and_close_cycles() {
    let g = fixture();
    assert_eq!(checked(&g, g.with_surface(0)), g);
    let vertices: Vec<_> = g.corners.into_iter().chain(g.opposite().unwrap()).collect();
    for s in 0..6 {
        let result = checked(&g, g.with_surface(s as u8));
        for (p, i) in result
            .corners
            .into_iter()
            .chain(result.opposite().unwrap())
            .zip(super::edit::SURFACES[s].vertices)
        {
            near(p, vertices[i]);
        }
        assert_eq!(result.surface, s as i32);
        assert_eq!(
            result.divisions,
            match s {
                2 | 3 => [6, 5, 4],
                4 | 5 => [4, 6, 5],
                _ => g.divisions,
            }
        );
        let inverse = [0, 1, 3, 2, 5, 4][s];
        let back = checked(&result, result.with_surface(inverse));
        assert_eq!(back.surface, 0);
        faces(&g, &back);
    }
    // Read each transition from the actual table. From state 1 the
    // blue-side selections are absolute 4/5, unlike the green quarter turns.
    for (selections, states) in [
        ([2, 2, 2, 2], [2, 1, 3, 0]),
        ([3, 3, 3, 3], [3, 1, 2, 0]),
        ([4, 4, 5, 4], [4, 1, 5, 0]),
        ([5, 5, 4, 5], [5, 1, 4, 0]),
    ] {
        let mut step = g.clone();
        for (s, state) in selections.into_iter().zip(states) {
            step = checked(&step, step.with_surface(s));
            assert_eq!(step.surface, state);
        }
        faces(&g, &step);
        assert_eq!(step.surface, 0);
    }
    assert!(g.with_surface(6).is_none());
    let mut bad = g;
    bad.surface = -1;
    assert!(bad.with_surface(1).is_none());
}
