//! Duplicating and merging layers, layer locks, bucket fill and the color
//! picker.

use super::*;
use crate::brush::ToolKind;
use crate::layer::Locks;
use crate::tile::Px;

fn editor(w: u32, h: u32) -> (Editor, LayerId) {
    let doc = Document::new(w, h, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    (Editor::new(doc), id)
}

fn added(out: Outcome) -> LayerId {
    match out {
        Outcome::LayerAdded { layer } => layer,
        _ => panic!("expected a new layer"),
    }
}

fn new_layer(ed: &mut Editor) -> LayerId {
    added(
        ed.apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap(),
    )
}

fn set(layer: LayerId) -> Command {
    Command::SetLayer {
        layer,
        name: None,
        opacity: None,
        visible: None,
        blend: None,
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    }
}

fn rect_fill(ed: &mut Editor, layer: LayerId, r: [f64; 4], color: Color, opacity: f32) {
    ed.apply(Command::SelectRect {
        x0: r[0],
        y0: r[1],
        x1: r[2],
        y1: r[3],
        combine: Default::default(),
    })
    .unwrap();
    ed.apply(Command::Fill {
        layer,
        color,
        opacity,
        target: Target::Pixels,
    })
    .unwrap();
    ed.apply(Command::Deselect).unwrap();
}

/// Apply, undo (picture and tree as before), redo (as after).
fn undoable(ed: &mut Editor, cmd: Command) -> Outcome {
    let before = (ed.document().render_rgba8(), ed.document().layer_infos());
    let out = ed.apply(cmd).unwrap();
    let after = (ed.document().render_rgba8(), ed.document().layer_infos());
    ed.undo().unwrap();
    assert_eq!(
        (ed.document().render_rgba8(), ed.document().layer_infos()),
        before
    );
    ed.redo().unwrap();
    assert_eq!(
        (ed.document().render_rgba8(), ed.document().layer_infos()),
        after
    );
    out
}

fn max_diff(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

#[test]
fn duplicating_copies_a_layer_or_folder_with_new_ids() {
    let (mut ed, a) = editor(64, 32);
    rect_fill(
        &mut ed,
        a,
        [0.0, 0.0, 20.0, 20.0],
        Color([200, 10, 10]),
        1.0,
    );
    let copy = added(undoable(&mut ed, Command::DuplicateLayer { layer: a }));
    let d = ed.document();
    assert_ne!(copy, a);
    assert_eq!(d.layers[1].id, copy, "the copy sits right above");
    assert_eq!(d.layers[1].tiles, d.layers[0].tiles);
    // a folder: everything inside is copied, all ids fresh and unique
    let f = added(
        ed.apply(Command::GroupLayers {
            layers: vec![a, copy],
            name: None,
        })
        .unwrap(),
    );
    let f2 = added(undoable(&mut ed, Command::DuplicateLayer { layer: f }));
    let mut ids: Vec<_> = ed.document().walk().iter().map(|l| l.id).collect();
    assert_eq!(ids.len(), 6);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 6, "ids stay unique");
    assert_eq!(ed.document().layer(f2).unwrap().children().len(), 2);
}

#[test]
fn merging_down_keeps_the_look() {
    let (mut ed, a) = editor(64, 32);
    rect_fill(
        &mut ed,
        a,
        [0.0, 0.0, 40.0, 32.0],
        Color([40, 120, 200]),
        1.0,
    );
    let b = new_layer(&mut ed);
    rect_fill(
        &mut ed,
        b,
        [20.0, 0.0, 64.0, 32.0],
        Color([250, 200, 30]),
        1.0,
    );
    let mut s = set(b);
    if let Command::SetLayer { opacity, blend, .. } = &mut s {
        *opacity = Some(0.6);
        *blend = Some(crate::BlendMode::Multiply);
    }
    ed.apply(s).unwrap();
    let look = ed.document().render_rgba8();
    undoable(
        &mut ed,
        Command::MergeDown {
            layer: b,
            keep_upper: false,
        },
    );
    let d = ed.document();
    assert!(d.layer(b).is_err(), "the upper layer is gone");
    assert_eq!(d.layers.len(), 1);
    assert!(max_diff(&d.render_rgba8(), &look) <= 1);
    // nothing below: refused
    assert!(
        ed.apply(Command::MergeDown {
            layer: a,
            keep_upper: false
        })
        .is_err()
    );
}

#[test]
fn transfer_down_empties_the_upper_layer() {
    let (mut ed, a) = editor(32, 32);
    let b = new_layer(&mut ed);
    rect_fill(&mut ed, b, [4.0, 4.0, 12.0, 12.0], Color([0, 0, 0]), 1.0);
    let look = ed.document().render_rgba8();
    undoable(
        &mut ed,
        Command::MergeDown {
            layer: b,
            keep_upper: true,
        },
    );
    let d = ed.document();
    assert!(d.layer(b).unwrap().tiles.is_empty());
    assert_eq!(d.layer(a).unwrap().pixel(5, 5), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(d.render_rgba8(), look);
}

#[test]
fn merge_clipping_group_preserves_base_mask_opacity_and_undo() {
    let (mut ed, base) = editor(32, 32);
    rect_fill(
        &mut ed,
        base,
        [0.0, 0.0, 16.0, 32.0],
        Color([20, 90, 200]),
        0.6,
    );
    let clip = new_layer(&mut ed);
    rect_fill(
        &mut ed,
        clip,
        [8.0, 0.0, 32.0, 32.0],
        Color([200, 90, 20]),
        0.7,
    );
    let mut props = set(clip);
    if let Command::SetLayer {
        clipping, blend, ..
    } = &mut props
    {
        *clipping = Some(true);
        *blend = Some(BlendMode::Multiply);
    }
    ed.apply(props).unwrap();
    ed.apply(Command::AddMask {
        layer: base,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    let mut props = set(base);
    if let Command::SetLayer { opacity, .. } = &mut props {
        *opacity = Some(0.5);
    }
    ed.apply(props).unwrap();
    let original = ed.document().layer(base).unwrap().clone();
    let look = ed.document().render_rgba8();
    let cmd = Command::MergeClippingGroup { layer: base };
    let json = serde_json::to_string(&cmd).unwrap();
    assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), cmd);
    undoable(&mut ed, cmd);
    let merged = ed.document().layer(base).unwrap();
    assert_eq!(merged.props, original.props);
    assert_eq!(merged.mask, original.mask);
    assert_eq!(
        merged.pixel(20, 8)[3],
        0.0,
        "clipping remains bounded by base alpha"
    );
    assert!(ed.document().layer(clip).is_err());
    assert!(max_diff(&look, &ed.document().render_rgba8()) <= 1);
}

#[test]
fn merging_clipping_group_checks_locks_before_mutating() {
    let (mut ed, base) = editor(8, 8);
    let clip = new_layer(&mut ed);
    let mut props = set(clip);
    if let Command::SetLayer {
        clipping, locks, ..
    } = &mut props
    {
        *clipping = Some(true);
        *locks = Some(Locks {
            all: true,
            ..Default::default()
        });
    }
    ed.apply(props).unwrap();
    let before = ed.document().layer_infos();
    assert!(
        ed.apply(Command::MergeClippingGroup { layer: base })
            .is_err()
    );
    assert_eq!(ed.document().layer_infos(), before);
    assert!(
        ed.apply(Command::MergeDown {
            layer: clip,
            keep_upper: false
        })
        .is_err()
    );
}

#[test]
fn merging_clipped_siblings_keeps_pixels_outside_lower_sibling() {
    let (mut ed, base) = editor(32, 8);
    rect_fill(
        &mut ed,
        base,
        [0.0, 0.0, 24.0, 8.0],
        Color([255, 255, 255]),
        1.0,
    );
    let lower = new_layer(&mut ed);
    rect_fill(
        &mut ed,
        lower,
        [0.0, 0.0, 8.0, 8.0],
        Color([255, 0, 0]),
        1.0,
    );
    let upper = new_layer(&mut ed);
    rect_fill(
        &mut ed,
        upper,
        [16.0, 0.0, 32.0, 8.0],
        Color([0, 0, 255]),
        1.0,
    );
    for layer in [lower, upper] {
        let mut props = set(layer);
        if let Command::SetLayer { clipping, .. } = &mut props {
            *clipping = Some(true);
        }
        ed.apply(props).unwrap();
    }
    let look = ed.document().render_rgba8();
    undoable(
        &mut ed,
        Command::MergeDown {
            layer: upper,
            keep_upper: false,
        },
    );
    assert!(ed.document().layer(lower).unwrap().props.clipping);
    assert_eq!(
        ed.document().layer(lower).unwrap().pixel(20, 4),
        [0.0, 0.0, 1.0, 1.0]
    );
    assert_eq!(ed.document().render_rgba8(), look);
}

#[test]
fn merge_visible_and_flatten() {
    let (mut ed, a) = editor(32, 32);
    rect_fill(
        &mut ed,
        a,
        [0.0, 0.0, 16.0, 32.0],
        Color([10, 200, 10]),
        1.0,
    );
    let hidden = new_layer(&mut ed);
    rect_fill(
        &mut ed,
        hidden,
        [0.0, 0.0, 32.0, 32.0],
        Color([255, 0, 0]),
        1.0,
    );
    let mut s = set(hidden);
    if let Command::SetLayer { visible, .. } = &mut s {
        *visible = Some(false);
    }
    ed.apply(s).unwrap();
    let c = new_layer(&mut ed);
    rect_fill(&mut ed, c, [8.0, 8.0, 24.0, 24.0], Color([0, 0, 200]), 0.5);
    let look = ed.document().render_rgba8();
    let merged = added(undoable(&mut ed, Command::MergeVisible));
    let d = ed.document();
    assert_eq!(d.layers.len(), 2, "the hidden layer stays");
    assert_eq!(d.layers[0].id, merged, "where the lowest visible layer was");
    assert_eq!(d.layers[1].id, hidden);
    assert!(max_diff(&d.render_rgba8(), &look) <= 1);
    let flat = added(undoable(&mut ed, Command::Flatten));
    let d = ed.document();
    assert_eq!(d.layers.len(), 1, "hidden layers are dropped");
    assert_eq!(d.layers[0].id, flat);
    assert!(max_diff(&d.render_rgba8(), &look) <= 1);
}

#[test]
fn locks_refuse_or_preserve() {
    let (mut ed, a) = editor(32, 32);
    rect_fill(&mut ed, a, [0.0, 0.0, 16.0, 32.0], Color([0, 0, 0]), 0.5);
    let lock = |ed: &mut Editor, locks: Locks| {
        let mut s = set(a);
        if let Command::SetLayer { locks: l, .. } = &mut s {
            *l = Some(locks);
        }
        ed.apply(s).unwrap();
    };
    let fill = Command::Fill {
        layer: a,
        color: Color([255, 0, 0]),
        opacity: 1.0,
        target: Target::Pixels,
    };
    let stroke = Command::Stroke {
        symmetry: None,
        layer: a,
        brush: BrushParams {
            size: 6.0,
            color: Color([255, 0, 0]),
            ..ToolKind::Pencil.preset()
        },
        points: vec![
            StrokePoint {
                x: 2.0,
                y: 10.0,
                pressure: 1.0,
                tip_angle: None,
            },
            StrokePoint {
                x: 30.0,
                y: 10.0,
                pressure: 1.0,
                tip_angle: None,
            },
        ],
        target: Target::Pixels,
    };
    let shift = Command::MovePixels {
        layer: a,
        dx: 3,
        dy: 0,
    };
    lock(
        &mut ed,
        Locks {
            paint: true,
            ..Locks::default()
        },
    );
    assert!(
        ed.apply(fill.clone())
            .unwrap_err()
            .to_string()
            .contains("locked")
    );
    assert!(ed.apply(stroke.clone()).is_err());
    ed.apply(shift.clone()).unwrap();
    ed.undo().unwrap();
    lock(
        &mut ed,
        Locks {
            position: true,
            ..Locks::default()
        },
    );
    assert!(ed.apply(shift.clone()).is_err());
    ed.apply(fill.clone()).unwrap();
    ed.undo().unwrap();
    // preserve opacity: color changes, alpha does not
    lock(
        &mut ed,
        Locks {
            alpha: true,
            ..Locks::default()
        },
    );
    ed.apply(fill).unwrap();
    let p = ed.document().layer(a).unwrap().pixel(4, 4);
    assert!(
        (p[3] - 0.5).abs() < 1e-3 && (p[0] - 0.5).abs() < 1e-3,
        "{p:?}"
    );
    assert_eq!(ed.document().layer(a).unwrap().pixel(20, 4), [0.0; 4]);
    ed.undo().unwrap();
    ed.apply(stroke.clone()).unwrap();
    let l = ed.document().layer(a).unwrap();
    assert_eq!(l.pixel(25, 10), [0.0; 4], "transparent stays transparent");
    assert!((l.pixel(8, 10)[3] - 0.5).abs() < 1e-3);
    assert!(l.pixel(8, 10)[0] > 0.4);
    // and the live preview shows exactly that
    ed.undo().unwrap();
    let doc = ed.document();
    let Command::Stroke { brush, points, .. } = stroke else {
        unreachable!()
    };
    let mut b = crate::StrokeBuilder::for_document(brush, doc).unwrap();
    for p in points {
        b.push(doc.layer(a).unwrap(), p).unwrap();
    }
    b.finish(doc.layer(a).unwrap());
    let preview = b.tiles()[&(0, 0)].clone();
    ed.apply(Command::Stroke {
        symmetry: None,
        layer: a,
        brush: b.brush().clone(),
        points: vec![
            StrokePoint {
                x: 2.0,
                y: 10.0,
                pressure: 1.0,
                tip_angle: None,
            },
            StrokePoint {
                x: 30.0,
                y: 10.0,
                pressure: 1.0,
                tip_angle: None,
            },
        ],
        target: Target::Pixels,
    })
    .unwrap();
    assert_eq!(ed.document().layer(a).unwrap().tiles[&(0, 0)], preview);
    assert!(
        ed.apply(Command::Clear {
            layer: a,
            target: Target::Pixels
        })
        .is_err()
    );
}

#[test]
fn bucket_fills_the_enclosed_area() {
    let (mut ed, a) = editor(40, 40);
    // a black square outline from 10 to 30
    for r in [
        [10.0, 10.0, 30.0, 12.0],
        [10.0, 28.0, 30.0, 30.0],
        [10.0, 10.0, 12.0, 30.0],
        [28.0, 10.0, 30.0, 30.0],
    ] {
        rect_fill(&mut ed, a, r, Color([0, 0, 0]), 1.0);
    }
    let fill = Command::BucketFill {
        mode: Default::default(),
        layer: a,
        x: 20.0,
        y: 20.0,
        color: Color([255, 0, 0]),
        source: None,
        tolerance: 0,
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: false,
        ignore_filled: false,
        opacity: 1.0,
    };
    undoable(&mut ed, fill);
    let l = ed.document().layer(a).unwrap();
    assert_eq!(l.pixel(20, 20), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(l.pixel(13, 13), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(l.pixel(10, 20), [0.0, 0.0, 0.0, 1.0], "the line stays");
    assert_eq!(l.pixel(5, 5), [0.0; 4], "outside stays empty");
}

#[test]
fn the_picker_reads_the_picture_or_a_layer() {
    let (mut ed, a) = editor(16, 16);
    rect_fill(&mut ed, a, [0.0, 0.0, 8.0, 16.0], Color([0, 0, 255]), 0.5);
    let d = ed.document();
    let shown: Px = d.pick_color(2, 2, None).unwrap().unwrap();
    assert!((shown[0] - 0.5).abs() < 1e-3 && (shown[2] - 1.0).abs() < 1e-3);
    assert!((shown[3] - 1.0).abs() < 1e-6, "over the white paper");
    let own = d.pick_color(2, 2, Some(a)).unwrap().unwrap();
    assert!((own[3] - 0.5).abs() < 1e-3 && (own[2] - 0.5).abs() < 1e-3);
    assert_eq!(d.pick_color(20, 2, None).unwrap(), None);
}

#[test]
fn pasting_an_image_makes_a_layer_cut_to_the_canvas() {
    let (mut ed, a) = editor(10, 10);
    // 4×2 image, half of it past the right edge; straight colors
    let mut rgba = Vec::new();
    for i in 0..8u8 {
        rgba.extend([255, i * 30, 0, if i % 2 == 0 { 255 } else { 128 }]);
    }
    let id = added(undoable(
        &mut ed,
        Command::PasteImage {
            name: None,
            above: Some(a),
            x: 8,
            y: 3,
            width: 4,
            height: 2,
            rgba,
        },
    ));
    let d = ed.document();
    assert_eq!(d.layers[1].id, id);
    let l = d.layer(id).unwrap();
    assert_eq!(l.pixel(8, 3), [1.0, 0.0, 0.0, 1.0]);
    let p = l.pixel(9, 3);
    assert!(
        (p[3] - 128.0 / 255.0).abs() < 1e-3 && (p[0] - p[3]).abs() < 1e-3,
        "premultiplied: {p:?}"
    );
    assert!((l.pixel(8, 4)[1] - 120.0 / 255.0).abs() <= 1.0 / 32768.0);
    assert!(
        ed.apply(Command::PasteImage {
            name: None,
            above: None,
            x: 0,
            y: 0,
            width: 2,
            height: 2,
            rgba: vec![0; 5],
        })
        .is_err()
    );
}

#[test]
fn the_state_id_tracks_saved_states() {
    let (mut ed, a) = editor(8, 8);
    let saved = ed.state_id();
    ed.apply(Command::Fill {
        layer: a,
        color: Color([1, 2, 3]),
        opacity: 1.0,
        target: Target::Pixels,
    })
    .unwrap();
    let after = ed.state_id();
    assert_ne!(after, saved);
    ed.undo().unwrap();
    assert_eq!(ed.state_id(), saved);
    ed.redo().unwrap();
    assert_eq!(ed.state_id(), after);
    // a merged slider drag after saving still counts as a change
    let mut s = set(a);
    if let Command::SetLayer { opacity, .. } = &mut s {
        *opacity = Some(0.5);
    }
    ed.apply_merging(s.clone(), 7).unwrap();
    let first = ed.state_id();
    if let Command::SetLayer { opacity, .. } = &mut s {
        *opacity = Some(0.4);
    }
    ed.apply_merging(s, 7).unwrap();
    assert_ne!(ed.state_id(), first);
}

#[test]
fn layer_opacity_keeps_whole_percents_as_sai2_files_do() {
    let (mut ed, a) = editor(8, 8);
    let mut s = set(a);
    if let Command::SetLayer { opacity, .. } = &mut s {
        *opacity = Some(0.375);
    }
    ed.apply(s).unwrap();
    let o = ed.document().layer(a).unwrap().props.opacity;
    assert!((o - 0.38).abs() < 1e-6, "{o}");
}

#[test]
fn bucket_can_sample_a_pen_layer() {
    use crate::linework::PenNode;
    let (mut ed, a) = editor(40, 40);
    let pen = added(
        ed.apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap(),
    );
    let node = |x: f64, y: f64| PenNode {
        id: None,
        density_pressure: None,
        x,
        y,
        handle_in: None,
        handle_out: None,
        pressure: 1.0,
        sharp: true,
        pressure_points: Vec::new(),
    };
    ed.apply(Command::PenPath {
        symmetry: None,
        layer: pen,
        nodes: vec![
            node(10.0, 10.0),
            node(30.0, 10.0),
            node(30.0, 30.0),
            node(10.0, 30.0),
        ],
        closed: true,
        style: Default::default(),
        curve: Default::default(),
    })
    .unwrap();
    undoable(
        &mut ed,
        Command::BucketFill {
            mode: Default::default(),
            layer: a,
            x: 20.0,
            y: 20.0,
            color: Color([255, 0, 0]),
            source: Some(SampleSource::Layer(pen)),
            tolerance: 0,
            gap: 0,
            expand: 0,
            omissions: false,
            antialias: false,
            ignore_filled: false,
            opacity: 1.0,
        },
    );
    let l = ed.document().layer(a).unwrap();
    assert_eq!(l.pixel(20, 20), [1.0, 0.0, 0.0, 1.0], "inside the pen line");
    assert_eq!(l.pixel(3, 3), [0.0; 4], "outside the pen line");
}

/// A layer copied into another document (a layer dropped on another
/// view's tab): same pixels, mask and properties, fresh ids, one undo step,
/// tiles outside the smaller canvas dropped.
#[test]
fn a_layer_copies_into_another_document() {
    let (mut src, a) = editor(600, 300);
    rect_fill(
        &mut src,
        a,
        [10.0, 10.0, 590.0, 120.0],
        Color([30, 160, 90]),
        0.8,
    );
    src.apply(Command::AddMask {
        layer: a,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    let mut props = set(a);
    if let Command::SetLayer { opacity, blend, .. } = &mut props {
        *opacity = Some(0.6);
        *blend = Some(crate::blend::BlendMode::Multiply);
    }
    src.apply(props).unwrap();
    let data = src.document().layer_data(a).unwrap();

    let (mut dst, b) = editor(200, 100);
    let out = undoable(
        &mut dst,
        Command::InsertLayerData {
            above: Some(b),
            data: data.clone(),
        },
    );
    let copy = added(out);
    let doc = dst.document();
    let original = src.document().layer(a).unwrap();
    let copied = doc.layer(copy).unwrap();
    assert_ne!(copy, a);
    assert_eq!(
        doc.location(copy).unwrap().index,
        1,
        "above the given layer"
    );
    assert_eq!(copied.props, original.props);
    assert!(copied.mask.is_some());
    // only the tile inside 200×100 is kept, pixel for pixel the same
    assert_eq!(copied.tiles.keys().collect::<Vec<_>>(), vec![&(0, 0)]);
    assert_eq!(copied.tiles[&(0, 0)], original.tiles[&(0, 0)]);
    // damaged data is refused, the document unchanged
    let infos = dst.document().layer_infos();
    assert!(
        dst.apply(Command::InsertLayerData {
            above: None,
            data: data[..data.len() / 2].to_vec(),
        })
        .is_err()
    );
    assert_eq!(dst.document().layer_infos(), infos);
}

/// A pen layer's tiles end at the edge of its canvas, its lines do not: on a
/// larger canvas the copy shows the whole line at once.
#[test]
fn a_copied_pen_layer_is_drawn_for_the_new_canvas() {
    let (mut src, _) = editor(200, 100);
    let pen = added(
        src.apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap(),
    );
    let line = serde_json::json!({"op":"pen_path","layer":pen,"closed":false,
        "nodes":[{"x":20,"y":50},{"x":500,"y":50}],"style":{"size":8}});
    src.apply(serde_json::from_value(line).unwrap()).unwrap();
    let data = src.document().layer_data(pen).unwrap();
    let (mut dst, _) = editor(600, 100);
    let copy = added(undoable(
        &mut dst,
        Command::InsertLayerData { above: None, data },
    ));
    let copy = dst.document().layer(copy).unwrap();
    assert!(copy.pixel(100, 50)[3] > 0.0);
    assert!(copy.pixel(400, 50)[3] > 0.0, "cut at the old canvas edge");
}

#[test]
fn copy_folder_respects_destination_depth() {
    let mut source = Document::new(1, 1, None).unwrap();
    let child = source.layers.remove(0);
    let folder = source.alloc_id();
    source
        .layers
        .push(Layer::folder(folder, "source", vec![child]));
    let data = source.layer_data(folder).unwrap();

    let mut dest = Document::new(1, 1, None).unwrap();
    let anchor = dest.layers[0].id;
    for _ in 0..crate::document::MAX_DEPTH {
        let folder = dest.alloc_id();
        let children = std::mem::take(&mut dest.layers);
        dest.layers.push(Layer::folder(folder, "nested", children));
    }
    assert_eq!(
        dest.location(anchor).unwrap().depth,
        crate::document::MAX_DEPTH
    );
    let next_id = dest.next_id();
    let layer_infos = dest.layer_infos();
    let mut editor = Editor::new(dest);
    let result = editor.apply(Command::InsertLayerData {
        above: Some(anchor),
        data,
    });
    assert!(
        result.is_err(),
        "copied folder with a child beyond MAX_DEPTH: {result:?}"
    );
    assert_eq!(editor.document().next_id(), next_id);
    assert_eq!(editor.document().layer_infos(), layer_infos);

    // One level higher, the same subtree fits exactly.
    let above = editor.document().location(anchor).unwrap().parent;
    editor
        .apply(Command::InsertLayerData {
            above,
            data: source.layer_data(folder).unwrap(),
        })
        .unwrap();
    let child = editor.document().layer(next_id).unwrap().children()[0].id;
    assert_eq!(
        editor.document().location(child).unwrap().depth,
        crate::document::MAX_DEPTH
    );
}
