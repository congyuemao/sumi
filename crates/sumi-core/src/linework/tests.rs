use super::*;
use crate::{Command, Document, Editor, Outcome};

fn editor() -> (Editor, u32) {
    let mut ed = Editor::new(Document::new(300, 200, None).unwrap());
    let Ok(Outcome::LayerAdded { layer }) = ed.apply(Command::AddPenLayer {
        name: None,
        above: None,
        parent: None,
    }) else {
        panic!("no pen layer");
    };
    (ed, layer)
}

fn alpha(ed: &Editor, layer: u32, x: i32, y: i32) -> f32 {
    ed.document().layer(layer).unwrap().pixel(x, y)[3]
}

fn line(ed: &mut Editor, layer: u32, y: f32, color: Color) -> u32 {
    let points = (0..=40)
        .map(|i| StrokePoint {
            x: 50.0 + i as f32 * 5.0,
            y,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect();
    match ed.apply(Command::PenStroke {
        symmetry: None,
        layer,
        points,
        style: PenStyle {
            color,
            size: 6.0,
            ..PenStyle::default()
        },
        tolerance: 1.0,
        pressure_points: true,
        curve: PenCurve::Normal,
        trim_hooks: true,
    }) {
        Ok(Outcome::PathAdded { path, .. }) => path,
        other => panic!("{other:?}"),
    }
}

#[test]
fn connected_paths_reverse_pressure_records_and_undo_in_one_step() {
    use super::geometry::{GeometryEdit as G, NodeRef};
    let (mut ed, layer) = editor();
    let source = line(&mut ed, layer, 50.0, Color::BLACK);
    let mut doc = ed.document().clone();
    let work = std::sync::Arc::make_mut(doc.layer_mut(layer).unwrap().linework.as_mut().unwrap());
    let original = &mut work.shapes[0].paths[0];
    original.rest = [0xab, 0x2b];
    original.points[0].rest = [0x88, 3, 4];
    original.points[0].pressure.push(PressurePoint {
        id: 77,
        pos: 0.25,
        weight: 0.5,
        second: 0.87,
        rest: [3, 1, 4, 1],
    });
    let mut ed = Editor::new(doc);
    let apply = |ed: &mut Editor, edit| {
        let cmd = Command::EditPenGeometry { layer, edit };
        let saved = serde_json::to_vec(&cmd).unwrap();
        let cmd = serde_json::from_slice(&saved).unwrap();
        ed.apply(cmd).unwrap()
    };
    let Outcome::PathAdded { path: copy, .. } = apply(
        &mut ed,
        G::Duplicate {
            path: source,
            delta: [0.0, 50.0],
        },
    ) else {
        panic!("missing duplicate")
    };
    let before = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let Outcome::PathAdded { path: joined, .. } = apply(
        &mut ed,
        G::Connect {
            from: NodeRef {
                path: source,
                node: 1,
            },
            to: NodeRef {
                path: copy,
                node: 1,
            },
        },
    ) else {
        panic!("missing join")
    };
    let out = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    assert_eq!(out.path_count(), 1);
    let (s, p) = out.find_path(joined).unwrap();
    let p = &out.shapes[s].paths[p];
    assert_eq!(p.rest, [0xab, 0x2b]);
    assert_eq!(p.points.len(), 4);
    assert_eq!(p.points[3].rest, [0x88, 3, 4]);
    assert_eq!(p.points[2].pressure[0].id, 77);
    assert_eq!(p.points[2].pressure[0].pos, 0.75);
    assert_eq!(p.points[2].pressure[0].second, 0.87);
    assert_eq!(p.points[2].pressure[0].rest, [3, 1, 4, 1]);
    assert_eq!(abs_nodes(p)[3].point, [50.0, 100.0]);
    ed.undo().unwrap();
    assert_eq!(
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap(),
        &before
    );
}

#[test]
fn moving_a_compound_object_moves_its_symmetry_origin_once() {
    use super::geometry::GeometryEdit;
    let (mut ed, layer) = editor();
    let first = line(&mut ed, layer, 50.0, Color::BLACK);
    let mut doc = ed.document().clone();
    let work = std::sync::Arc::make_mut(doc.layer_mut(layer).unwrap().linework.as_mut().unwrap());
    let second = model::first_free_path_id(&work.shapes);
    let shape = &mut work.shapes[0];
    let mut extra = shape.paths[0].clone();
    extra.id = second;
    extra.offset[1] += 40.0;
    shape.paths.push(extra);
    let Style::Ink(style) = &mut shape.style else {
        panic!("missing ink")
    };
    style.inko_tail[1] = 1;
    style.symmetry = Some(LineSymmetry {
        center: [120.0, 60.0],
        angle: 0.0,
        count: 2,
        mirror: 0,
        reserved: [3; 3],
    });
    model::relink(&mut work.shapes);
    let mut ed = Editor::new(doc);
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::MoveShape {
            path: second,
            delta: [3.9, 2.3],
        },
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    let Style::Ink(ink) = &w.shapes[0].style else {
        panic!("missing ink")
    };
    assert_eq!(ink.symmetry.as_ref().unwrap().center, [124.0, 62.0]);
    assert_eq!(w.path_info(first).unwrap().nodes[0].y, 52.0);
    assert_eq!(w.path_info(second).unwrap().nodes[0].y, 92.0);
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::Duplicate {
            path: first,
            delta: [2.1, 5.9],
        },
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    assert_eq!(w.shapes[1].style, w.shapes[0].style);
    assert_eq!(abs_nodes(&w.shapes[1].paths[0])[0].point, [56.0, 58.0]);
}

#[test]
fn path_handle_modes_and_selected_transform_keep_native_records() {
    use super::geometry::{GeometryEdit as G, HandleMode as H, NodeRef};
    let (mut ed, layer) = editor();
    let mut a = PenNode::at(40.0, 40.0);
    a.handle_in = Some([30.0, 40.0]);
    a.handle_out = Some([60.0, 40.0]);
    let Outcome::PathAdded { path, .. } = ed
        .apply(Command::PenPath {
            layer,
            nodes: vec![a, PenNode::at(130.0, 40.0)],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Bezier,
            symmetry: None,
        })
        .unwrap()
    else {
        panic!("missing path")
    };
    let target = NodeRef { path, node: 0 };
    let handles = |ed: &Editor| {
        let n = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_info(path)
            .unwrap()
            .nodes
            .remove(0);
        (n.handle_in.unwrap(), n.handle_out.unwrap(), n.sharp)
    };
    for (mode, at, expected) in [
        (H::Rotate, [40.0, 70.0], ([40.0, 30.0], [40.0, 70.0], false)),
        (
            H::Stretch,
            [80.0, 60.0],
            ([40.0, 30.0], [40.0, 60.0], false),
        ),
        (H::Bend, [55.0, 65.0], ([40.0, 30.0], [55.0, 65.0], true)),
        (H::Redraw, [52.0, 45.0], ([28.0, 35.0], [52.0, 45.0], false)),
    ] {
        ed.apply(Command::EditPenGeometry {
            layer,
            edit: G::Handle {
                target,
                incoming: false,
                mode,
                at,
            },
        })
        .unwrap();
        assert_eq!(handles(&ed), expected);
    }
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: G::Transform {
            nodes: vec![target, target],
            matrix: [0.0, -1.0, 90.0, 1.0, 0.0, 0.0],
        },
    })
    .unwrap();
    assert_eq!(handles(&ed), ([55.0, 28.0], [45.0, 52.0], false));
    ed.undo().unwrap();
    assert_eq!(handles(&ed), ([28.0, 35.0], [52.0, 45.0], false));
}

#[test]
fn a_pen_stroke_becomes_a_two_node_line_and_draws() {
    let (mut ed, layer) = editor();
    let info = &ed.document().layer_infos()[1];
    assert_eq!(info.kind, crate::LayerKind::Vector);
    assert_eq!(info.paths, Some(0));
    assert!(info.name.starts_with("钢笔"));
    let path = line(&mut ed, layer, 100.0, Color::BLACK);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let p = w.path_info(path).unwrap();
    assert_eq!(p.nodes.len(), 2, "a straight stroke needs only its ends");
    assert!(alpha(&ed, layer, 150, 100) > 0.99);
    assert!(alpha(&ed, layer, 150, 110) < 0.01);
    ed.undo().unwrap();
    assert_eq!(alpha(&ed, layer, 150, 100), 0.0);
    ed.redo().unwrap();
    assert!(alpha(&ed, layer, 150, 100) > 0.99);
}

#[test]
fn legacy_node_edits_replay_both_pressures_but_native_ids_keep_independent_density() {
    let (mut ed, layer) = editor();
    let path = path_line(&mut ed, layer, (50., 50.), (150., 50.), PenStyle::default());
    let legacy = serde_json::json!({
        "op":"set_pen_path", "layer":layer, "path":path,
        "nodes":[{"x":50,"y":50,"pressure":0.75,"pressure_points":[{"at":0.5,"pressure":0.25}]},{"x":150,"y":50}]
    });
    ed.apply(serde_json::from_value(legacy).unwrap()).unwrap();
    let nodes = |ed: &Editor| {
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_info(path)
            .unwrap()
            .nodes
    };
    let mut exported = nodes(&ed);
    assert_eq!(exported[0].density_pressure, Some(0.75));
    assert_eq!(exported[0].pressure_points[0].density_pressure, Some(0.25));
    exported[0].pressure = 2.0;
    exported[0].density_pressure = None;
    exported[0].pressure_points[0].pressure = 0.9;
    exported[0].pressure_points[0].density_pressure = None;
    ed.apply(Command::SetPenPath {
        layer,
        path,
        nodes: exported,
        closed: None,
    })
    .unwrap();
    let current = nodes(&ed);
    assert_eq!(current[0].density_pressure, Some(0.75));
    assert_eq!(current[0].pressure_points[0].density_pressure, Some(0.25));
}

#[test]
fn pressure_edits_use_local_ids_and_keep_the_other_channel() {
    let (mut ed, layer) = editor();
    let path = line(&mut ed, layer, 80.0, Color::BLACK);
    let read_node = |ed: &Editor| {
        let w = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap();
        w.path_info(path).unwrap().nodes.remove(0)
    };
    let node = read_node(&ed).id.unwrap();
    let apply = |ed: &mut Editor, edit| {
        let cmd = Command::EditPenPressure {
            layer,
            changes: vec![PressureChange { path, node, edit }],
        };
        let bytes = serde_json::to_vec(&cmd).unwrap();
        ed.apply(serde_json::from_slice(&bytes).unwrap())
    };
    apply(
        &mut ed,
        PressureEdit::Set {
            point: None,
            channel: PressureChannel::Density,
            value: 0.3,
        },
    )
    .unwrap();
    apply(
        &mut ed,
        PressureEdit::Set {
            point: None,
            channel: PressureChannel::Width,
            value: 3.0,
        },
    )
    .unwrap();
    assert_eq!(read_node(&ed).density_pressure, Some(0.3));
    assert!(alpha(&ed, layer, 54, 86) > 0.3, "width above 100% is drawn");
    apply(&mut ed, PressureEdit::Insert { at: 0.35 }).unwrap();
    let a = read_node(&ed).pressure_points.remove(0);
    assert!(a.pressure > 1.0 && a.density_pressure.unwrap() < 1.0);
    apply(&mut ed, PressureEdit::Insert { at: 0.8 }).unwrap();
    let id = a.id.unwrap();
    apply(
        &mut ed,
        PressureEdit::Set {
            point: Some(id),
            channel: PressureChannel::Density,
            value: 0.1,
        },
    )
    .unwrap();
    apply(&mut ed, PressureEdit::Move { point: id, at: 0.9 }).unwrap();
    let before_delete = read_node(&ed);
    assert!((before_delete.pressure_points[0].at - 0.79).abs() < 1e-12);
    assert_eq!(before_delete.pressure_points[0].pressure, a.pressure);
    assert_eq!(before_delete.pressure_points[0].density_pressure, Some(0.1));
    assert!(
        apply(
            &mut ed,
            PressureEdit::Set {
                point: Some(id),
                channel: PressureChannel::Density,
                value: 1.1
            }
        )
        .is_err()
    );
    assert_eq!(before_delete, read_node(&ed));
    apply(&mut ed, PressureEdit::Delete { point: id }).unwrap();
    assert_eq!(
        read_node(&ed).pressure_points,
        before_delete.pressure_points[1..]
    );
    ed.undo().unwrap();
    assert_eq!(read_node(&ed), before_delete);
    ed.redo().unwrap();
    assert_eq!(read_node(&ed).pressure_points.len(), 1);
}

#[test]
fn brushes_refuse_a_pen_layer() {
    let (mut ed, layer) = editor();
    let err = ed
        .apply(Command::Fill {
            layer,
            color: Color::BLACK,
            opacity: 1.0,
            target: crate::Target::Pixels,
        })
        .unwrap_err();
    assert!(err.to_string().contains("pen"), "{err}");
}

#[test]
fn delete_restyle_edit_and_move_paths() {
    let (mut ed, layer) = editor();
    let a = line(&mut ed, layer, 60.0, Color::BLACK);
    let b = line(&mut ed, layer, 140.0, Color::BLACK);
    // 修正液
    ed.apply(Command::DeletePenPaths {
        layer,
        paths: vec![a],
    })
    .unwrap();
    assert_eq!(alpha(&ed, layer, 150, 60), 0.0);
    assert!(alpha(&ed, layer, 150, 140) > 0.99);
    // 改颜色 + 修改线
    ed.apply(Command::SetPenStyle {
        layer,
        paths: vec![b],
        color: Some(Color([255, 0, 0])),
        size: Some(20.0),
        density: None,
        hardness: None,
        binary: None,
    })
    .unwrap();
    let px = ed.document().layer(layer).unwrap().pixel(150, 145);
    assert!(px[3] > 0.99 && px[0] > 0.99 && px[1] < 0.01, "{px:?}");
    // 编辑路径: bend the line up in the middle
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let mut nodes = w.path_info(b).unwrap().nodes;
    nodes.insert(1, PenNode::at(150.0, 100.0));
    ed.apply(Command::SetPenPath {
        layer,
        path: b,
        nodes,
        closed: None,
    })
    .unwrap();
    assert!(alpha(&ed, layer, 150, 102) > 0.9);
    // move
    ed.apply(Command::MovePenPaths {
        layer,
        paths: vec![b],
        dx: 0.0,
        dy: 30.0,
    })
    .unwrap();
    assert!(alpha(&ed, layer, 150, 132) > 0.9);
    assert!(alpha(&ed, layer, 150, 102) < 0.01);
    for _ in 0..4 {
        ed.undo().unwrap();
    }
    assert!(alpha(&ed, layer, 150, 60) > 0.99);
}

#[test]
fn pen_path_draws_a_closed_polyline_and_rasterize_keeps_pixels() {
    let (mut ed, layer) = editor();
    let mut nodes: Vec<PenNode> = [(50.0, 50.0), (150.0, 50.0), (150.0, 150.0)]
        .iter()
        .map(|&(x, y)| PenNode::at(x, y))
        .collect();
    for n in &mut nodes {
        n.sharp = true;
    }
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes,
        closed: true,
        style: PenStyle::default(),
        curve: PenCurve::Normal,
    })
    .unwrap();
    // the closing edge runs on the diagonal
    assert!(alpha(&ed, layer, 100, 100) > 0.9);
    assert!(alpha(&ed, layer, 150, 100) > 0.9);
    ed.apply(Command::RasterizeLayer { layer }).unwrap();
    assert!(ed.document().layer(layer).unwrap().is_raster());
    assert!(alpha(&ed, layer, 100, 100) > 0.9);
    ed.undo().unwrap();
    assert!(ed.document().layer(layer).unwrap().linework.is_some());
}

#[test]
fn a_tap_makes_a_dot() {
    let (mut ed, layer) = editor();
    ed.apply(Command::PenStroke {
        symmetry: None,
        layer,
        points: vec![StrokePoint {
            x: 100.0,
            y: 100.0,
            pressure: 1.0,
            tip_angle: None,
        }],
        style: PenStyle {
            size: 10.0,
            ..PenStyle::default()
        },
        tolerance: 1.0,
        pressure_points: true,
        curve: PenCurve::Normal,
        trim_hooks: true,
    })
    .unwrap();
    assert!(alpha(&ed, layer, 100, 100) > 0.2);
}

#[test]
fn file_form_round_trips_and_draws_the_same() {
    let (mut ed, layer) = editor();
    line(&mut ed, layer, 60.0, Color([10, 200, 30]));
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let back = Linework::from_file(&w.to_file(), LineworkKind::Ink).unwrap();
    assert_eq!(*w, back);
    let tiles = back.render((300, 200), None, None);
    let l = ed.document().layer(layer).unwrap();
    assert_eq!(tiles.len(), l.tiles.len());
    for (k, t) in &tiles {
        assert_eq!(t.raw(), l.tiles[k].raw());
    }
}

#[test]
fn hit_tests_find_lines_and_nodes() {
    let (mut ed, layer) = editor();
    let a = line(&mut ed, layer, 60.0, Color::BLACK);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert_eq!(w.hit_path([120.0, 62.0], 1.0), Some(a));
    assert_eq!(w.hit_path([120.0, 80.0], 1.0), None);
    assert_eq!(w.hit_node([51.0, 61.0], 4.0), Some((a, 0)));
}

#[test]
fn a_figure_fills() {
    let mut w = Linework::new(LineworkKind::Shape);
    let mut path = Path {
        id: 1,
        next_in_layer: 0,
        offset: [0.0; 2],
        curve: CurveType::Normal,
        closed: true,
        rest: [0; 2],
        points: Vec::new(),
    };
    let mut nodes: Vec<PenNode> = [(10.0, 10.0), (60.0, 10.0), (60.0, 60.0), (10.0, 60.0)]
        .iter()
        .map(|&(x, y)| PenNode::at(x, y))
        .collect();
    nodes.iter_mut().for_each(|n| n.sharp = true);
    set_nodes(&mut path, &nodes);
    w.shapes.push(Shape {
        id: 1,
        next: 0,
        style: Style::Fill {
            symmetry: None,
            color: model::color_from_rgba8([0, 0, 255, 255]),
            extra: Vec::new(),
        },
        paths: vec![path],
    });
    let mut l = Layer::new(1, "");
    l.tiles = w.render((100, 100), None, None);
    let p = l.pixel(30, 30);
    assert!(p[3] > 0.99 && p[2] > 0.99, "{p:?}");
    assert_eq!(l.pixel(70, 30)[3], 0.0);
    assert_eq!(w.hit_path([30.0, 30.0], 0.0), Some(1));
}

fn path_line(ed: &mut Editor, layer: u32, a: (f64, f64), b: (f64, f64), style: PenStyle) -> u32 {
    match ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: vec![PenNode::at(a.0, a.1), PenNode::at(b.0, b.1)],
        closed: false,
        style,
        curve: PenCurve::Normal,
    }) {
        Ok(Outcome::PathAdded { path, .. }) => path,
        other => panic!("{other:?}"),
    }
}

fn erase(ed: &mut Editor, layer: u32, at: [f64; 2], extent: EraseExtent) {
    ed.apply(Command::ErasePenLines {
        layer,
        points: vec![at],
        radius: 5.0,
        extent,
    })
    .unwrap();
}

#[test]
fn symmetric_pen_lines_render_bound_and_erase_as_one_source() {
    use crate::symmetry::Symmetry;
    for stroke in [false, true] {
        let (mut ed, layer) = editor();
        let symmetry = Some(Symmetry::Point {
            center: [150.0, 100.0],
            angle: 0.0,
            divisions: 2,
            mirror: false,
        });
        let style = PenStyle {
            size: 6.0,
            ..PenStyle::default()
        };
        let cmd = if stroke {
            Command::PenStroke {
                layer,
                symmetry,
                style,
                points: vec![
                    StrokePoint {
                        x: 30.0,
                        y: 40.0,
                        pressure: 1.0,
                        tip_angle: None,
                    },
                    StrokePoint {
                        x: 90.0,
                        y: 40.0,
                        pressure: 1.0,
                        tip_angle: None,
                    },
                ],
                tolerance: 1.0,
                pressure_points: true,
                curve: PenCurve::Normal,
                trim_hooks: false,
            }
        } else {
            Command::PenPath {
                layer,
                symmetry,
                style,
                nodes: vec![PenNode::at(30.0, 40.0), PenNode::at(90.0, 40.0)],
                closed: false,
                curve: PenCurve::Normal,
            }
        };
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(json["symmetry"]["kind"], "point");
        ed.apply(serde_json::from_value(json).unwrap()).unwrap();
        assert!(alpha(&ed, layer, 60, 40) > 0.99);
        assert!(alpha(&ed, layer, 240, 160) > 0.99);
        assert_eq!(alpha(&ed, layer, 60, 160), 0.0);
        let l = ed.document().layer(layer).unwrap();
        let w = l.linework.as_ref().unwrap();
        assert_eq!(w.path_count(), 1);
        let bounds = Linework::shape_bounds(&w.shapes[0]).unwrap();
        assert!(
            bounds[0] <= 27.0 && bounds[1] <= 37.0 && bounds[2] >= 273.0 && bounds[3] >= 163.0,
            "{bounds:?}"
        );
        let tiles = Linework::shape_tiles(&w.shapes[0]);
        assert!(tiles.contains(&tile_key(260, 160)));
        let full = w.render((300, 200), None, None);
        assert_eq!(full, l.tiles, "incremental and full rendering agree");
        let only = HashSet::from([tile_key(260, 160)]);
        let partial = w.render((300, 200), Some(&only), None);
        assert_eq!(
            partial.get(&tile_key(260, 160)),
            full.get(&tile_key(260, 160))
        );

        // Copies have no independent paths or eraser targets. Erasing the
        // source cuts every image; touching only a copy does nothing.
        erase(&mut ed, layer, [240.0, 160.0], EraseExtent::Whole);
        assert!(alpha(&ed, layer, 240, 160) > 0.99);
        erase(&mut ed, layer, [60.0, 40.0], EraseExtent::Touched);
        assert_eq!(alpha(&ed, layer, 60, 40), 0.0);
        assert_eq!(alpha(&ed, layer, 240, 160), 0.0);
        assert!(alpha(&ed, layer, 40, 40) > 0.99);
        assert!(alpha(&ed, layer, 260, 160) > 0.99);
        ed.undo().unwrap();
        assert!(alpha(&ed, layer, 240, 160) > 0.99);
        erase(&mut ed, layer, [60.0, 40.0], EraseExtent::Whole);
        assert_eq!(alpha(&ed, layer, 240, 160), 0.0);
    }
}

#[test]
fn materialized_pen_paths_keep_control_handles_and_pressure() {
    let (mut ed, layer) = editor();
    let mut a = PenNode::at(12., 17.);
    a.handle_out = Some([18., 24.]);
    a.pressure_points.push(PressureMark {
        id: None,
        density_pressure: None,
        at: 0.45,
        pressure: 0.7,
    });
    let mut b = PenNode::at(44., 28.);
    b.handle_in = Some([32., 38.]);
    let Outcome::PathAdded { path, .. } = ed
        .apply(Command::PenPath {
            layer,
            nodes: vec![a, b],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Bezier,
            symmetry: Some(crate::symmetry::Symmetry::Point {
                center: [100., 75.],
                angle: 0.,
                divisions: 2,
                mirror: false,
            }),
        })
        .unwrap()
    else {
        panic!()
    };
    ed.apply(Command::MaterializeSymmetry {
        layer,
        paths: vec![path],
    })
    .unwrap();
    let lines = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_deref()
        .unwrap();
    let original = &lines.shapes[0].paths[0];
    let rotated = &lines.shapes[1].paths[0];
    assert_ne!(original.id, rotated.id);
    assert_eq!(original.curve, rotated.curve);
    for (a, b) in original.points.iter().zip(&rotated.points) {
        for (p, q) in [
            (a.point, b.point),
            (a.handle_out, b.handle_out),
            (a.handle_in, b.handle_in),
        ] {
            assert!((original.offset[0] + p[0] + rotated.offset[0] + q[0] - 200.).abs() < 1e-9);
            assert!((original.offset[1] + p[1] + rotated.offset[1] + q[1] - 150.).abs() < 1e-9);
        }
        assert_eq!(a.pressure, b.pressure);
        assert_eq!(a.weight, b.weight);
    }
    let copy_id = rotated.id;
    ed.apply(Command::DeletePenPaths {
        layer,
        paths: vec![copy_id],
    })
    .unwrap();
    let lines = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_deref()
        .unwrap();
    assert_eq!(lines.path_count(), 1);
    assert!(lines.find_path(path).is_some());
}

#[test]
fn pen_command_logs_without_symmetry_remain_compatible() {
    for text in [
        r#"{"op":"pen_path","layer":1,"nodes":[]}"#,
        r#"{"op":"pen_stroke","layer":1,"points":[]}"#,
    ] {
        let cmd: Command = serde_json::from_str(text).unwrap();
        assert!(serde_json::to_value(cmd).unwrap().get("symmetry").is_none());
    }
}

#[test]
fn fill_symmetry_draws_and_bounds_mirrored_figure() {
    let shape = Shape {
        id: 1,
        next: 0,
        style: Style::Fill {
            color: model::color_from_rgba8([0, 0, 0, 255]),
            symmetry: Some(
                crate::symmetry::Symmetry::Line {
                    center: [150.0, 100.0],
                    angle: std::f32::consts::FRAC_PI_2,
                }
                .into(),
            ),
            extra: Vec::new(),
        },
        paths: vec![figure_path(
            FigureKind::Rectangle,
            [20.0, 30.0, 40.0, 50.0],
            1,
        )],
    };
    let mut layer = Layer::new(1, "");
    layer.tiles = Linework::draw_on_top(&shape, &HashMap::new(), (300, 200), None);
    assert!(layer.pixel(30, 40)[3] > 0.99);
    assert!(layer.pixel(270, 40)[3] > 0.99);
    assert_eq!(layer.pixel(150, 40)[3], 0.0);
    let bounds = Linework::shape_bounds(&shape).unwrap();
    assert!(bounds[0] <= 20.0 && bounds[2] >= 280.0);
}

#[test]
fn the_eraser_cuts_touches_intersections_or_whole_lines() {
    let (mut ed, layer) = editor();
    let st = PenStyle::default();
    path_line(&mut ed, layer, (50.0, 100.0), (250.0, 100.0), st.clone());
    // 接触处: only around x = 150
    erase(&mut ed, layer, [150.0, 100.0], EraseExtent::Touched);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert_eq!(w.path_count(), 2, "the line falls apart in two");
    assert_eq!(alpha(&ed, layer, 150, 100), 0.0);
    assert!(alpha(&ed, layer, 100, 100) > 0.9 && alpha(&ed, layer, 200, 100) > 0.9);
    ed.undo().unwrap();
    // 到交点: two crossing lines at x = 100 and x = 200
    path_line(&mut ed, layer, (100.0, 50.0), (100.0, 150.0), st.clone());
    path_line(&mut ed, layer, (200.0, 50.0), (200.0, 150.0), st.clone());
    erase(&mut ed, layer, [150.0, 100.0], EraseExtent::Intersection);
    assert_eq!(alpha(&ed, layer, 130, 100), 0.0);
    assert_eq!(alpha(&ed, layer, 170, 100), 0.0);
    assert!(alpha(&ed, layer, 70, 100) > 0.9 && alpha(&ed, layer, 230, 100) > 0.9);
    assert!(alpha(&ed, layer, 100, 70) > 0.9, "the crossing lines stay");
    // 整条线
    erase(&mut ed, layer, [100.0, 60.0], EraseExtent::Whole);
    assert_eq!(alpha(&ed, layer, 100, 70), 0.0);
    assert!(alpha(&ed, layer, 200, 70) > 0.9);
}

#[test]
fn splitting_and_joining_segments_keeps_pressure_positions_and_both_channels() {
    use geometry::{GeometryEdit, NodeRef};
    let (mut ed, layer) = editor();
    let path = path_line(&mut ed, layer, (20., 50.), (160., 50.), PenStyle::default());
    let mut doc = ed.document().clone();
    let ink = std::sync::Arc::make_mut(doc.layer_mut(layer).unwrap().linework.as_mut().unwrap());
    let p = &mut ink.shapes[0].paths[0];
    p.points[0].pressure = [(0.25, 0.4, 0.9), (0.75, 0.7, 0.3)]
        .into_iter()
        .enumerate()
        .map(|(i, (pos, weight, second))| PressurePoint {
            id: 80 + i as u32,
            pos,
            weight,
            second,
            rest: [5, 4, 3, 2],
        })
        .collect();
    let before = p.clone();
    let mut ed = Editor::new(doc);
    let target = |node| NodeRef { path, node };
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::InsertNode {
            target: target(0),
            t: 0.5,
        },
    })
    .unwrap();
    let ink = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    let half = &ink.shapes[0].paths[0];
    assert_eq!(half.points.len(), 3);
    for (i, q, xy) in half.pressure_handles() {
        let old = &before.points[0].pressure[i];
        assert!((xy[0] - (20. + old.pos * 140.)).abs() < 0.02);
        assert_eq!(
            (q.weight, q.second, q.rest),
            (old.weight, old.second, old.rest)
        );
    }
    assert_eq!(half.pressure_handles().len(), 2);
    assert_eq!(half.points[0].pressure[0].id, 80);
    assert_eq!(half.points[1].pressure[0].id, 1);
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::DeleteNode { target: target(1) },
    })
    .unwrap();
    let ink = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    assert_eq!(
        Linework::from_file(&ink.to_file(), ink.kind).unwrap(),
        **ink
    );
    let merged = &ink.shapes[0].paths[0];
    assert_eq!(merged.points[0].pressure.len(), 2);
    for (q, old) in merged.points[0]
        .pressure
        .iter()
        .zip(&before.points[0].pressure)
    {
        assert!((q.pos - old.pos).abs() < 1e-6);
        assert_eq!(
            (q.weight, q.second, q.rest),
            (old.weight, old.second, old.rest)
        );
    }
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert_eq!(
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .shapes[0]
            .paths[0],
        before
    );
}

#[test]
fn scoped_eraser_samples_other_layers_and_validates_all_targets_before_editing() {
    let (mut ed, layer) = editor();
    let Outcome::LayerAdded { layer: guide } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        unreachable!()
    };
    let st = PenStyle {
        size: 6.0,
        ..PenStyle::default()
    };
    path_line(&mut ed, layer, (50.0, 100.0), (250.0, 100.0), st.clone());
    for x in [100.0, 200.0] {
        path_line(&mut ed, guide, (x, 50.0), (x, 150.0), st.clone());
    }
    let cmd = |scope, intersection_source| Command::ErasePenLayers {
        layer,
        points: vec![[150.0, 100.0]],
        radius: 5.0,
        extent: EraseExtent::Intersection,
        scopes: PenEraseScopes {
            scope,
            intersection_source,
            layers: Vec::new(),
        },
    };
    let ink = ed.document().layer(layer).unwrap().linework.clone();
    for source in [Some(PenLayerScope::Group), Some(PenLayerScope::All)] {
        let bytes = serde_json::to_vec(&cmd(PenLayerScope::Current, source)).unwrap();
        ed.apply(serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert!(alpha(&ed, layer, 70, 100) > 0.9);
        assert_eq!(alpha(&ed, layer, 150, 100), 0.0);
        assert!(alpha(&ed, layer, 230, 100) > 0.9);
        ed.undo().unwrap();
        assert_eq!(ed.document().layer(layer).unwrap().linework, ink);
    }
    ed.apply(cmd(PenLayerScope::Current, None)).unwrap();
    assert_eq!(
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_count(),
        0
    );
    ed.undo().unwrap();
    ed.apply(cmd(PenLayerScope::Group, None)).unwrap();
    assert!(alpha(&ed, layer, 70, 100) > 0.9);
    ed.undo().unwrap();
    ed.apply(
        serde_json::from_value(serde_json::json!({
            "op":"set_layer", "layer":guide, "locks":{"paint":true}
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(ed.apply(cmd(PenLayerScope::All, None)).is_err());
    assert_eq!(ed.document().layer(layer).unwrap().linework, ink);
    ed.apply(cmd(PenLayerScope::Current, Some(PenLayerScope::All)))
        .unwrap();
    assert!(alpha(&ed, layer, 70, 100) > 0.9);
}

#[test]
fn pen_layers_move_flip_and_follow_the_canvas() {
    let (mut ed, layer) = editor();
    path_line(
        &mut ed,
        layer,
        (20.0, 30.0),
        (120.0, 30.0),
        PenStyle::default(),
    );
    ed.apply(Command::MovePixels {
        layer,
        dx: 10,
        dy: 40,
    })
    .unwrap();
    assert!(alpha(&ed, layer, 70, 70) > 0.9 && alpha(&ed, layer, 70, 30) == 0.0);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert!((w.paths()[0].nodes[0].y - 70.0).abs() < 1e-9);
    ed.apply(Command::FlipLayer {
        layer,
        horizontal: false,
    })
    .unwrap();
    // flipped about the canvas middle (height 200): y 70 → 130
    assert!(alpha(&ed, layer, 70, 130) > 0.9);
    ed.apply(Command::RotateCanvas90 { clockwise: true })
        .unwrap();
    // (x, y) → (h − y, x): (70, 130) → (70, 70) on a 200 × 300 canvas
    assert_eq!(ed.document().width, 200);
    assert!(alpha(&ed, layer, 70, 70) > 0.9, "lines follow the canvas");
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert!((w.paths()[0].nodes[0].x - 70.0).abs() < 1e-6);
    ed.apply(Command::ResampleCanvas {
        width: 400,
        height: 600,
        mode: crate::resample::Mode::default(),
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert!((w.paths()[0].nodes[0].x - 140.0).abs() < 1e-6);
    assert!(
        (w.paths()[0].size.unwrap() - 6.0).abs() < 1e-4,
        "width doubles"
    );
    for _ in 0..4 {
        ed.undo().unwrap();
    }
    assert!(alpha(&ed, layer, 70, 30) > 0.9);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert!((w.paths()[0].nodes[0].y - 30.0).abs() < 1e-9);
}

#[test]
fn density_follows_the_second_pressure() {
    let (mut ed, layer) = editor();
    let mut nodes = vec![PenNode::at(20.0, 50.0), PenNode::at(280.0, 50.0)];
    nodes[1].pressure = 0.3;
    let style = PenStyle {
        size: 20.0,
        min_size: 1.0,
        min_density: 0.0,
        ..PenStyle::default()
    };
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: nodes.clone(),
        closed: false,
        style: style.clone(),
        curve: PenCurve::Normal,
    })
    .unwrap();
    let light = alpha(&ed, layer, 270, 50);
    let full = alpha(&ed, layer, 30, 50);
    assert!(full > 0.95 && light < 0.6, "full {full}, light end {light}");
    // without density pressure the end is as dark
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: nodes
            .iter()
            .map(|n| PenNode {
                y: n.y + 60.0,
                ..n.clone()
            })
            .collect(),
        closed: false,
        style: PenStyle {
            min_density: 1.0,
            ..style
        },
        curve: PenCurve::Normal,
    })
    .unwrap();
    assert!(alpha(&ed, layer, 270, 110) > 0.95);
}

#[test]
fn binary_lines_have_no_soft_edge_and_ver1_curves_are_kept() {
    let (mut ed, layer) = editor();
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: vec![
            PenNode::at(20.0, 20.0),
            PenNode::at(150.0, 120.0),
            PenNode::at(280.0, 40.0),
        ],
        closed: false,
        style: PenStyle {
            size: 7.0,
            binary: true,
            ..PenStyle::default()
        },
        curve: PenCurve::Ver1,
    })
    .unwrap();
    let l = ed.document().layer(layer).unwrap();
    let mut full = 0;
    for t in l.tiles.values() {
        for p in t.raw() {
            assert!(
                p[3] == 0 || p[3] == crate::tile::ONE,
                "partial alpha {}",
                p[3]
            );
            full += usize::from(p[3] != 0);
        }
    }
    assert!(full > 500);
    let w = l.linework.clone().unwrap();
    assert_eq!(w.shapes[0].paths[0].curve, CurveType::Ver1);
    let Style::Ink(st) = &w.shapes[0].style else {
        panic!()
    };
    assert!(is_binary(st));
    assert_eq!(
        st.inko_tail,
        [100, 0],
        "written as SAI 2024 writes a new line"
    );
    // 修改线 can take the binary look away
    let id = w.shapes[0].paths[0].id;
    ed.apply(Command::SetPenStyle {
        layer,
        paths: vec![id],
        color: None,
        size: None,
        density: Some(0.5),
        hardness: Some(2),
        binary: Some(false),
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let Style::Ink(st) = &w.shapes[0].style else {
        panic!()
    };
    assert!(!is_binary(st) && st.density == 0.5 && st.hardness == 2);
}

#[test]
fn a_paper_on_a_pen_layer_redraws_and_undoes() {
    let (mut ed, layer) = editor();
    path_line(
        &mut ed,
        layer,
        (20.0, 30.0),
        (120.0, 30.0),
        PenStyle::default(),
    );
    let before = alpha(&ed, layer, 70, 30);
    ed.apply(Command::SetPaper {
        layer,
        paper: Some(crate::layer::PaperTexture {
            name: "no such paper".into(),
            strength: 100,
            scale: 100,
            flag: 1,
        }),
    })
    .unwrap();
    // the texture is not found here: the line stays as it was
    assert_eq!(alpha(&ed, layer, 70, 30), before);
    ed.undo().unwrap();
    assert!(ed.document().layer(layer).unwrap().props.paper.is_none());
}

#[test]
fn erasing_across_a_line_with_a_segment_cuts_only_there() {
    let (mut ed, layer) = editor();
    path_line(
        &mut ed,
        layer,
        (50.0, 100.0),
        (250.0, 100.0),
        PenStyle::default(),
    );
    ed.apply(Command::ErasePenLines {
        layer,
        points: vec![[150.0, 83.3], [150.0, 100.0]],
        radius: 10.0,
        extent: EraseExtent::Touched,
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert_eq!(w.path_count(), 2);
}

#[test]
fn erasing_in_steps_like_a_drag() {
    let (mut ed, layer) = editor();
    line(&mut ed, layer, 100.0, Color::BLACK);
    let mut last = [150.0, 50.0];
    for k in 0..=6 {
        let p = [150.0, 50.0 + k as f64 * 100.0 / 6.0];
        ed.apply_merging(
            Command::ErasePenLines {
                layer,
                points: vec![last, p],
                radius: 10.0,
                extent: EraseExtent::Touched,
            },
            7,
        )
        .unwrap();
        last = p;
        let n = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_count();
        assert!(n >= 1, "step {k}");
    }
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert_eq!(w.path_count(), 2);
}

#[test]
fn erasing_like_the_window_test() {
    let mut ed = Editor::new(Document::new(1024, 768, None).unwrap());
    let Ok(Outcome::LayerAdded { layer }) = ed.apply(Command::AddPenLayer {
        name: None,
        above: None,
        parent: None,
    }) else {
        panic!()
    };
    let points = (0..=16)
        .map(|i| StrokePoint {
            x: 200.0 + i as f32 * 25.0,
            y: 300.0,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect();
    ed.apply(Command::PenStroke {
        symmetry: None,
        layer,
        points,
        style: PenStyle {
            size: 6.0,
            ..PenStyle::default()
        },
        tolerance: 1.0,
        pressure_points: true,
        curve: PenCurve::Normal,
        trim_hooks: true,
    })
    .unwrap();
    let mut last = [400.0, 250.0];
    for k in 0..=6 {
        let p = [400.0, 250.0 + k as f64 * 100.0 / 6.0];
        ed.apply_merging(
            Command::ErasePenLines {
                layer,
                points: vec![last, p],
                radius: 10.0,
                extent: EraseExtent::Touched,
            },
            7,
        )
        .unwrap();
        last = p;
        let n = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_count();
        assert_eq!(n, if k < 3 { 1 } else { 2 }, "step {k}");
    }
}

/// A drag merged into one undo step (moving a line far over several
/// tiles) undoes completely: every tile it went through is put back.
#[test]
fn a_merged_drag_undoes_every_tile() {
    let mut ed = Editor::new(Document::new(1200, 900, None).unwrap());
    let Ok(Outcome::LayerAdded { layer }) = ed.apply(Command::AddPenLayer {
        name: None,
        above: None,
        parent: None,
    }) else {
        panic!()
    };
    let path = path_line(
        &mut ed,
        layer,
        (20.0, 20.0),
        (60.0, 20.0),
        PenStyle::default(),
    );
    let before: Vec<_> = {
        let l = ed.document().layer(layer).unwrap();
        let mut v: Vec<_> = l
            .tiles
            .iter()
            .map(|(k, t)| (*k, t.raw().to_vec()))
            .collect();
        v.sort_by_key(|x| x.0);
        v
    };
    for k in 1..=8 {
        ed.apply_merging(
            Command::MovePenPaths {
                layer,
                paths: vec![path],
                dx: 120.0,
                dy: 90.0 * f64::from(k % 3),
            },
            42,
        )
        .unwrap();
    }
    ed.undo().unwrap();
    let l = ed.document().layer(layer).unwrap();
    let mut after: Vec<_> = l
        .tiles
        .iter()
        .map(|(k, t)| (*k, t.raw().to_vec()))
        .collect();
    after.sort_by_key(|x| x.0);
    assert_eq!(before, after);
}

/// Lines drawn one by one on top (the fast path) show exactly what drawing
/// the whole layer again shows, also where they cross.
#[test]
fn lines_drawn_on_top_match_a_full_redraw() {
    let (mut ed, layer) = editor();
    for i in 0..12 {
        let t = f64::from(i);
        let style = PenStyle {
            size: 4.0 + t as f32,
            color: Color([(i * 20) as u8, 80, 200 - (i * 10) as u8]),
            hardness: (i % 5) as u8,
            ..PenStyle::default()
        };
        path_line(
            &mut ed,
            layer,
            (10.0 + t * 20.0, 10.0),
            (280.0 - t * 15.0, 190.0),
            style,
        );
    }
    let l = ed.document().layer(layer).unwrap();
    let full = l.linework.clone().unwrap().render((300, 200), None, None);
    assert_eq!(full.len(), l.tiles.len());
    for (k, t) in &full {
        assert_eq!(t.raw(), l.tiles[k].raw(), "tile {k:?}");
    }
}

#[test]
fn shape_layers_take_figures_that_move_recolor_and_go() {
    let mut ed = Editor::new(Document::new(300, 200, None).unwrap());
    let Ok(Outcome::LayerAdded { layer }) = ed.apply(Command::AddShapeLayer {
        name: None,
        above: None,
        parent: None,
    }) else {
        panic!()
    };
    assert!(
        ed.document()
            .layer(layer)
            .unwrap()
            .props
            .name
            .starts_with("形状")
    );
    let fig = |ed: &mut Editor, kind, rect| match ed.apply(Command::AddFigure {
        layer,
        kind,
        rect,
        color: Color([0, 0, 255]),
        symmetry: None,
    }) {
        Ok(Outcome::PathAdded { path, .. }) => path,
        other => panic!("{other:?}"),
    };
    let r = fig(&mut ed, FigureKind::Rectangle, [10.0, 10.0, 60.0, 50.0]);
    let e = fig(&mut ed, FigureKind::Ellipse, [100.0, 20.0, 180.0, 100.0]);
    let t = fig(&mut ed, FigureKind::Triangle, [200.0, 20.0, 280.0, 100.0]);
    let px = |ed: &Editor, x, y| ed.document().layer(layer).unwrap().pixel(x, y);
    assert!(px(&ed, 30, 30)[3] > 0.99 && px(&ed, 30, 30)[2] > 0.99);
    assert!(px(&ed, 140, 60)[3] > 0.99, "ellipse centre");
    assert_eq!(
        px(&ed, 102, 22)[3],
        0.0,
        "outside the ellipse, inside its box"
    );
    assert!(
        px(&ed, 240, 90)[3] > 0.99 && px(&ed, 205, 25)[3] == 0.0,
        "triangle"
    );
    // pens do not go on a shape layer, figures not on a pen layer
    assert!(
        ed.apply(Command::PenPath {
            symmetry: None,
            layer,
            nodes: vec![PenNode::at(0.0, 0.0), PenNode::at(9.0, 9.0)],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Normal,
        })
        .is_err()
    );
    ed.apply(Command::MovePenPaths {
        layer,
        paths: vec![r],
        dx: 0.0,
        dy: 100.0,
    })
    .unwrap();
    assert!(px(&ed, 30, 130)[3] > 0.99 && px(&ed, 30, 30)[3] == 0.0);
    ed.apply(Command::SetPenStyle {
        layer,
        paths: vec![e],
        color: Some(Color([255, 0, 0])),
        size: None,
        density: None,
        hardness: None,
        binary: None,
    })
    .unwrap();
    assert!(px(&ed, 140, 60)[0] > 0.99 && px(&ed, 140, 60)[2] < 0.01);
    ed.apply(Command::DeletePenPaths {
        layer,
        paths: vec![t],
    })
    .unwrap();
    assert_eq!(px(&ed, 240, 90)[3], 0.0);
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let back = Linework::from_file(&w.to_file(), LineworkKind::Shape).unwrap();
    assert_eq!(*w, back);
}

#[test]
fn bezier_nodes_preserve_absolute_handles_and_curve_type() {
    let mut path = figure_path(FigureKind::Ellipse, [20.0, 30.0, 100.0, 90.0], 1);
    let original = path.clone();
    let mut nodes = pen_nodes(&path);
    assert!(
        nodes
            .iter()
            .all(|n| n.handle_in.is_some() && n.handle_out.is_some())
    );
    set_nodes(&mut path, &nodes);
    assert_eq!(path.curve, original.curve);
    for (a, b) in path.points.iter().zip(&original.points) {
        for (ha, hb) in [(a.handle_in, b.handle_in), (a.handle_out, b.handle_out)] {
            assert!((ha[0] - hb[0]).hypot(ha[1] - hb[1]) < 1e-12);
        }
    }
    // Exactly representable edits make equality meaningful across canvas/local
    // coordinates and JSON, unlike the ellipse's irrational handle lengths.
    for n in &mut nodes {
        for h in [&mut n.handle_in, &mut n.handle_out].into_iter().flatten() {
            *h = h.map(|v| (v * 4.0).round() / 4.0);
        }
    }
    nodes[1].handle_in = Some([12.0, 34.0]);
    set_nodes(&mut path, &nodes);
    assert_eq!(path.curve, CurveType::Bezier);
    assert_eq!(pen_nodes(&path), nodes);
    let json = serde_json::to_string(&nodes).unwrap();
    assert_eq!(serde_json::from_str::<Vec<PenNode>>(&json).unwrap(), nodes);
    for n in &mut nodes {
        n.handle_in = None;
        n.handle_out = None;
    }
    set_nodes(&mut path, &nodes);
    assert_eq!(path.curve, CurveType::Normal);
    assert!(!serde_json::to_string(&nodes).unwrap().contains("handle_in"));
}

#[test]
fn bezier_stroke_command_keeps_fitted_handles() {
    let (mut ed, layer) = editor();
    let points = (0..=100)
        .map(|i| StrokePoint {
            x: 30.0 + i as f32 * 2.0,
            y: 80.0 + 40.0 * (i as f32 / 16.0).sin(),
            pressure: 1.0,
            tip_angle: None,
        })
        .collect();
    ed.apply(Command::PenStroke {
        symmetry: None,
        layer,
        points,
        style: PenStyle::default(),
        tolerance: 1.0,
        pressure_points: true,
        curve: PenCurve::Bezier,
        trim_hooks: false,
    })
    .unwrap();
    let w = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    let p = &w.shapes[0].paths[0];
    assert_eq!(p.curve, CurveType::Bezier);
    assert!(
        pen_nodes(p)
            .iter()
            .all(|n| n.handle_in.is_some() && n.handle_out.is_some())
    );
}

#[test]
fn pen_path_rejects_invalid_handles_without_changing_document() {
    let (mut ed, layer) = editor();
    for bad in [f64::NAN, f64::INFINITY, 1e8] {
        let mut n = PenNode::at(30.0, 40.0);
        n.handle_out = Some([bad, 40.0]);
        assert!(
            ed.apply(Command::PenPath {
                symmetry: None,
                layer,
                nodes: vec![n],
                closed: false,
                style: PenStyle::default(),
                curve: PenCurve::Bezier
            })
            .is_err()
        );
        assert_eq!(
            ed.document()
                .layer(layer)
                .unwrap()
                .linework
                .as_ref()
                .unwrap()
                .path_count(),
            0
        );
    }
}

// Original renderer kept for byte-for-byte comparisons, including the scratch tile budget.
impl Linework {
    fn reference_shape_tiles(shape: &Shape) -> HashSet<TileKey> {
        let mut out = HashSet::new();
        if let Some(b) = Self::shape_bounds(shape) {
            let clamp = |v: f64| v.clamp(-1e7, 1e7) as i32;
            let (a, z) = (
                tile_key(clamp(b[0].floor()), clamp(b[1].floor())),
                tile_key(clamp(b[2].ceil()), clamp(b[3].ceil())),
            );
            for ty in a.1..=z.1 {
                for tx in a.0..=z.0 {
                    out.insert((tx, ty));
                }
            }
        }
        out
    }

    fn reference_render_with_tile_limit(
        &self,
        size: (u32, u32),
        only: Option<&HashSet<TileKey>>,
        paper: Option<&PaperTexture>,
        max_tiles: usize,
    ) -> Option<HashMap<TileKey, Tile>> {
        let mut scratch = Layer::new(0, "");
        scratch.props.paper = paper.filter(|p| p.flag != 0 && p.strength > 0).cloned();
        for s in &self.shapes {
            if let Some(only) = only
                && Self::reference_shape_tiles(s).is_disjoint(only)
            {
                continue;
            }
            match &s.style {
                Style::Ink(st) => {
                    for p in &s.paths {
                        if !reference_draw_line(&mut scratch, st, p, size, max_tiles) {
                            return None;
                        }
                    }
                }
                Style::Fill { color, .. } => {
                    draw_fill(&mut scratch, s, color, size);
                    if scratch.tiles.len() > max_tiles {
                        return None;
                    }
                }
            }
        }
        let mut tiles = scratch.tiles;
        tiles.retain(|k, t| only.is_none_or(|o| o.contains(k)) && !t.is_empty());
        Some(tiles)
    }
}

fn reference_draw_line(
    scratch: &mut Layer,
    st: &InkStyle,
    p: &Path,
    size: (u32, u32),
    max_tiles: usize,
) -> bool {
    let nodes = abs_nodes(p);
    if nodes.is_empty() {
        return true;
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
    let mut brush = line_brush(st, scratch.props.paper.as_ref());
    // The brush engine takes normalized pressure. Reserve room for linework's
    // 500% width range without changing the absolute width at other knots.
    let base_size = brush.size;
    brush.size = path_brush_size(base_size, p);
    let width_scale = f64::from(base_size) / f64::from(brush.size);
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

#[test]
fn seeded_pen_layers_match_reference_pixels_and_limits() {
    let mut seed = 0x8dd3_7192u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / (f64::from(u32::MAX) + 1.0)
    };
    for case in 0..320 {
        let size = match case % 8 {
            0 => (1, 1),
            1 => (17, 31),
            2 => (255, 257),
            3 => (256, 256),
            4 => (257, 259),
            5 => (4000, 3000),
            6 => (crate::document::MAX_SIDE, crate::document::MAX_SIDE),
            _ => (513, 511),
        };
        let center = match case % 6 {
            0 => [0.0, 0.0],
            1 => [-45.5, -30.0],
            2 => [f64::from(size.0), f64::from(size.1)],
            3 => [255.75, 256.125],
            4 => [f64::from(size.0) - 13.0, 0.25],
            _ => [
                f64::from(size.0.min(512)) * random(),
                f64::from(size.1.min(512)) * random(),
            ],
        };
        let mut work = Linework::new(LineworkKind::Ink);
        for j in 0..4 {
            let mut path = Path {
                id: j + 1,
                next_in_layer: 0,
                offset: [0.0; 2],
                curve: if (case + j) % 3 == 0 {
                    CurveType::Ver1
                } else {
                    CurveType::Normal
                },
                closed: (case + j) % 7 == 0,
                rest: [0; 2],
                points: Vec::new(),
            };
            let count = 2 + (case + j) % 4;
            let mut nodes = Vec::new();
            let constant = j < 2;
            let weight = [0.0, 0.05, 0.4, 1.0, 2.0, 5.0][(case + j) as usize % 6];
            for i in 0..count {
                let mut node = PenNode::at(
                    center[0] + (random() - 0.5) * 32.0,
                    center[1] + (random() - 0.5) * 32.0,
                );
                if i == 1 {
                    node.x = center[0];
                    node.y = center[1];
                }
                if (case + j) % 3 == 1 {
                    node.handle_out = Some([node.x + 10.0 * random(), node.y - 12.0]);
                }
                node.sharp = i % 2 == 0;
                node.pressure = if constant {
                    weight
                } else {
                    (5.0 * random()) as f32
                };
                node.density_pressure = Some(random() as f32);
                if !constant {
                    node.pressure_points.push(PressureMark {
                        id: None,
                        at: random(),
                        pressure: (5.0 * random()) as f32,
                        density_pressure: Some(random() as f32),
                    });
                }
                nodes.push(node);
            }
            set_nodes(&mut path, &nodes);
            let mut ink = PenStyle {
                size: if case % 32 == 0 {
                    MAX_SIZE
                } else if (case + j) % 9 == 0 {
                    0.1
                } else {
                    (0.1 + 22.0 * random()) as f32
                },
                color: Color(std::array::from_fn(|_| (256.0 * random()) as u8)),
                density: match (case + j) % 8 {
                    0 => 0.0,
                    1 => 0.00001,
                    2 => 1.0,
                    _ => random() as f32,
                },
                min_density: if constant { 1.0 } else { random() as f32 },
                hardness: ((case + j) % 5) as u8,
                binary: j == 3 && case % 2 == 0,
                ..PenStyle::default()
            }
            .ink();
            let [r, g, b, _] = model::color_to_rgba8(&ink.color);
            ink.color =
                model::color_from_rgba8([r, g, b, [0, 1, 127, 254, 255][(case + j) as usize % 5]]);
            ink.params[2] = random() as f32;
            ink.amplify = random() as f32;
            if j == 3 && case % 5 == 0 {
                ink.symmetry = Some(LineSymmetry {
                    center,
                    angle: 0.42,
                    count: 2,
                    mirror: 1,
                    reserved: [0; 3],
                });
            }
            work.shapes.push(Shape {
                id: j + 1,
                next: 0,
                style: Style::Ink(ink),
                paths: vec![path],
            });
        }
        let paper = PaperTexture {
            name: String::new(),
            strength: 50,
            scale: 100,
            flag: 1,
        };
        let paper = (case % 11 == 0).then_some(&paper);
        let k = tile_key(center[0].floor() as i32, center[1].floor() as i32);
        let keys = HashSet::from([k, (k.0 - 1, k.1 + 1)]);
        let empty = HashSet::new();
        for (only, limit) in [
            (None, usize::MAX),
            (None, (case % 6) as usize),
            (Some(&keys), (case % 5) as usize),
            (Some(&empty), 0),
        ] {
            let expected = work.reference_render_with_tile_limit(size, only, paper, limit);
            let actual = work.render_with_tile_limit(size, only, paper, limit);
            assert_eq!(
                actual, expected,
                "case {case}, only {only:?}, limit {limit}"
            );
        }
    }
}

#[test]
fn exact_tile_limit_counts_hits_before_filtering_and_pruning() {
    let mut path = figure_path(FigureKind::Triangle, [0.0; 4], 1);
    path.closed = false;
    set_nodes(
        &mut path,
        &[PenNode::at(245.0, 12.0), PenNode::at(267.0, 12.0)],
    );
    let mut shape = Shape {
        id: 1,
        next: 0,
        style: Style::Ink(PenStyle::default().ink()),
        paths: vec![path],
    };
    // Repainting the same two tiles does not consume the budget again.
    let only = HashSet::from([(0, 0)]);
    for density in [1.0, 0.00001] {
        let Style::Ink(ink) = &mut shape.style else {
            unreachable!()
        };
        ink.density = density;
        ink.size = if density == 1.0 { 3.0 } else { 0.1 };
        let work = Linework {
            kind: LineworkKind::Ink,
            shapes: vec![shape.clone(), shape.clone()],
        };
        for budget in [0, 1, 2, 3, usize::MAX] {
            let expected =
                work.reference_render_with_tile_limit((512, 32), Some(&only), None, budget);
            assert_eq!(expected.is_some(), budget >= 2);
            if let Some(ref tiles) = expected {
                assert_eq!(tiles.len(), usize::from(density == 1.0));
            }
            assert_eq!(
                work.render_with_tile_limit((512, 32), Some(&only), None, budget),
                expected
            );
        }
    }
}

#[test]
fn parallel_batches_match_reference_stacking() {
    let size = (513, 510);
    let mut state = 0x2992_bcadu32;
    let mut jitter = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(state >> 16) / 4096.0 - 8.0
    };
    let mut work = Linework::new(LineworkKind::Ink);
    for id in 1..=131 {
        let mut path = figure_path(FigureKind::Rectangle, [0.0; 4], id);
        path.closed = false;
        path.curve = if id % 3 == 0 {
            CurveType::Ver1
        } else {
            CurveType::Normal
        };
        let center = [255.75, 255.25];
        let mut nodes = vec![
            PenNode::at(center[0] - 12.0 + jitter(), center[1] + jitter()),
            PenNode::at(center[0], center[1]),
            PenNode::at(center[0] + 12.0 + jitter(), center[1] + jitter()),
        ];
        nodes[0].pressure = 0.25;
        if id % 17 == 0 {
            // Long diagonals take the sparse path among the compact strokes.
            nodes[0] = PenNode::at(-2.0, -3.0);
            nodes[2] = PenNode::at(514.0, 515.0);
        }
        if id == 73 {
            nodes.truncate(1);
        }
        set_nodes(&mut path, &nodes);
        let ink = PenStyle {
            size: if id == 73 {
                MAX_SIZE
            } else {
                4.0 + jitter().abs() as f32
            },
            density: 0.08 + (id % 10) as f32 / 24.0,
            color: Color([(id * 71) as u8, (id * 97) as u8, (id * 47) as u8]),
            hardness: (id % 5) as u8,
            binary: id % 13 == 0,
            ..PenStyle::default()
        }
        .ink();
        let mut paths = vec![path];
        if id % 31 == 0 {
            paths.push(paths[0].clone());
        }
        work.shapes.push(Shape {
            id,
            next: 0,
            style: Style::Ink(ink),
            paths,
        });
        if matches!(id, 63 | 64 | 65 | 127 | 128 | 129 | 131) {
            for limit in [6, usize::MAX] {
                assert_eq!(
                    work.render_with_tile_limit(size, None, None, limit),
                    work.reference_render_with_tile_limit(size, None, None, limit),
                    "shapes {id}, limit {limit}"
                );
            }
        }
    }
}
