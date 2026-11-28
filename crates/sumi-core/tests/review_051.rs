use sumi_core::linework::geometry::{GeometryEdit, NodeRef};
use sumi_core::linework::{
    EraseExtent, FigureKind, InkStyle, Linework, LineworkKind, PenCurve, PenNode, PenStyle, Shape,
    Style, figure_path,
};
use sumi_core::{Command, Document, Editor, Layer, Outcome};

static ASSET_ROOTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn pen_line(pressure: f32) -> (Editor, u32, u32) {
    let mut ed = Editor::new(Document::new(64, 64, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            parent: None,
            above: None,
        })
        .unwrap()
    else {
        panic!("expected pen layer")
    };
    let nodes = [12., 52.].map(|x| {
        let mut n = PenNode::at(x, 32.);
        n.pressure = pressure;
        n
    });
    let Outcome::PathAdded { path, .. } = ed
        .apply(Command::PenPath {
            layer,
            nodes: nodes.to_vec(),
            closed: false,
            style: PenStyle {
                size: 8.,
                ..Default::default()
            },
            curve: PenCurve::Normal,
            symmetry: None,
        })
        .unwrap()
    else {
        panic!("expected pen path")
    };
    (ed, layer, path)
}

#[test]
fn review_whole_line_eraser_hits_pressure_widened_ink() {
    let (mut ed, layer, _) = pen_line(4.);
    assert!(ed.document().layer(layer).unwrap().pixel(32, 42)[3] > 0.5);
    ed.apply(Command::ErasePenLayers {
        layer,
        points: vec![[32., 42.]],
        radius: 1.,
        extent: EraseExtent::Whole,
        scopes: Default::default(),
    })
    .unwrap();
    let remaining = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap()
        .path_count();
    assert_eq!(remaining, 0, "whole-line eraser missed an inked pixel");
}

#[test]
fn review_move_shape_respects_parent_position_lock() {
    let (ed, layer, path) = pen_line(1.);
    let mut doc = ed.document().clone();
    let pen = doc.layers.pop().unwrap();
    assert_eq!(pen.id, layer);
    let mut folder = Layer::folder(doc.alloc_id(), "locked", vec![pen]);
    folder.props.locks.position = true;
    doc.layers.push(folder);
    let mut ed = Editor::new(doc);
    assert!(
        ed.apply(Command::MovePenPaths {
            layer,
            paths: vec![path],
            dx: 1.,
            dy: 0.
        })
        .is_err()
    );
    let before = ed.document().layer(layer).unwrap().linework.clone();
    let result = ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::MoveShape {
            path,
            delta: [1., 0.],
        },
    });
    assert!(
        result.is_err(),
        "MoveShape moved a path inside a position-locked folder"
    );
    assert_eq!(ed.document().layer(layer).unwrap().linework, before);
}

#[test]
fn translating_all_nodes_uses_position_lock_and_partial_edits_use_paint_lock() {
    let (ed, layer, path) = pen_line(1.);
    let translate = |indices: &[usize]| Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::Transform {
            nodes: indices.iter().map(|&node| NodeRef { path, node }).collect(),
            matrix: [1., 0., 1., 0., 1., 0.],
        },
    };
    for (position, paint) in [(true, false), (false, true)] {
        let mut doc = ed.document().clone();
        let locks = &mut doc.layer_mut(layer).unwrap().props.locks;
        locks.position = position;
        locks.paint = paint;
        let mut ed = Editor::new(doc);
        assert_eq!(ed.apply(translate(&[0, 1])).is_err(), position);
        assert_eq!(ed.apply(translate(&[0])).is_err(), paint);
    }
}

#[test]
fn eraser_tests_local_width_on_a_tapered_path() {
    let (mut ed, layer, path) = pen_line(1.);
    let mut thin = PenNode::at(12., 32.);
    thin.pressure = 0.25;
    let mut wide = PenNode::at(52., 32.);
    wide.pressure = 4.;
    ed.apply(Command::SetPenPath {
        layer,
        path,
        nodes: vec![thin, wide],
        closed: None,
    })
    .unwrap();
    let erase = |x| Command::ErasePenLayers {
        layer,
        points: vec![[x, 42.]],
        radius: 1.,
        extent: EraseExtent::Whole,
        scopes: Default::default(),
    };
    let count = |ed: &Editor| {
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .path_count()
    };
    ed.apply(erase(12.)).unwrap();
    assert_eq!(count(&ed), 1);
    ed.apply(erase(52.)).unwrap();
    assert_eq!(count(&ed), 0);
}

#[test]
fn review_join_result_remains_readable() {
    let mut work = Linework::new(LineworkKind::Ink);
    for id in [1, 2] {
        let mut path = figure_path(FigureKind::Rectangle, [0., 0., 4., 4.], id);
        path.closed = false;
        path.curve = sumi_core::linework::CurveType::Bezier;
        let prototype = path.points[0].clone();
        path.points = (1..=50_001)
            .map(|i| {
                let mut node = prototype.clone();
                node.id = i;
                node.point = [f64::from(i) / 1024., f64::from(id)];
                node.handle_in = node.point;
                node.handle_out = node.point;
                node
            })
            .collect();
        work.shapes.push(Shape {
            id,
            next: 0,
            style: Style::Ink(InkStyle::default()),
            paths: vec![path],
        });
    }
    sumi_core::linework::model::relink(&mut work.shapes);
    let mut work = Linework::from_file(&work.to_file(), work.kind).unwrap();
    let edit = GeometryEdit::Connect {
        from: NodeRef {
            path: 1,
            node: 50_000,
        },
        to: NodeRef { path: 2, node: 0 },
    };
    if edit.apply_to(&mut work).is_ok() {
        Linework::from_file(&work.to_file(), work.kind)
            .expect("joining two readable paths produced an unreadable layer");
    }
}

#[test]
#[cfg(windows)]
fn review_created_unicode_asset_can_be_grouped() {
    use sumi_core::texture::{self, ImageType, Kind};
    let _guard = ASSET_ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/codex")
        .join(format!("review-asset-{}", std::process::id()));
    texture::set_roots(vec![root.clone()]);
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers[0].set_pixel(0, 0, [0., 0., 0., 1.]);
    let name = "纸".repeat(86);
    let created =
        texture::create_from_layer(&doc, doc.layers[0].id, Kind::Paper, ImageType::Alpha, &name);
    if created.is_err() {
        return; // Rejecting an unusable name before publishing the BMP is also consistent.
    }
    texture::create_group(Kind::Paper, "G").unwrap();
    let moved = texture::move_to_group(Kind::Paper, &name, "G");
    std::fs::remove_dir_all(root).unwrap();
    moved.expect("a successfully created asset could not be moved into a group");
}

#[test]
fn review_broken_sibling_group_keeps_healthy_members_visible() {
    use sumi_core::texture::{self, Kind};
    let _guard = ASSET_ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/codex")
        .join(format!("review-catalog-{}", std::process::id()));
    let dir = root.join("papertex");
    std::fs::create_dir_all(&dir).unwrap();
    texture::set_roots(vec![root.clone()]);
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers[0].set_pixel(0, 0, [0., 0., 0., 1.]);
    texture::create_from_layer(
        &doc,
        doc.layers[0].id,
        Kind::Paper,
        texture::ImageType::Alpha,
        "paper",
    )
    .unwrap();
    texture::create_group(Kind::Paper, "A").unwrap();
    texture::move_to_group(Kind::Paper, "paper", "A").unwrap();
    let contains_paper = || {
        texture::groups(Kind::Paper)
            .into_iter()
            .any(|g| g.name == "A" && g.items == ["paper"])
    };
    assert!(contains_paper());
    std::fs::write(dir.join("_2.saiagrp"), b"name=U:B\n").unwrap();
    let visible = contains_paper();
    std::fs::remove_dir_all(root).unwrap();
    assert!(
        visible,
        "one broken sibling hid the intact group and its member"
    );
}

#[test]
fn review_interrupted_group_move_keeps_membership() {
    use sumi_core::texture::{self, Kind};
    let _guard = ASSET_ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/codex")
        .join(format!("review-group-move-{}", std::process::id()));
    texture::set_roots(vec![root.clone()]);
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers[0].set_pixel(0, 0, [0., 0., 0., 1.]);
    texture::create_from_layer(
        &doc,
        doc.layers[0].id,
        Kind::Paper,
        texture::ImageType::Alpha,
        "paper",
    )
    .unwrap();
    texture::create_group(Kind::Paper, "A").unwrap();
    texture::create_group(Kind::Paper, "B").unwrap();
    texture::move_to_group(Kind::Paper, "paper", "A").unwrap();
    let source = root.join("papertex/_1.saiagrp");
    let old_a = std::fs::read(&source).unwrap();
    texture::move_to_group(Kind::Paper, "paper", "B").unwrap();
    // B has been published, but A has not yet been replaced.
    std::fs::write(source, old_a).unwrap();
    let owner = texture::groups(Kind::Paper)
        .into_iter()
        .find(|g| g.items.iter().any(|name| name == "paper"))
        .unwrap()
        .name;
    std::fs::remove_dir_all(root).unwrap();
    assert!(
        owner == "A" || owner == "B",
        "interrupted move left paper ungrouped"
    );
}
