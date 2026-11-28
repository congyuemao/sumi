use super::*;
use crate::persgrid::PerspectiveGrid;
use serde_json::json;

fn command(v: serde_json::Value) -> Command {
    serde_json::from_value(v).unwrap()
}
fn add(ed: &mut Editor) -> LayerId {
    let Outcome::LayerAdded { layer } = ed
        .apply(command(json!({"op":"add_grid_layer","points":3})))
        .unwrap()
    else {
        panic!()
    };
    layer
}
fn grid(ed: &Editor, id: LayerId) -> PerspectiveGrid {
    ed.document()
        .layer(id)
        .unwrap()
        .grid
        .as_deref()
        .unwrap()
        .clone()
}

#[test]
fn perspective_ruler_activation_spill_and_geometry_undo() {
    let mut ed = Editor::new(Document::new(64, 48, None).unwrap());
    let create = |ed: &mut Editor| match ed
        .apply(command(
            json!({"op":"add_perspective_ruler_layer","points":2}),
        ))
        .unwrap()
    {
        Outcome::LayerAdded { layer } => layer,
        _ => panic!(),
    };
    let grid = add(&mut ed);
    let first = create(&mut ed);
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    let second = create(&mut ed);
    assert!(
        !ed.document().layer(first).unwrap().props.visible
            && ed.document().layer(grid).unwrap().props.visible
    );
    let original = ed.document().layer(second).unwrap().pers.clone().unwrap();
    for dx in [1., 3.] {
        ed.apply_merging(
            Command::SetPerspectiveRuler {
                layer: second,
                ruler: original.translated([dx, 4.], false),
            },
            17,
        )
        .unwrap();
    }
    ed.undo().unwrap();
    assert_eq!(
        ed.document().layer(second).unwrap().pers.as_ref(),
        Some(&original)
    );
    ed.redo().unwrap();
    ed.apply(Command::DeleteLayer { layer: second }).unwrap();
    ed.undo().unwrap();
    assert_eq!(
        ed.document().layer(second).unwrap().pers.as_deref(),
        Some(&original.translated([3., 4.], false))
    );
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert!(ed.document().layer(first).unwrap().props.visible);
    assert!(ed.apply(Command::RasterizeLayer { layer: first }).is_err());
    assert!(
        ed.apply(Command::MergeDown {
            layer: first,
            keep_upper: false
        })
        .is_err()
    );
}

#[test]
fn perspective_ruler_geometry_and_option_locks_are_independent() {
    let mut ed = Editor::new(Document::new(80, 60, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(command(
            json!({"op":"add_perspective_ruler_layer","points":3}),
        ))
        .unwrap()
    else {
        panic!()
    };
    let mut r = ed
        .document()
        .layer(layer)
        .unwrap()
        .pers
        .as_deref()
        .unwrap()
        .clone();
    ed.apply(command(
        json!({"op":"set_layer","layer":layer,"locks":{"position":true}}),
    ))
    .unwrap();
    r.detect = [3, 0];
    ed.apply(Command::SetPerspectiveRuler {
        layer,
        ruler: r.clone(),
    })
    .unwrap();
    assert!(
        ed.apply(Command::SetPerspectiveRuler {
            layer,
            ruler: r.translated([4., 0.], false)
        })
        .is_err()
    );
    ed.apply(command(
        json!({"op":"set_layer","layer":layer,"locks":{"paint":true}}),
    ))
    .unwrap();
    r.fixed[0] = true;
    assert!(
        ed.apply(Command::SetPerspectiveRuler { layer, ruler: r })
            .is_err()
    );
}

#[test]
fn symmetry_ruler_activation_transforms_and_spilled_history() {
    let mut ed = Editor::new(Document::new(61, 43, None).unwrap());
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    let add = |ed: &mut Editor| {
        let Outcome::LayerAdded { layer } = ed
            .apply(command(json!({"op":"add_symmetry_ruler_layer"})))
            .unwrap()
        else {
            panic!()
        };
        layer
    };
    let first = add(&mut ed);
    let second = add(&mut ed);
    assert_eq!(ed.document().active_symmetry_ruler().unwrap().id, second);
    assert!(!ed.document().layer(first).unwrap().props.visible);
    ed.apply(command(
        json!({"op":"set_layer","layer":first,"visible":true}),
    ))
    .unwrap();
    assert_eq!(ed.document().active_symmetry_ruler().unwrap().id, first);
    assert!(!ed.document().layer(second).unwrap().props.visible);
    let mut r = ed
        .document()
        .layer(first)
        .unwrap()
        .symm
        .as_deref()
        .unwrap()
        .clone();
    r.center = [11.5, 9.5];
    r.angle = 0.4;
    r.divisions = 4;
    ed.apply(Command::SetSymmetryRuler {
        layer: first,
        ruler: r.clone(),
    })
    .unwrap();
    ed.apply(command(
        json!({"op":"set_layer","layer":first,"locks":{"position":true}}),
    ))
    .unwrap();
    let mut moved = r.clone();
    moved.center[0] += 1.;
    assert!(
        ed.apply(Command::SetSymmetryRuler {
            layer: first,
            ruler: moved
        })
        .is_err()
    );
    r.mirror = false;
    ed.apply(Command::SetSymmetryRuler {
        layer: first,
        ruler: r.clone(),
    })
    .unwrap();
    ed.apply(command(json!({"op":"flip_canvas","horizontal":true})))
        .unwrap();
    assert_eq!(
        ed.document()
            .layer(first)
            .unwrap()
            .symm
            .as_ref()
            .unwrap()
            .center,
        [49.5, 9.5]
    );
    ed.undo().unwrap();
    ed.apply(Command::DeleteLayer { layer: first }).unwrap();
    assert!(ed.document().active_symmetry_ruler().is_none());
    ed.undo().unwrap();
    assert_eq!(
        ed.document()
            .active_symmetry_ruler()
            .unwrap()
            .symm
            .as_deref(),
        Some(&r)
    );
    ed.redo().unwrap();
    assert!(ed.document().active_symmetry_ruler().is_none());
}

#[test]
fn materialize_selected_figures_preserves_unselected_figures_and_round_trips_undo() {
    let mut ed = Editor::new(Document::new(64, 48, None).unwrap());
    let Outcome::LayerAdded { layer } = ed.apply(command(json!({"op":"add_shape_layer"}))).unwrap()
    else {
        panic!()
    };
    let mut add = |rect| {
        let Outcome::PathAdded { path, .. } = ed
            .apply(command(
                json!({"op":"add_figure", "layer":layer,"rect":rect,
            "symmetry":{"kind":"line","center":[32.,24.],"angle":std::f32::consts::FRAC_PI_2}}),
            ))
            .unwrap()
        else {
            panic!()
        };
        path
    };
    let selected = add([5., 8., 11., 16.]);
    let other = add([6., 22., 14., 28.]);
    let before = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    assert!(
        ed.apply(Command::MaterializeSymmetry {
            layer,
            paths: vec![selected, u32::MAX]
        })
        .is_err()
    );
    assert_eq!(
        ed.document().layer(layer).unwrap().linework.as_ref(),
        Some(&before)
    );
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    ed.apply(Command::MaterializeSymmetry {
        layer,
        paths: vec![selected, selected],
    })
    .unwrap();
    let l = ed.document().layer(layer).unwrap();
    let after = l.linework.clone().unwrap();
    assert_eq!(after.shapes.len(), 3);
    assert!(!after.can_materialize_path(selected) && after.can_materialize_path(other));
    let copy = &after.shapes[1];
    assert!(copy.id != before.shapes[0].id && copy.id != before.shapes[1].id);
    assert!(![selected, other].contains(&copy.paths[0].id));
    assert!(!after.can_materialize_path(copy.paths[0].id));
    assert!(l.pixel(8, 12)[3] > 0.99 && l.pixel(56, 12)[3] > 0.99);
    ed.undo().unwrap();
    assert_eq!(
        ed.document().layer(layer).unwrap().linework.as_ref(),
        Some(&before)
    );
    ed.redo().unwrap();
    assert_eq!(
        ed.document().layer(layer).unwrap().linework.as_ref(),
        Some(&after)
    );
}

#[test]
fn grid_commands_merge_undo_redo_and_spill() {
    let mut ed = Editor::new(Document::new(64, 48, None).unwrap());
    let pixels = ed.document().render_rgba8();
    let id = add(&mut ed);
    let original = grid(&ed, id);
    assert!(!ed.document().layer(id).unwrap().is_raster());
    assert!(ed.document().layer(id).unwrap().tiles.is_empty());
    assert_eq!(
        ed.document().layer_infos()[1].vector,
        Some(crate::VectorKind::PerspectiveGrid)
    );
    assert_eq!(
        ed.document().layer_infos()[1]
            .grid
            .as_ref()
            .unwrap()
            .corners,
        original.corners
    );
    ed.undo().unwrap();
    assert!(ed.document().layer(id).is_err());
    ed.redo().unwrap();
    for dx in [1.0, 2.0, 3.0] {
        let cmd = Command::SetGrid {
            layer: id,
            grid: original.translated(dx, 0.0).unwrap(),
        };
        let cmd = serde_json::from_slice(&serde_json::to_vec(&cmd).unwrap()).unwrap();
        ed.apply_merging(cmd, 42).unwrap();
    }
    ed.undo().unwrap();
    assert_eq!(grid(&ed, id), original);
    ed.redo().unwrap();
    assert_eq!(grid(&ed, id).offset, [3.0, 0.0]);
    assert_eq!(ed.document().render_rgba8(), pixels);
    for g in [None, Some(Arc::new(original.clone()))] {
        let bytes = spill::encode(&Revert::Grid {
            layer: id,
            grid: g.clone(),
        })
        .unwrap();
        assert_eq!(bytes[0], 13);
        let Revert::Grid { layer, grid } = spill::decode(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(layer, id);
        assert_eq!(grid, g);
    }
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    ed.apply(Command::DeleteLayer { layer: id }).unwrap();
    let other = add(&mut ed);
    ed.undo().unwrap();
    assert!(ed.document().layer(other).is_err());
    ed.undo().unwrap();
    assert_eq!(grid(&ed, id).offset, [3.0, 0.0]);
    ed.undo().unwrap();
    assert_eq!(grid(&ed, id), original);
    ed.redo().unwrap();
    assert_eq!(grid(&ed, id).offset, [3.0, 0.0]);
}

#[test]
fn grid_invalid_edits_and_pixel_operations_change_nothing() {
    let mut ed = Editor::new(Document::new(64, 48, None).unwrap());
    assert!(
        ed.apply(command(json!({"op":"add_grid_layer","points":1})))
            .is_err()
    );
    assert!(!ed.can_undo());
    let id = add(&mut ed);
    let g = grid(&ed, id);
    let state = ed.state_id();
    let mut invalid = vec![g.clone(); 5];
    invalid[0].points = 1;
    invalid[1].angle = f64::NAN;
    invalid[2].divisions[0] = 0;
    invalid[3].corners[1] = g.corners[0];
    invalid[4].corners.swap(1, 2);
    for grid in invalid {
        assert!(ed.apply(Command::SetGrid { layer: id, grid }).is_err());
    }
    for v in [
        json!({"op":"stroke","layer":id,"points":[{"x":4,"y":4}]}),
        json!({"op":"fill","layer":id,"color":"#ffffff"}),
        json!({"op":"gaussian_blur","layer":id,"radius":2}),
        json!({"op":"move_pixels","layer":id,"dx":2,"dy":3}),
        json!({"op":"transform_layer","layer":id,"translate_x":2}),
        json!({"op":"merge_down","layer":id}),
        json!({"op":"merge_visible"}),
        json!({"op":"flatten"}),
        json!({"op":"rasterize_layer","layer":id}),
    ] {
        assert!(ed.apply(command(v.clone())).is_err(), "{v}");
    }
    assert_eq!(state, ed.state_id());
    assert_eq!(grid(&ed, id), g);
    ed.apply(command(
        json!({"op":"set_layer","layer":id,"locks":{"all":true}}),
    ))
    .unwrap();
    assert!(ed.apply(Command::SetGrid { layer: id, grid: g }).is_err());
}

#[test]
fn grid_copy_move_visibility_folders_delete_and_restore() {
    let mut ed = Editor::new(Document::new(64, 48, None).unwrap());
    let id = add(&mut ed);
    let Outcome::LayerAdded { layer: copy } =
        ed.apply(Command::DuplicateLayer { layer: id }).unwrap()
    else {
        panic!()
    };
    let g = grid(&ed, id);
    assert_eq!(grid(&ed, copy), g);
    ed.apply(Command::SetGrid {
        layer: copy,
        grid: g.translated(3.0, 4.0).unwrap(),
    })
    .unwrap();
    assert_eq!(grid(&ed, id), g);
    ed.apply(command(
        json!({"op":"set_layer","layer":id,"visible":false}),
    ))
    .unwrap();
    assert!(!ed.document().layer(id).unwrap().props.visible);
    let Outcome::LayerAdded { layer: folder } = ed
        .apply(Command::GroupLayers {
            layers: vec![id, copy],
            name: None,
        })
        .unwrap()
    else {
        panic!()
    };
    assert!(ed.apply(Command::MergeFolder { folder }).is_err());
    ed.apply(Command::FlipCanvas { horizontal: true }).unwrap();
    ed.undo().unwrap();
    ed.apply(Command::MoveLayer {
        layer: id,
        parent: None,
        index: 0,
    })
    .unwrap();
    assert_eq!(ed.document().location(id).unwrap().parent, None);
    ed.undo().unwrap();
    assert_eq!(ed.document().location(id).unwrap().parent, Some(folder));
    ed.apply(Command::Ungroup { folder }).unwrap();
    ed.apply(Command::DeleteLayer { layer: id }).unwrap();
    ed.undo().unwrap();
    assert_eq!(grid(&ed, id), g);
}

#[test]
fn legacy_spilled_layer_without_grid_still_decodes() {
    let mut bytes = spill::encode(&Revert::InsertLayer {
        parent: None,
        index: 0,
        layer: Box::new(Layer::new(8, "legacy")),
    })
    .unwrap();
    assert_eq!(bytes[0], 14);
    // The old leaf layout has no grid marker before its two empty block
    // lists and three flag bytes. Everything else is identical.
    let marker = bytes.len() - 12;
    assert_eq!(bytes[marker], 0);
    bytes.remove(marker);
    bytes[0] = 5;
    let Revert::InsertLayer { layer, .. } = spill::decode(&bytes).unwrap() else {
        panic!()
    };
    assert_eq!(layer.id, 8);
    assert_eq!(layer.props.name, "legacy");
    assert!(layer.grid.is_none());
}

#[test]
fn grid_creation_is_atomic_and_uses_the_allocated_id() {
    let mut doc = Document::new(64, 48, None).unwrap();
    doc.layers.push(Layer::new(400, "imported"));
    let mut ed = Editor::new(doc);
    let custom = PerspectiveGrid::new(3, 64, 48)
        .translated(17.0, -5.0)
        .unwrap()
        .with_divisions([2, 9, 11])
        .unwrap();
    let create = |points, grid| Command::AddGridLayer {
        name: None,
        above: None,
        parent: None,
        points,
        grid: Some(Box::new(grid)),
    };
    let state = ed.state_id();
    let next = ed.document().next_id();
    let mut invalid = custom.clone();
    invalid.divisions[0] = 0;
    for cmd in [create(2, custom.clone()), create(3, invalid)] {
        assert!(ed.apply(cmd).is_err());
        assert_eq!(ed.state_id(), state);
        assert_eq!(ed.document().next_id(), next);
        assert_eq!(ed.document().layers.len(), 2);
        assert!(!ed.can_undo());
    }
    let cmd = create(3, custom.clone());
    let cmd = serde_json::from_slice(&serde_json::to_vec(&cmd).unwrap()).unwrap();
    let Outcome::LayerAdded { layer } = ed.apply(cmd).unwrap() else {
        panic!()
    };
    assert!(layer > 400);
    assert_eq!(grid(&ed, layer), custom);
    ed.undo().unwrap();
    assert!(!ed.can_undo());
    assert!(ed.document().layer(layer).is_err());
    ed.redo().unwrap();
    assert_eq!(grid(&ed, layer), custom);
    // Old command logs omit the optional geometry and retain the defaults.
    let legacy = command(json!({"op":"add_grid_layer","points":2}));
    assert!(matches!(legacy, Command::AddGridLayer { grid: None, .. }));
}
